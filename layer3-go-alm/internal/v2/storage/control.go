package storage

import (
	"time"

	"github.com/mfn/layer3_alm/internal/v2/contracts"
	"github.com/mfn/layer3_alm/internal/v2/fault"
	"github.com/mfn/layer3_alm/internal/v2/secure"
)

func (j *Journal) Lookup(id string, deadline time.Time) (Receipt, error) {
	canonical, err := contracts.NormalizeUUID(id, true)
	if err != nil {
		return Receipt{}, err
	}
	id = canonical
	if err := secure.Until(&j.mu, deadline); err != nil {
		return Receipt{}, err
	}
	defer j.mu.Unlock()
	j.expire(nowUS())
	if entry, ok := j.ledger[id]; ok {
		return j.observed(entry.Receipt), nil
	}
	state := "unknown"
	if issuedUS(id)+604800000000 < nowUS() {
		state = "expired"
	}
	return Receipt{OperationID: id, State: state}, fault.NotFound
}

func (j *Journal) Wait(original Receipt, deadline time.Time) Receipt {
	for {
		state := j.Status(original.Identity())
		original.State = state
		if state != "accepted" || !time.Now().Before(deadline) {
			return original
		}
		if err := secure.Until(&j.mu, deadline); err != nil {
			original.State = "unknown"
			return original
		}
		changed := j.changed
		state = j.Status(original.Identity())
		j.mu.Unlock()
		if state != "accepted" {
			continue
		}
		timer := time.NewTimer(time.Until(deadline))
		select {
		case <-changed:
		case <-timer.C:
		}
		timer.Stop()
	}
}

func (j *Journal) Flush(deadline time.Time) (Boundary, error) {
	if err := secure.Until(&j.mu, deadline); err != nil {
		return Boundary{}, err
	}
	target := j.next - 1
	j.mu.Unlock()
	for j.committed.Load() < target {
		if j.failed.Load() {
			return Boundary{}, fault.WriterFailed
		}
		if !time.Now().Before(deadline) {
			return Boundary{}, fault.Deadline
		}
		time.Sleep(min(250*time.Microsecond, time.Until(deadline)))
	}
	if j.failed.Load() {
		return Boundary{}, fault.WriterFailed
	}
	return Boundary{j.generation, target}, nil
}

func (j *Journal) Pause(paused bool, deadline time.Time) error {
	if err := secure.Until(&j.mu, deadline); err != nil {
		return err
	}
	defer j.mu.Unlock()
	if j.failed.Load() || j.closing || j.stopped {
		return fault.WriterFailed
	}
	j.paused = paused
	return nil
}

func (j *Journal) Shutdown(deadline time.Time) error {
	if err := secure.Until(&j.mu, deadline); err != nil {
		return err
	}
	j.closing = true
	j.notify()
	j.mu.Unlock()
	timer := time.NewTimer(max(0, time.Until(deadline)))
	defer timer.Stop()
	select {
	case <-j.done:
	case <-timer.C:
		return fault.Deadline
	}
	if j.failed.Load() {
		return fault.WriterFailed
	}
	return nil
}

func (j *Journal) DestroyFailed(deadline time.Time) error {
	if err := j.Shutdown(deadline); err != nil && err != fault.WriterFailed {
		return err
	}
	j.closeFiles()
	return nil
}
