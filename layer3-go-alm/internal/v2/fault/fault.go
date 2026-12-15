// Package fault defines bounded, stable errors shared by ALM components.
package fault

import "errors"

var (
	Deadline        = errors.New("deadline")
	Capacity        = errors.New("capacity")
	Overloaded      = errors.New("overloaded")
	ReceiptCapacity = errors.New("receipt_capacity")
	Paused          = errors.New("admission_paused")
	Closed          = errors.New("closed")
	WriterFailed    = errors.New("writer_failed")
	Conflict        = errors.New("conflict")
	NotFound        = errors.New("not_found")
	Corrupt         = errors.New("corrupt_storage")
	Unsupported     = errors.New("unsupported_storage")
	Unsafe          = errors.New("unsafe_path_or_permissions")
	Locked          = errors.New("locked")
)

func Retryable(err error) bool {
	return errors.Is(err, Deadline) || errors.Is(err, Overloaded) || errors.Is(err, Paused) || errors.Is(err, WriterFailed) || errors.Is(err, Locked)
}
