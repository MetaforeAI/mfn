package storage

import (
	"time"
	"unsafe"

	"github.com/mfn/layer3_alm/internal/v2/secure"
)

type Metrics struct {
	QueuedEvents      int     `json:"queued_events"`
	QueuedBytes       int     `json:"queued_bytes"`
	MaximumEvents     int     `json:"maximum_events"`
	MaximumBytes      int     `json:"maximum_bytes"`
	LedgerEntries     int     `json:"ledger_entries"`
	MaximumReceipts   int     `json:"maximum_receipts"`
	CommittedSequence uint64  `json:"committed_sequence"`
	NextSequence      uint64  `json:"next_sequence"`
	Paused            bool    `json:"paused"`
	Closing           bool    `json:"closing"`
	Stopped           bool    `json:"stopped"`
	Failed            bool    `json:"failed"`
	LastError         *string `json:"last_error"`
	PendingEvents     int     `json:"pending_events"`
	InFlightEvents    int     `json:"in_flight_events"`
}

func (j *Journal) Stats(deadline time.Time) (Metrics, error) {
	if err := secure.Until(&j.mu, deadline); err != nil {
		return Metrics{}, err
	}
	defer j.mu.Unlock()
	j.expire(nowUS())
	var last *string
	if j.lastError != nil {
		text := j.lastError.Error()
		if len(text) > 512 {
			text = text[:512]
		}
		last = &text
	}
	return Metrics{j.events, j.bytes + int(unsafe.Sizeof(j.queue)), j.config.Events, j.config.Bytes, len(j.ledger), j.config.Receipts, j.committed.Load(), j.next, j.paused, j.closing, j.stopped, j.failed.Load(), last, j.count, j.events - j.count}, nil
}

// Durable is what the published checkpoint does not yet cover and how large it is.
type Durable struct {
	JournalBytes    uint64 // sealed segments and the active segment, headers included
	CheckpointBytes uint64 // the published checkpoint file; 0 before the first
	Events          uint64 // committed events after the checkpoint's covered sequence
	Segments        int    // sealed segments the manifest lists
}

func (j *Journal) Durable(deadline time.Time) (Durable, error) {
	if err := secure.Until(&j.disk, deadline); err != nil {
		return Durable{}, err
	}
	defer j.disk.Unlock()
	size, err := fileSize(j.file)
	if err != nil {
		return Durable{}, err
	}
	result := Durable{JournalBytes: uint64(size), Segments: len(j.root.Body.SealedSegments)}
	for _, segment := range j.root.Body.SealedSegments {
		result.JournalBytes += segment.File.Bytes
	}
	covered := uint64(0)
	if s := j.root.Body.Snapshot; s != nil {
		result.CheckpointBytes, covered = s.File.Bytes, s.CoveredSequence
	}
	result.Events = j.committed.Load() - covered
	return result, nil
}
