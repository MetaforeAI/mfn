package storage

import (
	"errors"
	"time"

	"github.com/mfn/layer3_alm/internal/v2/fault"
	"github.com/mfn/layer3_alm/internal/v2/secure"
)

// MergeStats describes the last checkpoint built: how long it took (and its copy, replay and
// verification steps), the rows it wrote and read back, and the size of the file it produced.
type MergeStats struct {
	Duration             time.Duration
	Copy, Replay, Verify time.Duration
	Reads, Writes        uint64
	Bytes                uint64
}

// LastMerge is the last checkpoint built, published or not.
func (j *Journal) LastMerge() MergeStats {
	j.mu.Lock()
	defer j.mu.Unlock()
	return j.last
}

// Merge folds the sealed journal into a new complete checkpoint: the previous checkpoint's
// rows plus every sealed event. Its cost grows with the pool; the write path waits only for
// its seal and its publication, each a few synchronized metadata writes.
func (j *Journal) Merge(adapter Adapter, budget Budget) (Snapshot, error) {
	stats, started := MergeStats{}, time.Now()
	defer func() {
		stats.Duration = time.Since(started)
		j.mu.Lock()
		j.last = stats
		j.mu.Unlock()
	}()
	root, err := secure.Open(j.config.SnapshotRoot)
	if err != nil {
		return Snapshot{}, err
	}
	defer root.Close()
	lease, err := j.jobs.wait(root, budget)
	if err != nil {
		return Snapshot{}, err
	}
	defer lease.Close()
	snapshot, err := j.merge(adapter, budget, &stats)
	if err != nil {
		return Snapshot{}, err
	}
	return snapshot, j.collect(budget.Deadline)
}

func (j *Journal) merge(adapter Adapter, budget Budget, stats *MergeStats) (Snapshot, error) {
	view, err := j.capture(budget)
	if err != nil {
		return Snapshot{}, err
	}
	defer view.Close()
	j.phase("captured")
	snapshot, err := j.build(view, adapter, budget, stats)
	if err != nil {
		return Snapshot{}, err
	}
	j.phase("candidate")
	if err := j.publish(snapshot, budget); err != nil {
		// A fenced writer may have published it: the rename can succeed before the directory
		// sync fails. Only a publication refused before the manifest was written removes it.
		if !j.failed.Load() {
			j.dir.Remove(snapshot.File.Path)
		}
		return Snapshot{}, err
	}
	j.phase("published")
	return snapshot, nil
}

func (j *Journal) publish(snapshot Snapshot, budget Budget) error {
	if err := budget.check(); err != nil {
		return err
	}
	if err := secure.Until(&j.disk, budget.Deadline); err != nil {
		return err
	}
	defer j.disk.Unlock()
	if j.failed.Load() {
		return fault.WriterFailed
	}
	// Capacity is refused before anything is written; any other failure may follow the rename.
	if err := j.publishSnapshot(snapshot); err != nil && !errors.Is(err, fault.Capacity) {
		j.Fence(err)
		return err
	} else if err != nil {
		return err
	}
	return nil
}

func (j *Journal) publishSnapshot(snapshot Snapshot) error {
	body := copyBody(j.root.Body)
	if body.Snapshot != nil {
		body.RetiredFiles = append(body.RetiredFiles, body.Snapshot.File)
	}
	body.Snapshot = &snapshot
	body.SealedSegments = []Segment{}
	for _, segment := range j.root.Body.SealedSegments {
		if segment.EndingSequence <= snapshot.CoveredSequence {
			body.RetiredFiles = append(body.RetiredFiles, segment.File)
			continue
		}
		body.SealedSegments = append(body.SealedSegments, segment)
	}
	if len(body.RetiredFiles) > MaxRetiredFiles {
		return fault.Capacity
	}
	return j.install(body)
}

// Seal closes the active segment when a checkpoint is published, so the checkpoint and the
// sealed segments hold every committed event at the returned boundary; it copies no row. With
// no checkpoint published, or MaxSealedSegments already sealed, it reports false and does
// nothing: the caller merges instead.
func (j *Journal) Seal(deadline time.Time) (Snapshot, bool, error) {
	if _, err := j.Flush(deadline); err != nil {
		return Snapshot{}, false, err
	}
	if err := secure.Until(&j.disk, deadline); err != nil {
		return Snapshot{}, false, err
	}
	defer j.disk.Unlock()
	if j.failed.Load() {
		return Snapshot{}, false, fault.WriterFailed
	}
	if j.root.Body.Snapshot == nil {
		return Snapshot{}, false, nil
	}
	if err := j.seal(); errors.Is(err, fault.Capacity) {
		return Snapshot{}, false, nil
	} else if err != nil {
		j.Fence(err)
		return Snapshot{}, false, err
	}
	return *j.root.Body.Snapshot, true, nil
}

func (j *Journal) phase(name string) {
	if j.config.Phase != nil {
		j.config.Phase(name)
	}
}
