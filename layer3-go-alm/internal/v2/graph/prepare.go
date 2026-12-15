package graph

import (
	"time"

	"github.com/mfn/layer3_alm/internal/v2/contracts"
	"github.com/mfn/layer3_alm/internal/v2/fault"
	"github.com/mfn/layer3_alm/internal/v2/jsonx"
	"github.com/mfn/layer3_alm/internal/v2/protocol"
)

func (tx *Tx) Prepare(r protocol.Request, identity contracts.ReceiptIdentity, now uint64, deadline time.Time) (Prepared, error) {
	if !time.Now().Before(deadline) {
		return Prepared{}, fault.Deadline
	}
	name := *r.PoolID
	switch value := r.Action.(type) {
	case contracts.Descriptor:
		return tx.prepareEffect(poolPut(name, value))
	case contracts.Empty:
		return tx.prepareEffect(poolDelete(name))
	case contracts.MemoryRef:
		return tx.prepareEffect(nodeDelete(name, value.MemoryID))
	case contracts.Observe:
		return tx.prepareObserve(name, value, identity, now)
	}
	return Prepared{}, fault.Unsupported
}

func (tx *Tx) prepareEffect(value any) (Prepared, error) {
	if err := validPool(value); err != nil {
		return Prepared{}, err
	}
	payload, err := jsonx.Encode(value, jsonx.MaxBytes)
	if err != nil {
		return Prepared{}, err
	}
	apply, err := tx.change(value)
	return Prepared{Apply: apply, Payload: payload}, err
}

// change validates an effect against current state and returns its application.
func (tx *Tx) change(value any) (func(), error) {
	switch v := value.(type) {
	case PoolPut:
		return tx.poolPut(v)
	case PoolDelete:
		return tx.poolDelete(v)
	case NodeDelete:
		return tx.nodeDelete(v)
	case Observed:
		return tx.observed(v)
	case NodeRow:
		return tx.observed(observed(v.PoolID, []string{v.MemoryID}, []Link{}))
	case LinkRow:
		return tx.observed(observed(v.PoolID, []string{}, []Link{v.Link}))
	}
	return nil, fault.Unsupported
}
