package graph

import (
	"encoding/json"
	"errors"

	"github.com/mfn/layer3_alm/internal/v2/contracts"
	"github.com/mfn/layer3_alm/internal/v2/fault"
	"github.com/mfn/layer3_alm/internal/v2/jsonx"
)

// ErrFormat refuses a store written by the earlier layer 3, which kept memory records.
var ErrFormat = errors.New("layer 3 store holds format 1 (memory records); this layer keeps only format 3 (memory ids and the links between turns of one session) and does not read or migrate format 1: start layer 3 with an empty store")

// ErrFiredFormat refuses a store whose links were made from what fired with each memory: read
// as links between turns of one session they would be misread.
var ErrFiredFormat = errors.New("layer 3 store holds format 2 (links between each memory and the memories that fired with it); this layer keeps only format 3 (links between turns of one session) and does not read or migrate format 2: start layer 3 with an empty store")

// recordFormat is the stored format of the layer that kept memory records; firedFormat the
// format whose links joined each memory to what fired with it.
const (
	recordFormat = 1
	firedFormat  = 2
)

func typed[T any](body []byte, value T) (any, error) {
	if err := jsonx.Decode(body, &value, true); err != nil {
		return nil, fault.Corrupt
	}
	return value, nil
}

// header names an effect's kind and format; the typed decode that follows checks the rest
// strictly (duplicates, unknown and missing fields), so this one is lenient and single-pass.
type header struct {
	Kind          *string `json:"kind"`
	FormatVersion *uint8  `json:"format_version"`
}

func decode(body []byte) (any, error) {
	var head header
	if json.Unmarshal(body, &head) != nil || head.Kind == nil || head.FormatVersion == nil {
		return nil, fault.Corrupt
	}
	kind, version := *head.Kind, *head.FormatVersion
	if version == recordFormat {
		return nil, ErrFormat
	}
	if version == firedFormat {
		return nil, ErrFiredFormat
	}
	if version != FormatVersion {
		return nil, fault.Unsupported
	}
	return decodeKind(kind, body)
}

func decodeKind(kind string, body []byte) (any, error) {
	switch kind {
	case "pool_put":
		return typed(body, PoolPut{})
	case "pool_delete":
		return typed(body, PoolDelete{})
	case "memory_delete":
		return typed(body, NodeDelete{})
	case "experience_observe":
		return typed(body, Observed{})
	case "node":
		return typed(body, NodeRow{})
	case "link":
		return typed(body, LinkRow{})
	}
	return nil, fault.Unsupported
}

func effectPool(value any) string {
	switch v := value.(type) {
	case PoolPut:
		return v.PoolID
	case PoolDelete:
		return v.PoolID
	case NodeDelete:
		return v.PoolID
	case Observed:
		return v.PoolID
	case NodeRow:
		return v.PoolID
	case LinkRow:
		return v.PoolID
	}
	return ""
}

func validPool(value any) error {
	if !contracts.PoolID(effectPool(value)) {
		return fault.Corrupt
	}
	return nil
}
