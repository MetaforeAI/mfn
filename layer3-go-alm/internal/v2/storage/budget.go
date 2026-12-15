package storage

import (
	"time"

	"github.com/mfn/layer3_alm/internal/v2/fault"
)

// Budget bounds a checkpoint job: its deadline and, for the scheduler's background merge,
// a cancel signal (the owner closing). Every row, event and hashed chunk checks it. Recovery
// verifies its sources with the zero Budget: no deadline, nothing to cancel.
type Budget struct {
	Deadline time.Time
	Cancel   <-chan struct{}
}

func (b Budget) check() error {
	select {
	case <-b.Cancel:
		return fault.Closed
	default:
	}
	if !b.Deadline.IsZero() && !time.Now().Before(b.Deadline) {
		return fault.Deadline
	}
	return nil
}
