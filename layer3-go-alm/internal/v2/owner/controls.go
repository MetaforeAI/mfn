package owner

import (
	"time"

	"github.com/mfn/layer3_alm/internal/v2/contracts"
	"github.com/mfn/layer3_alm/internal/v2/fault"
	"github.com/mfn/layer3_alm/internal/v2/protocol"
	"github.com/mfn/layer3_alm/internal/v2/secure"
	"github.com/mfn/layer3_alm/internal/v2/storage"
)

func (e *Engine) control(r protocol.Request, deadline time.Time) ([]byte, error) {
	if err := secure.Until(&e.barriers, deadline); err != nil {
		return nil, err
	}
	defer e.barriers.Unlock()
	switch r.Operation {
	case "admin.pause_writes":
		if err := e.pause(true, deadline); err != nil {
			return nil, err
		}
		return encoded(map[string]string{"admission": "paused"})
	case "admin.resume_writes":
		if err := e.pause(false, deadline); err != nil {
			return nil, err
		}
		return encoded(map[string]string{"admission": "resumed"})
	case "admin.flush":
		boundary, err := e.flush(deadline)
		if err != nil {
			return nil, err
		}
		return encoded(boundary)
	case "admin.snapshot":
		snapshot, err := e.checkpoint(deadline)
		if err != nil {
			return nil, err
		}
		return encoded(snapshot)
	case "admin.checkpoint.pin":
		if _, err := e.flush(deadline); err != nil {
			return nil, err
		}
		lease, err := e.journal.Pin(r.Action.(contracts.CheckpointRef).LeaseID, deadline)
		if err != nil {
			return nil, err
		}
		return encoded(lease)
	case "admin.checkpoint.release":
		id := r.Action.(contracts.CheckpointRef).LeaseID
		if err := e.journal.Release(id, deadline); err != nil {
			return nil, err
		}
		return encoded(map[string]any{"lease_id": id, "released": true})
	}
	return nil, fault.Unsupported
}

func (e *Engine) pause(paused bool, deadline time.Time) error {
	if !paused {
		return e.journal.Pause(false, deadline)
	}
	if err := e.journal.Pause(true, deadline); err != nil {
		return err
	}
	_, err := e.journal.Flush(deadline)
	return err
}

func (e *Engine) flush(deadline time.Time) (storage.Boundary, error) {
	return e.journal.Flush(deadline)
}

func (e *Engine) operation(r protocol.Request, deadline time.Time) (protocol.Response, error) {
	id := r.Action.(contracts.OperationGet).OperationID
	receipt, err := e.journal.Lookup(id, deadline)
	if err != nil && err != fault.NotFound {
		return protocol.Response{}, err
	}
	result, err := encoded(map[string]string{"operation_id": id, "state": receipt.State})
	response := protocol.Response{Version: 2, RequestID: r.RequestID, Status: "ok", Result: result}
	if receipt.Sequence != 0 {
		response.Receipts = []storage.Receipt{receipt}
	}
	return response, err
}
