package owner

import "github.com/mfn/layer3_alm/internal/v2/storage"

func (e *Engine) Failed() bool { return e.journal.HasFailed() || e.schedulerFailed.Load() }

func (e *Engine) RuntimeFailure() {
	e.InternalFailures.Add(1)
	e.journal.Fence(storage.ErrRuntime)
}
