package protocol

import (
	"github.com/mfn/layer3_alm/internal/v2/contracts"
	"github.com/mfn/layer3_alm/internal/v2/jsonx"
)

func decoded[T any](body []byte, value T, validate func(T) error) (any, error) {
	if err := jsonx.Decode(body, &value, false); err != nil {
		return nil, Error("invalid_request", false)
	}
	if validate != nil && validate(value) != nil {
		return nil, Error("invalid_request", false)
	}
	return value, nil
}

func decodeAction(name string, body []byte) (any, error) {
	switch name {
	case "pool.put":
		value, err := decoded(body, contracts.PoolPut{}, nil)
		if err != nil {
			return nil, err
		}
		return value.(contracts.PoolPut).Resolve()
	case "pool.list":
		return decoded(body, contracts.Page{TopK: 10}, contracts.Page.Validate)
	case "memory.delete":
		return decoded(body, contracts.MemoryRef{}, validateMemoryRef)
	case "operation.get":
		return decodeOperation(body)
	case "admin.checkpoint.pin", "admin.checkpoint.release":
		return decodeLease(body)
	default:
		return decoded(body, contracts.Empty{}, nil)
	}
}

func validateMemoryRef(r contracts.MemoryRef) error {
	if !contracts.ID(r.MemoryID) {
		return contracts.ErrRecord
	}
	return nil
}

func decodeOperation(body []byte) (any, error) {
	var value contracts.OperationGet
	if jsonx.Decode(body, &value, false) != nil {
		return nil, Error("invalid_request", false)
	}
	id, err := contracts.NormalizeUUID(value.OperationID, true)
	return contracts.OperationGet{OperationID: id}, err
}

func decodeLease(body []byte) (any, error) {
	var value contracts.CheckpointRef
	if jsonx.Decode(body, &value, false) != nil {
		return nil, Error("invalid_request", false)
	}
	id, err := contracts.NormalizeUUID(value.LeaseID, false)
	return contracts.CheckpointRef{LeaseID: id}, err
}
