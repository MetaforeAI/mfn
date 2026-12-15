package storage

import (
	"math"
	"time"
	"unsafe"

	"github.com/mfn/layer3_alm/internal/v2/contracts"
	"github.com/mfn/layer3_alm/internal/v2/fault"
	"github.com/mfn/layer3_alm/internal/v2/secure"
)

func (j *Journal) Probe(id string, hash [32]byte, deadline time.Time) (Receipt, bool, error) {
	canonical, err := contracts.NormalizeUUID(id, true)
	if err != nil {
		return Receipt{}, false, err
	}
	id = canonical
	if err := secure.Until(&j.mu, deadline); err != nil {
		return Receipt{}, false, err
	}
	defer j.mu.Unlock()
	j.expire(nowUS())
	if previous, ok := j.ledger[id]; ok {
		if previous.Hash != hash {
			return Receipt{}, false, fault.Conflict
		}
		return j.observed(previous.Receipt), true, nil
	}
	if !contracts.InWindow(id, nowUS()) {
		return Receipt{}, false, fault.Conflict
	}
	if err := j.admissionState(); err != nil {
		return Receipt{}, false, err
	}
	if j.next == math.MaxUint64 {
		return Receipt{}, false, fault.Capacity
	}
	return Receipt{j.generation, j.epoch, j.next, id, "accepted"}, false, nil
}

// Caller retains mutation and canonical gates through preparation and apply.
// All errors precede enqueue; apply is in-memory, infallible and performs no I/O.
func (j *Journal) Admit(expected Receipt, hash [32]byte, payload []byte, apply func(), deadline time.Time) error {
	event := Event{receipt(expected.Identity(), "accepted"), hash, payload}
	frame, err := eventFrame(event)
	if err != nil {
		return err
	}
	charge := len(frame) + int(unsafe.Sizeof(queued{}))
	event.Payload = nil // the encoded frame is the sole queued full payload owner
	if err := secure.Until(&j.mu, deadline); err != nil {
		return err
	}
	defer j.mu.Unlock()
	j.expire(nowUS())
	if err := j.admissionState(); err != nil {
		return err
	}
	if expected.StoreGeneration != j.generation || expected.WriterEpoch != j.epoch || expected.Sequence != j.next || expected.Sequence == math.MaxUint64 {
		return fault.Conflict
	}
	if _, exists := j.ledger[expected.OperationID]; exists {
		return fault.Conflict
	}
	if !contracts.InWindow(expected.OperationID, nowUS()) {
		return fault.Conflict
	}
	if j.events >= j.config.Events || charge+int(unsafe.Sizeof(j.queue)) > j.config.Bytes-j.bytes {
		return fault.Overloaded
	}
	if len(j.ledger) >= j.config.Receipts {
		return fault.ReceiptCapacity
	}
	if !time.Now().Before(deadline) {
		return fault.Deadline
	}
	j.queue[(j.head+j.count)%MaxEvents] = &queued{event, frame, charge}
	j.count++
	j.events++
	j.bytes += charge
	j.next++
	j.insert(Entry{event.Receipt, hash})
	apply()
	j.notify()
	return nil
}

func (j *Journal) admissionState() error {
	if j.failed.Load() {
		return fault.WriterFailed
	}
	if j.closing || j.stopped {
		return fault.Closed
	}
	if j.paused {
		return fault.Paused
	}
	return nil
}

func (j *Journal) observed(r Receipt) Receipt { r.State = j.Status(r.Identity()); return r }

func (j *Journal) Status(origin contracts.ReceiptIdentity) string {
	if !contracts.SameUUID(origin.StoreGeneration, j.generation) {
		return "unknown"
	}
	if origin.Sequence <= j.committed.Load() {
		return "committed"
	}
	if !contracts.SameUUID(origin.WriterEpoch, j.epoch) {
		return "unknown"
	}
	if j.failed.Load() {
		return "failed"
	}
	return "accepted"
}

func (j *Journal) notify() {
	close(j.changed)
	j.changed = make(chan struct{})
	select {
	case j.wake <- struct{}{}:
	default:
	}
}
