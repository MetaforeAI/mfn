package owner

import (
	"errors"
	"fmt"
	"time"

	"github.com/mfn/layer3_alm/internal/v2/fault"
	"github.com/mfn/layer3_alm/internal/v2/storage"
)

// checkpointPolicy is when the scheduler merges the journal into a new checkpoint. The sealed
// journal is the change since the checkpoint; a merge rewrites the whole pool, so it waits
// until the journal is at least 1/ratio of the checkpoint: its cost per journalled byte stays
// bounded however large the pool grows. Independently, segments sealed segments make a merge
// due at once, whatever the bytes: a quiet pool sealed by admin.snapshot and pins merges before
// the manifest reaches storage.MaxSealedSegments.
type checkpointPolicy struct {
	floor    uint64        // journal bytes that make a merge due at once
	interval time.Duration // time after which any uncovered event makes a merge due
	ratio    uint64        // a merge waits until journal bytes * ratio >= checkpoint bytes
	segments int           // sealed segments that make a merge due at once
	deadline time.Duration // the longest the scheduler waits for the journal to flush first
	limit    time.Duration // the longest a merge may wait for the lock and run before it is retried
	overdue  time.Duration // a merge due for longer is reported by health.get and stats.get
}

func defaultPolicy() checkpointPolicy {
	return checkpointPolicy{floor: 256 * 1024 * 1024, interval: 5 * time.Minute, ratio: 2, segments: 64,
		deadline: 5 * time.Second, limit: time.Hour, overdue: 10 * time.Minute}
}

func (p checkpointPolicy) due(durable storage.Durable, since time.Duration) bool {
	if durable.Events == 0 {
		return false
	}
	if p.segments > 0 && durable.Segments >= p.segments {
		return true
	}
	if durable.JournalBytes*p.ratio < durable.CheckpointBytes {
		return false
	}
	return durable.JournalBytes >= p.floor || since >= p.interval
}

func (e *Engine) schedule() {
	defer close(e.done)
	defer func() {
		if value := recover(); value != nil {
			e.schedulerFailed.Store(true)
			e.journal.Fence(fmt.Errorf("ALM scheduler panic: %v", value))
		}
	}()
	ticker := time.NewTicker(10 * time.Millisecond)
	defer ticker.Stop()
	last, check := time.Now(), time.Now()
	for {
		select {
		case <-e.stop:
			return
		case <-ticker.C:
		}
		if time.Now().Before(check) {
			continue
		}
		wait, stop := e.tick(&last)
		if stop {
			return
		}
		check = time.Now().Add(wait)
	}
}

// tick merges when one is due, recording since when it has been due; it answers when to look
// again, and whether the scheduler must stop.
func (e *Engine) tick(last *time.Time) (time.Duration, bool) {
	durable, err := e.journal.Durable(time.Now().Add(time.Second))
	if err != nil && transient(err) {
		return time.Second, false
	}
	if err != nil {
		e.schedulerFailed.Store(true)
		e.journal.Fence(err)
		return 0, true
	}
	if !e.policy.due(durable, time.Since(*last)) {
		e.dueSince.Store(0)
		return time.Second, false
	}
	e.dueSince.CompareAndSwap(0, time.Now().UnixNano())
	err = e.scheduledSnapshot()
	if err == nil {
		*last = time.Now()
		e.dueSince.Store(0)
		return time.Second, false
	}
	if errors.Is(err, fault.Closed) {
		return time.Second, false
	}
	return 30 * time.Second, false
}

// overdueFor is how long a due merge has waited past the policy's bound, or 0.
func (e *Engine) overdueFor() time.Duration {
	since := e.dueSince.Load()
	if since == 0 {
		return 0
	}
	return max(0, time.Since(time.Unix(0, since))-e.policy.overdue)
}

// scheduledSnapshot merges in the background: it holds no owner barrier, so pause, flush,
// pin and release proceed while it runs; closing the owner cancels it.
func (e *Engine) scheduledSnapshot() error {
	if _, err := e.flush(time.Now().Add(e.policy.deadline)); err != nil {
		return err
	}
	_, err := e.merge(storage.Budget{Deadline: time.Now().Add(e.policy.limit), Cancel: e.stop})
	return err
}

// transient errors leave the scheduler running: the next tick retries.
func transient(err error) bool {
	return errors.Is(err, fault.Deadline) || errors.Is(err, fault.Overloaded) || errors.Is(err, fault.Paused) || errors.Is(err, fault.Locked) || errors.Is(err, fault.Capacity) || errors.Is(err, fault.ReceiptCapacity) || errors.Is(err, fault.Closed)
}
