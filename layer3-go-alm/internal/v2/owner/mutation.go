package owner

import (
	"encoding/json"
	"time"

	"github.com/mfn/layer3_alm/internal/v2/contracts"
	"github.com/mfn/layer3_alm/internal/v2/protocol"
	"github.com/mfn/layer3_alm/internal/v2/secure"
	"github.com/mfn/layer3_alm/internal/v2/storage"
)

// admit returns the prepared operation result; a duplicate operation_id returns nil.
func (e *Engine) admit(r protocol.Request, deadline time.Time) (storage.Receipt, []byte, error) {
	hash, err := r.IntentHash()
	if err != nil {
		return storage.Receipt{}, nil, err
	}
	if err := secure.Until(&e.mutation, deadline); err != nil {
		return storage.Receipt{}, nil, err
	}
	defer e.mutation.Unlock()
	if err := e.checkOpen(deadline); err != nil {
		return storage.Receipt{}, nil, err
	}
	receipt, duplicate, err := e.journal.Probe(*r.OperationID, hash, deadline)
	if err != nil || duplicate {
		return receipt, nil, err
	}
	tx, err := e.state.Begin(deadline)
	if err != nil {
		return receipt, nil, err
	}
	defer tx.Close()
	prepared, err := tx.Prepare(r, receipt.Identity(), uint64(time.Now().UnixMicro()), deadline)
	if err != nil {
		return receipt, nil, err
	}
	err = e.journal.Admit(receipt, hash, prepared.Payload, prepared.Apply, deadline)
	return receipt, prepared.Result, err
}

func (e *Engine) mutate(r protocol.Request, deadline time.Time) (protocol.Response, error) {
	receipt, result, err := e.admit(r, deadline)
	if err != nil {
		return protocol.Response{}, err
	}
	if r.Durability == nil || *r.Durability == "committed" {
		receipt = e.journal.Wait(receipt, deadline)
	} else {
		receipt.State = e.journal.Status(receipt.Identity())
	}
	status := receipt.State
	if status == "accepted" && (r.Durability == nil || *r.Durability == "committed") || status == "unknown" {
		status = "pending"
	}
	if status == "failed" {
		return protocol.Response{Version: 2, RequestID: r.RequestID, Status: "error", Error: protocol.Error("writer_failed", true), Receipts: []storage.Receipt{receipt}}, nil
	}
	if result == nil {
		result, err = e.mutationResult(r, receipt.Sequence, deadline)
	}
	return protocol.Response{Version: 2, RequestID: r.RequestID, Status: status, Result: result, Receipts: []storage.Receipt{receipt}}, err
}

// mutationResult answers without a prepared result: the stable target, or for a
// retried observe the experience's links as they are now.
func (e *Engine) mutationResult(r protocol.Request, sequence uint64, deadline time.Time) ([]byte, error) {
	if value, ok := r.Action.(contracts.Observe); ok {
		return e.state.ObserveResultAt(*r.PoolID, value, sequence, deadline)
	}
	return json.Marshal(stableTarget(r))
}

func stableTarget(r protocol.Request) map[string]string {
	result := map[string]string{"pool_id": *r.PoolID}
	if v, ok := r.Action.(contracts.MemoryRef); ok {
		result["memory_id"] = v.MemoryID
	}
	return result
}
