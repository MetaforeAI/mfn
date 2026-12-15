package storage

import (
	"crypto/sha256"
	"fmt"
	"io"
	"os"

	"github.com/bmatsuo/lmdb-go/lmdb"
	"github.com/mfn/layer3_alm/internal/v2/contracts"
	"github.com/mfn/layer3_alm/internal/v2/fault"
	"github.com/mfn/layer3_alm/internal/v2/jsonx"
	"golang.org/x/sys/unix"
)

type metadata struct {
	Boundary        Boundary `json:"boundary"`
	ReceiptCutoffUS uint64   `json:"receipt_cutoff_us"`
}

type reader struct {
	env                 *lmdb.Env
	canonical, receipts lmdb.DBI
	metadata            metadata
}

// verifyFD hashes an open source in 1 MiB chunks, checking budget between them.
func verifyFD(file *os.File, expected File, budget Budget) error {
	if file == nil {
		return fault.Corrupt
	}
	hash := sha256.New()
	buffer := make([]byte, 1024*1024)
	size := uint64(0)
	for {
		if err := budget.check(); err != nil {
			return err
		}
		count, err := file.ReadAt(buffer, int64(size))
		hash.Write(buffer[:count])
		size += uint64(count)
		if err == io.EOF {
			break
		}
		if err != nil {
			return err
		}
	}
	var digest [32]byte
	copy(digest[:], hash.Sum(nil))
	if size != expected.Bytes || digest != expected.SHA256 {
		return fault.Corrupt
	}
	return nil
}

func missing(err error) bool { return os.IsNotExist(err) || err == unix.ENOENT }

func readSnapshot(view *View) (*reader, error) {
	s := view.Root.Body.Snapshot
	if s == nil {
		return nil, fault.NotFound
	}
	file := view.Files[s.File.Path]
	if file == nil {
		return nil, fault.Corrupt
	}
	env, err := lmdb.NewEnv()
	if err != nil {
		return nil, err
	}
	r := &reader{env: env}
	if err := env.SetMaxDBs(3); err != nil {
		env.Close()
		return nil, err
	}
	if err := env.Open(fmt.Sprintf("/proc/self/fd/%d", file.Fd()), lmdb.NoSubdir|lmdb.Readonly|lmdb.NoLock, 0600); err != nil {
		env.Close()
		return nil, err
	}
	err = env.View(func(tx *lmdb.Txn) error { return r.open(tx, *s, view.Root.Body.StoreGeneration) })
	if err != nil {
		env.Close()
		return nil, err
	}
	return r, nil
}

func (r *reader) open(tx *lmdb.Txn, s Snapshot, generation string) error {
	var err error
	if r.canonical, err = tx.OpenDBI("canonical", 0); err != nil {
		return err
	}
	if r.receipts, err = tx.OpenDBI("receipts", 0); err != nil {
		return err
	}
	meta, err := tx.OpenDBI("metadata", 0)
	if err != nil {
		return err
	}
	body, err := tx.Get(meta, []byte("boundary"))
	if err != nil || jsonx.Decode(body, &r.metadata, true) != nil {
		return fault.Corrupt
	}
	if r.metadata.Boundary != (Boundary{generation, s.CoveredSequence}) || r.metadata.ReceiptCutoffUS != s.ReceiptCutoffUS {
		return fault.Corrupt
	}
	return nil
}

func (r *reader) rows(db lmdb.DBI, apply func([]byte, []byte) error) error {
	return r.env.View(func(tx *lmdb.Txn) error {
		cursor, err := tx.OpenCursor(db)
		if err != nil {
			return err
		}
		defer cursor.Close()
		for {
			key, value, err := cursor.Get(nil, nil, lmdb.Next)
			if lmdb.IsNotFound(err) {
				return nil
			}
			if err != nil {
				return err
			}
			if len(key) == 0 || len(key) > 511 || len(value) > jsonx.MaxBytes {
				return fault.Corrupt
			}
			if err := apply(key, value); err != nil {
				return err
			}
		}
	})
}

func decodeEntry(key, body []byte, boundary Boundary) (Entry, error) {
	var entry Entry
	if jsonx.Decode(body, &entry, true) != nil {
		return entry, fault.Corrupt
	}
	r := entry.Receipt
	if r.Identity().Validate() != nil || r.State != "committed" || !contracts.SameUUID(r.StoreGeneration, boundary.StoreGeneration) || r.Sequence > boundary.Sequence || r.OperationID != string(key) {
		return entry, fault.Corrupt
	}
	return entry, nil
}

func (j *Journal) restoreSnapshot(adapter Adapter) error {
	if j.root.Body.Snapshot == nil {
		return nil
	}
	view, err := openView(j.dir, j.root)
	if err != nil {
		return err
	}
	defer view.Close()
	if err := view.verify(Budget{}); err != nil {
		return err
	}
	r, err := readSnapshot(view)
	if err != nil {
		return err
	}
	defer r.env.Close()
	if err := r.rows(r.canonical, func(k, v []byte) error { return adapter.Restore(k, v, r.metadata.Boundary) }); err != nil {
		return err
	}
	return r.rows(r.receipts, func(k, v []byte) error {
		entry, err := decodeEntry(k, v, r.metadata.Boundary)
		if err != nil {
			return err
		}
		if issuedUS(entry.Receipt.OperationID)+604800000000 >= nowUS() {
			if len(j.ledger) >= j.config.Receipts {
				return fault.ReceiptCapacity
			}
			j.insert(entry)
		}
		return nil
	})
}
