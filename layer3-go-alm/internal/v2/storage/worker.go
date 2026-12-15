package storage

import (
	"errors"
	"fmt"
	"time"

	"github.com/mfn/layer3_alm/internal/v2/fault"
)

func (j *Journal) run() {
	defer close(j.done)
	defer func() {
		if value := recover(); value != nil {
			j.fail(fmt.Errorf("journal panic: %v", value))
		}
	}()
	ticker := time.NewTicker(5 * time.Millisecond)
	defer ticker.Stop()
	for {
		select {
		case <-ticker.C:
		case <-j.wake:
			j.mu.Lock()
			urgent := j.closing || j.failed.Load()
			j.mu.Unlock()
			if !urgent {
				continue
			}
		}
		batch, stop := j.take()
		if stop {
			return
		}
		if len(batch) == 0 {
			continue
		}
		if err := j.write(batch); err != nil {
			j.fail(err)
			return
		}
	}
}

func (j *Journal) take() ([]*queued, bool) {
	j.mu.Lock()
	defer j.mu.Unlock()
	if j.failed.Load() {
		j.stopped = true
		j.notify()
		return nil, true
	}
	if j.count == 0 && j.closing {
		j.stopped = true
		j.notify()
		return nil, true
	}
	batch := make([]*queued, 0, 128)
	bytes := 0
	for j.count != 0 && len(batch) < 128 {
		next := j.queue[j.head]
		if len(batch) != 0 && bytes+len(next.frame) > 1024*1024 {
			break
		}
		batch = append(batch, next)
		bytes += len(next.frame)
		j.queue[j.head] = nil
		j.head = (j.head + 1) % MaxEvents
		j.count--
	}
	return batch, false
}

func (j *Journal) write(batch []*queued) error {
	j.disk.Lock()
	defer j.disk.Unlock()
	size, err := fileSize(j.file)
	if err != nil {
		return err
	}
	if size >= SegmentBytes {
		// At MaxSealedSegments the active segment keeps growing until a merge collapses them.
		if err := j.seal(); err != nil && !errors.Is(err, fault.Capacity) {
			return err
		}
	}
	if err := appendGroup(j.file, batch); err != nil {
		return err
	}
	sequence := batch[len(batch)-1].event.Receipt.Sequence
	j.sequence = sequence
	j.mu.Lock()
	defer j.mu.Unlock()
	for _, item := range batch {
		j.events--
		j.bytes -= item.charge
	}
	j.committed.Store(sequence)
	j.notify()
	return nil
}

func (j *Journal) fail(err error) {
	j.mu.Lock()
	defer j.mu.Unlock()
	j.failed.Store(true)
	j.lastError = err
	j.stopped = true
	j.notify()
}

func (j *Journal) Fence(err error) {
	if err == nil {
		err = fault.WriterFailed
	}
	j.fail(err)
}
