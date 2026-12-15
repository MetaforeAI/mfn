// Package protocol contains the ALM implementation of the frozen v2 boundary.
package protocol

import (
	"encoding/json"
	"time"

	"github.com/mfn/layer3_alm/internal/v2/intent"
)

type Envelope struct {
	Version     uint8           `json:"version"`
	RequestID   string          `json:"request_id"`
	Operation   string          `json:"operation"`
	PoolID      *string         `json:"pool_id"`
	Payload     json.RawMessage `json:"payload"`
	TimeoutMS   *uint64         `json:"timeout_ms"`
	OperationID *string         `json:"operation_id"`
	Durability  *string         `json:"durability"`
}

type Request struct {
	Envelope
	Action   any
	Mutation bool
}

func (r Request) Deadline(first time.Time) time.Time {
	ms := uint64(5000)
	if r.TimeoutMS != nil {
		ms = *r.TimeoutMS
	}
	return first.Add(time.Duration(ms) * time.Millisecond)
}

func (r Request) IntentHash() ([32]byte, error) {
	return intent.TypedHash(struct {
		Operation string  `json:"operation"`
		PoolID    *string `json:"pool_id"`
		Payload   any     `json:"payload"`
	}{r.Operation, r.PoolID, intended(r.Action)})
}

// intended is the hashed form of an action: its own Intent when it names one.
func intended(action any) any {
	if value, ok := action.(interface{ Intent() any }); ok {
		return value.Intent()
	}
	return action
}

type WireError struct {
	Code      string `json:"code"`
	Message   string `json:"message"`
	Retryable bool   `json:"retryable"`
}

func (e *WireError) Error() string { return e.Code + ": " + e.Message }

func Error(code string, retryable bool) *WireError {
	return &WireError{code, "ALM " + code, retryable}
}

type Response struct {
	Version   uint8           `json:"version"`
	RequestID string          `json:"request_id"`
	Status    string          `json:"status"`
	Result    json.RawMessage `json:"result,omitempty"`
	Error     *WireError      `json:"error,omitempty"`
	Receipts  any             `json:"receipts,omitempty"`
}
