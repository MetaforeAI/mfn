// Package contracts holds the layer 3 wire payloads and identities; it holds no memory.
package contracts

import (
	"errors"

	"github.com/google/uuid"
)

// ErrRecord marks a payload outside the contract; the boundary answers invalid_request.
var ErrRecord = errors.New("invalid or unsupported payload")

// ReceiptIdentity names one admitted mutation of this owner's journal.
type ReceiptIdentity struct {
	StoreGeneration string `json:"store_generation"`
	WriterEpoch     string `json:"writer_epoch"`
	Sequence        uint64 `json:"sequence"`
	OperationID     string `json:"operation_id"`
}

func validUUID(text string, operation bool) bool {
	value, err := uuid.Parse(text)
	if err != nil || len(text) != 36 || value == uuid.Nil {
		return false
	}
	return !operation || (value.Version() == 7 && value.Variant() == uuid.RFC4122)
}

func (r ReceiptIdentity) valid() bool {
	return r.Sequence > 0 && validUUID(r.StoreGeneration, false) && validUUID(r.WriterEpoch, false) && validUUID(r.OperationID, true)
}

func (r ReceiptIdentity) Validate() error {
	if !r.valid() {
		return ErrRecord
	}
	return nil
}

func SameUUID(left, right string) bool {
	l, le := uuid.Parse(left)
	r, re := uuid.Parse(right)
	return le == nil && re == nil && l == r
}

func NormalizeUUID(text string, operation bool) (string, error) {
	if !validUUID(text, operation) {
		return "", ErrRecord
	}
	parsed, err := uuid.Parse(text)
	return parsed.String(), err
}

func InWindow(id string, nowUS uint64) bool { return validUUID(id, true) && inWindow(id, nowUS) }

// inWindow admits a UUIDv7 issued at most 300 s ahead of nowUS and at most 7 days before it.
func inWindow(id string, nowUS uint64) bool {
	parsed, err := uuid.Parse(id)
	if err != nil {
		return false
	}
	// google/uuid v1.4 Time() supports UUIDv1/v2, NOT UUIDv7.
	issued := uint64(0)
	for _, part := range parsed[:6] {
		issued = issued<<8 | uint64(part)
	}
	issued *= 1000
	if issued > nowUS && issued-nowUS > 300_000_000 {
		return false
	}
	return nowUS <= issued || nowUS-issued <= 604_800_000_000
}
