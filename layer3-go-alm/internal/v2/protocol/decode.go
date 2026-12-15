package protocol

import (
	"bytes"
	"encoding/json"

	"github.com/mfn/layer3_alm/internal/v2/contracts"
	"github.com/mfn/layer3_alm/internal/v2/jsonx"
)

// Decode retains valid correlation on typed rejection; malformed JSON is fatal.
func Decode(body []byte, nowUS uint64) (Request, string, error) {
	var raw map[string]json.RawMessage
	if err := jsonx.Decode(body, &raw, false); err != nil {
		return Request{}, "", Error("invalid_request", false)
	}
	var id string
	if json.Unmarshal(raw["request_id"], &id) != nil || !requestID(id) {
		return Request{}, "", Error("invalid_request", false)
	}
	var envelope Envelope
	if err := jsonx.Decode(body, &envelope, false); err != nil {
		return Request{}, id, Error("invalid_request", false)
	}
	capability, ok := capabilities[envelope.Operation]
	if !ok {
		capability, ok = internal[envelope.Operation]
	}
	if !ok {
		return Request{}, id, Error("unsupported_operation", false)
	}
	if !validEnvelope(envelope, capability, nowUS) {
		return Request{}, id, Error("invalid_request", false)
	}
	if action, matched, err := internalAction(envelope); matched {
		return Request{envelope, action, capability.Mutation}, id, err
	}
	action, err := decodeAction(envelope.Operation, envelope.Payload)
	return Request{envelope, action, capability.Mutation}, id, err
}

type capability struct{ Mutation, Pool bool }

var capabilities = map[string]capability{
	"ping": {}, "health.get": {}, "stats.get": {}, "pool.list": {}, "operation.get": {},
	"pool.put": {true, true}, "pool.delete": {true, true}, "pool.get": {false, true},
	"memory.delete":      {true, true},
	"admin.pause_writes": {}, "admin.resume_writes": {}, "admin.flush": {}, "admin.snapshot": {},
	"admin.checkpoint.pin": {}, "admin.checkpoint.release": {},
}

func validEnvelope(e Envelope, c capability, now uint64) bool {
	if e.Version != 2 || c.Pool != (e.PoolID != nil) || e.PoolID != nil && !contracts.PoolID(*e.PoolID) {
		return false
	}
	if e.TimeoutMS != nil && (*e.TimeoutMS == 0 || *e.TimeoutMS > 30000) || len(e.Payload) == 0 || bytes.TrimSpace(e.Payload)[0] != '{' {
		return false
	}
	if !c.Mutation {
		return e.OperationID == nil && e.Durability == nil
	}
	if e.OperationID == nil || !contracts.InWindow(*e.OperationID, now) || e.Durability != nil && *e.Durability != "accepted" && *e.Durability != "committed" {
		return false
	}
	id, err := contracts.NormalizeUUID(*e.OperationID, true)
	if err != nil {
		return false
	}
	*e.OperationID = id
	return true
}

func requestID(value string) bool {
	if len(value) == 0 || len(value) > 128 {
		return false
	}
	for _, part := range []byte(value) {
		if part >= 'a' && part <= 'z' || part >= 'A' && part <= 'Z' || part >= '0' && part <= '9' || part == '-' || part == '_' {
			continue
		}
		return false
	}
	return true
}

func Capabilities() []string {
	result := make([]string, 0, len(capabilities))
	for name := range capabilities {
		result = append(result, name)
	}
	return result
}
