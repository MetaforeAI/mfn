package storage

import (
	"bytes"
	"encoding/binary"

	"github.com/bmatsuo/lmdb-go/lmdb"
	"github.com/mfn/layer3_alm/internal/v2/fault"
	"github.com/mfn/layer3_alm/internal/v2/jsonx"
)

// Rows rolls bounded transactions in an unpublished immutable candidate only.
type Rows struct {
	env                 *lmdb.Env
	tx                  *lmdb.Txn
	canonical, receipts lmdb.DBI
	marks               lmdb.DBI
	rows, bytes         int
	budget              Budget
	reads, writes       uint64
}

func (r *Rows) account(size int) error {
	if err := r.budget.check(); err != nil {
		return err
	}
	r.rows++
	r.writes++
	r.bytes += size
	if r.rows < 128 && r.bytes < 1024*1024 {
		return nil
	}
	if err := r.tx.Commit(); err != nil {
		r.tx = nil
		return err
	}
	tx, err := r.env.BeginTxn(nil, 0)
	r.tx = tx
	r.rows, r.bytes = 0, 0
	return err
}

func validRow(key, value []byte) bool {
	return len(key) != 0 && len(key) <= 511 && len(value) <= jsonx.MaxBytes
}

func (r *Rows) Put(key, value []byte) error { return r.put(r.canonical, key, value, 0) }

// appendRow puts a row whose key sorts after every row already written: copying a previous
// checkpoint in its own order fills pages completely instead of splitting them.
func (r *Rows) appendRow(key, value []byte) error { return r.put(r.canonical, key, value, lmdb.Append) }

func (r *Rows) put(db lmdb.DBI, key, value []byte, flags uint) error {
	if !validRow(key, value) {
		return fault.Capacity
	}
	if err := r.tx.Put(db, key, value, flags); err != nil {
		return err
	}
	return r.account(len(key) + len(value))
}

func (r *Rows) Get(key []byte) ([]byte, error) {
	r.reads++
	value, err := r.tx.Get(r.canonical, key)
	if lmdb.IsNotFound(err) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	if !validRow(key, value) {
		return nil, fault.Corrupt
	}
	return value, nil
}

func (r *Rows) Delete(key []byte) error {
	if !validRow(key, nil) {
		return fault.Capacity
	}
	if err := r.tx.Del(r.canonical, key, nil); err != nil && !lmdb.IsNotFound(err) {
		return err
	}
	return r.account(len(key))
}

// Next copies one row and closes its cursor before a reducer can roll the txn.
func (r *Rows) Next(prefix, after []byte) ([]byte, []byte, error) {
	if err := r.budget.check(); err != nil {
		return nil, nil, err
	}
	r.reads++
	cursor, err := r.tx.OpenCursor(r.canonical)
	if err != nil {
		return nil, nil, err
	}
	defer cursor.Close()
	seek := prefix
	if after != nil {
		seek = after
	}
	operation := uint(lmdb.SetRange)
	if len(seek) == 0 {
		operation = lmdb.First
	}
	key, value, err := cursor.Get(seek, nil, operation)
	if err == nil && after != nil && bytes.Equal(key, after) {
		key, value, err = cursor.Get(nil, nil, lmdb.Next)
	}
	if lmdb.IsNotFound(err) || err == nil && !bytes.HasPrefix(key, prefix) {
		return nil, nil, nil
	}
	if err != nil {
		return nil, nil, err
	}
	if !validRow(key, value) {
		return nil, nil, fault.Corrupt
	}
	return append([]byte{}, key...), append([]byte{}, value...), nil
}

func (r *Rows) DeletePrefix(prefix []byte) error {
	for {
		key, _, err := r.Next(prefix, nil)
		if err != nil || key == nil {
			return err
		}
		if err := r.Delete(key); err != nil {
			return err
		}
	}
}

// Mark records, in the candidate only, that the item at key was cleared by the event at
// sequence. Marks live in their own database, dropped before the candidate is committed: a
// published checkpoint never holds one.
func (r *Rows) Mark(key []byte, sequence uint64) error {
	return r.put(r.marks, key, binary.BigEndian.AppendUint64(nil, sequence), 0)
}

// Cleared is the sequence of the latest mark at key.
func (r *Rows) Cleared(key []byte) (uint64, bool, error) {
	r.reads++
	value, err := r.tx.Get(r.marks, key)
	if lmdb.IsNotFound(err) {
		return 0, false, nil
	}
	if err != nil {
		return 0, false, err
	}
	if len(value) != 8 {
		return 0, false, fault.Corrupt
	}
	return binary.BigEndian.Uint64(value), true, nil
}

// Marked reports whether any mark exists.
func (r *Rows) Marked() (bool, error) {
	stat, err := r.tx.Stat(r.marks)
	if err != nil {
		return false, err
	}
	return stat.Entries != 0, nil
}
