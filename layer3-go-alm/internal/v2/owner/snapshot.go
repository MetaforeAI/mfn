package owner

import (
	"errors"
	"time"

	"github.com/mfn/layer3_alm/internal/v2/fault"
	"github.com/mfn/layer3_alm/internal/v2/storage"
)

// merge builds and publishes a complete checkpoint, counting a failure that is not
// contention, a deadline or the owner closing.
func (e *Engine) merge(budget storage.Budget) (storage.Snapshot, error) {
	snapshot, err := e.journal.Merge(e.state, budget)
	if err == nil {
		e.snapshotSuccesses.Add(1)
		e.snapshotFailed.Store(false)
	} else if !errors.Is(err, fault.Locked) && !errors.Is(err, fault.Deadline) && !errors.Is(err, fault.Closed) {
		e.snapshotFailures.Add(1)
		e.snapshotFailed.Store(true)
	}
	return snapshot, err
}

// checkpoint (admin.snapshot) makes the published checkpoint and the sealed journal hold every
// committed event: with a checkpoint published it seals the journal and copies no row; the
// first checkpoint, and a checkpoint at storage.MaxSealedSegments, is a merge.
func (e *Engine) checkpoint(deadline time.Time) (storage.Snapshot, error) {
	snapshot, sealed, err := e.journal.Seal(deadline)
	if err != nil || sealed {
		return snapshot, err
	}
	if snapshot, err = e.merge(storage.Budget{Deadline: deadline}); err != nil {
		return snapshot, err
	}
	// A merge at the bound covers the sealed segments only; seal what the active one holds.
	_, _, err = e.journal.Seal(deadline)
	return snapshot, err
}
