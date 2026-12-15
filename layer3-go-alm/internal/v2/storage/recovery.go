package storage

import (
	"io"
	"os"

	"github.com/mfn/layer3_alm/internal/v2/fault"
)

func (j *Journal) recover(adapter Adapter) error {
	if err := j.restoreSnapshot(adapter); err != nil {
		return err
	}
	for _, segment := range j.root.Body.SealedSegments {
		if err := verified(j.dir, segment.File); err != nil {
			return err
		}
		result, err := j.recoverFile(segment.File.Path, segment.StartingSequence, adapter)
		if err != nil {
			return err
		}
		if result.sequence != segment.EndingSequence || uint64(result.good) != segment.File.Bytes {
			return fault.Corrupt
		}
	}
	file, err := j.dir.File(j.root.Body.ActivePath, false)
	if err != nil {
		return err
	}
	j.file = file
	result, err := scan(file, j.generation, j.root.Body.ActiveStartingSequence, j.replayer(adapter))
	if err != nil {
		return err
	}
	// Validate all canonical origins/indexes BEFORE any tail truncation.
	if err := adapter.Validate(); err != nil {
		return err
	}
	if err := file.Truncate(result.good); err != nil {
		return err
	}
	if _, err := file.Seek(result.good, io.SeekStart); err != nil {
		return err
	}
	if err := file.Sync(); err != nil {
		return err
	}
	j.sequence, j.next = result.sequence, result.sequence+1
	j.committed.Store(result.sequence)
	j.expire(nowUS())
	return nil
}

func (j *Journal) recoverFile(name string, start uint64, adapter Adapter) (scanResult, error) {
	file, err := j.dir.File(name, false)
	if err != nil {
		return scanResult{}, err
	}
	defer file.Close()
	return scan(file, j.generation, start, j.replayer(adapter))
}

func (j *Journal) replayer(adapter Adapter) func(Event) error {
	return func(event Event) error {
		if _, exists := j.ledger[event.Receipt.OperationID]; exists {
			return fault.Corrupt
		}
		if err := adapter.Replay(event); err != nil {
			return err
		}
		if issuedUS(event.Receipt.OperationID)+604800000000 >= nowUS() {
			if len(j.ledger) >= j.config.Receipts {
				return fault.ReceiptCapacity
			}
			event.Receipt.State = "committed"
			j.insert(Entry{event.Receipt, event.IntentHash})
		}
		return nil
	}
}

func fileSize(file *os.File) (int64, error) {
	info, err := file.Stat()
	if err != nil {
		return 0, err
	}
	return info.Size(), nil
}
