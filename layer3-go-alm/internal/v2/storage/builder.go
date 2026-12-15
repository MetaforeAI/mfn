package storage

import (
	"runtime"
	"time"

	"github.com/bmatsuo/lmdb-go/lmdb"
	"github.com/google/uuid"
	"github.com/mfn/layer3_alm/internal/v2/fault"
	"github.com/mfn/layer3_alm/internal/v2/jsonx"
)

// build writes an unpublished candidate: the previous checkpoint's rows, then every event of
// the sealed segments, verified; the caller publishes it or removes it.
func (j *Journal) build(view *View, adapter Adapter, budget Budget, stats *MergeStats) (Snapshot, error) {
	id := uuid.NewString()
	name := "checkpoint-" + id + ".mdb"
	cutoff := nowUS()
	boundary := Boundary{j.generation, view.Root.Body.ActiveStartingSequence - 1}
	if err := j.construct(name, view, adapter, metadata{boundary, cutoff}, budget, stats); err != nil {
		return Snapshot{}, err
	}
	file, err := descriptor(j.dir, name)
	if err != nil {
		j.dir.Remove(name)
		return Snapshot{}, err
	}
	stats.Bytes = file.Bytes
	return Snapshot{id, cutoff, boundary.Sequence, cutoff, file}, nil
}

func (j *Journal) construct(name string, view *View, adapter Adapter, meta metadata, budget Budget, stats *MergeStats) error {
	file, err := j.dir.File(name, true)
	if err != nil {
		return err
	}
	if err := file.Close(); err != nil {
		return err
	}
	lock, err := j.dir.File(name+"-lock", true)
	if err != nil {
		j.dir.Remove(name)
		return err
	}
	lock.Close()
	success := false
	defer func() {
		j.dir.Remove(name + "-lock")
		if !success {
			j.dir.Remove(name)
		}
	}()
	runtime.LockOSThread()
	defer runtime.UnlockOSThread()
	env, err := createEnv(j.dir.ProcPath(name))
	if err != nil {
		return err
	}
	err = writeCandidate(env, view, adapter, meta, budget, stats)
	env.Close()
	if err != nil {
		return err
	}
	if err := j.dir.Sync(); err != nil {
		return err
	}
	success = true
	return nil
}

// createEnv opens an unpublished candidate. Its bounded transactions commit without a
// sync (NoSync): writeCandidate syncs the whole file once, before it can be published, so a
// crash before then leaves only an unpublished candidate.
func createEnv(path string) (*lmdb.Env, error) {
	env, err := lmdb.NewEnv()
	if err != nil {
		return nil, err
	}
	if err := env.SetMaxDBs(4); err != nil {
		env.Close()
		return nil, err
	}
	if err := env.SetMapSize(4 * 1024 * 1024 * 1024); err != nil {
		env.Close()
		return nil, err
	}
	if err := env.Open(path, lmdb.NoSubdir|lmdb.NoSync, 0600); err != nil {
		env.Close()
		return nil, err
	}
	return env, nil
}

func writeCandidate(env *lmdb.Env, view *View, adapter Adapter, meta metadata, budget Budget, stats *MergeStats) error {
	r := &Rows{env: env, budget: budget}
	defer func() { stats.Reads, stats.Writes = r.reads, r.writes }()
	if err := env.Update(func(tx *lmdb.Txn) error { return r.initialize(tx, meta) }); err != nil {
		return err
	}
	var err error
	if r.tx, err = env.BeginTxn(nil, 0); err != nil {
		return err
	}
	defer func() {
		if r.tx != nil {
			r.tx.Abort()
		}
	}()
	if err := fill(r, view, adapter, meta, stats); err != nil {
		return err
	}
	if err := r.tx.Drop(r.marks, true); err != nil {
		return err
	}
	if err := r.tx.Commit(); err != nil {
		r.tx = nil
		return err
	}
	r.tx = nil
	return env.Sync(true)
}

// fill copies the previous checkpoint, folds the sealed events in and verifies the result,
// timing each step.
func fill(r *Rows, view *View, adapter Adapter, meta metadata, stats *MergeStats) error {
	step := time.Now()
	if err := copyPrevious(r, view, meta.ReceiptCutoffUS); err != nil {
		return err
	}
	stats.Copy, step = time.Since(step), time.Now()
	if err := view.replay(r.budget, func(event Event) error {
		if err := adapter.Reduce(r, event); err != nil {
			return err
		}
		event.Receipt.State = "committed"
		return r.entry(Entry{event.Receipt, event.IntentHash}, meta.ReceiptCutoffUS)
	}); err != nil {
		return err
	}
	stats.Replay, step = time.Since(step), time.Now()
	err := adapter.VerifyRows(r, meta.Boundary)
	stats.Verify = time.Since(step)
	return err
}

func (r *Rows) initialize(tx *lmdb.Txn, meta metadata) error {
	var err error
	if r.canonical, err = tx.OpenDBI("canonical", lmdb.Create); err != nil {
		return err
	}
	if r.receipts, err = tx.OpenDBI("receipts", lmdb.Create); err != nil {
		return err
	}
	if r.marks, err = tx.OpenDBI("marks", lmdb.Create); err != nil {
		return err
	}
	db, err := tx.OpenDBI("metadata", lmdb.Create)
	if err != nil {
		return err
	}
	body, err := jsonx.Encode(meta, 4096)
	if err != nil {
		return err
	}
	return tx.Put(db, []byte("boundary"), body, 0)
}

// copyPrevious streams the previous checkpoint's rows, in key order, into the empty candidate.
// Its file was hashed before this read, and VerifyRows checks every row of the candidate
// afterwards, so a row is decoded once per checkpoint, not once per copy.
func copyPrevious(target *Rows, view *View, cutoff uint64) error {
	if view.Root.Body.Snapshot == nil {
		return nil
	}
	r, err := readSnapshot(view)
	if err != nil {
		return err
	}
	defer r.env.Close()
	if err := r.rows(r.canonical, target.appendRow); err != nil {
		return err
	}
	return r.rows(r.receipts, func(k, v []byte) error {
		entry, err := decodeEntry(k, v, r.metadata.Boundary)
		if err != nil {
			return err
		}
		return target.entry(entry, cutoff)
	})
}

func (r *Rows) entry(entry Entry, cutoff uint64) error {
	if entry.Receipt.State != "committed" {
		return fault.Corrupt
	}
	if issuedUS(entry.Receipt.OperationID)+604800000000 < cutoff {
		return nil
	}
	body, err := jsonx.Encode(entry, jsonx.MaxBytes)
	if err != nil {
		return err
	}
	return r.put(r.receipts, []byte(entry.Receipt.OperationID), body, lmdb.NoOverwrite)
}
