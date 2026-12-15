package storage

import (
	"io"
	"math"
	"os"

	"github.com/mfn/layer3_alm/internal/v2/contracts"
	"github.com/mfn/layer3_alm/internal/v2/fault"
)

type scanResult struct {
	sequence uint64
	good     int64
}

func scan(file *os.File, generation string, start uint64, apply func(Event) error) (scanResult, error) {
	result := scanResult{start - 1, 24}
	if err := header(file, generation, false); err != nil {
		return result, err
	}
	batch := make([]Event, 0, 128)
	position, bytes := int64(24), int64(0)
	for {
		record, next, err := readRecord(file, position)
		if err == io.EOF || err == io.ErrUnexpectedEOF {
			return result, nil
		}
		if err != nil {
			return result, err
		}
		if record.Kind == "event" {
			if err := scanEvent(&batch, record, generation, result.sequence); err != nil {
				return result, err
			}
			bytes += next - position
			if len(batch) > 1 && bytes > 1024*1024 {
				return result, fault.Corrupt
			}
		} else {
			if len(batch) == 0 || *record.Count != uint64(len(batch)) || *record.Sequence != result.sequence+uint64(len(batch)) {
				return result, fault.Corrupt
			}
			if err := applyBatch(batch, apply); err != nil {
				return result, err
			}
			result.sequence, result.good = *record.Sequence, next
			batch, bytes = batch[:0], 0
		}
		position = next
	}
}

func scanEvent(batch *[]Event, record walRecord, generation string, sequence uint64) error {
	if len(*batch) == 128 || sequence >= math.MaxUint64-uint64(len(*batch))-1 {
		return fault.Corrupt
	}
	r := *record.Receipt
	if !contracts.SameUUID(r.StoreGeneration, generation) || r.Sequence != sequence+uint64(len(*batch))+1 {
		return fault.Corrupt
	}
	id, err := contracts.NormalizeUUID(r.OperationID, true)
	if err != nil {
		return fault.Corrupt
	}
	r.OperationID = id
	*batch = append(*batch, Event{r, *record.IntentHash, record.Payload})
	return nil
}

func applyBatch(batch []Event, apply func(Event) error) error {
	for _, event := range batch {
		if err := apply(event); err != nil {
			return err
		}
	}
	return nil
}
