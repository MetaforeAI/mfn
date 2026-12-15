package storage

import (
	"errors"
	"os"
	"time"

	"github.com/mfn/layer3_alm/internal/v2/fault"
	"github.com/mfn/layer3_alm/internal/v2/secure"
)

type View struct {
	Root  Manifest
	Files map[string]*os.File
}

func (v *View) Close() {
	for _, file := range v.Files {
		file.Close()
	}
}

// capture seals the active segment and opens the published sources under the disk gate,
// then hashes them after releasing it: the write path waits for one seal, never for the
// hashing of a checkpoint or of the journal.
func (j *Journal) capture(budget Budget) (*View, error) {
	if _, err := j.Flush(budget.Deadline); err != nil {
		return nil, err
	}
	view, err := j.sealAndOpen(budget.Deadline)
	if err != nil {
		return nil, err
	}
	if err := view.verify(budget); err != nil {
		view.Close()
		return nil, err
	}
	return view, nil
}

func (j *Journal) sealAndOpen(deadline time.Time) (*View, error) {
	if err := secure.Until(&j.disk, deadline); err != nil {
		return nil, err
	}
	defer j.disk.Unlock()
	if j.failed.Load() {
		return nil, fault.WriterFailed
	}
	// At MaxSealedSegments the merge covers the segments already sealed and not the active one.
	if err := j.seal(); err != nil && !errors.Is(err, fault.Capacity) {
		j.Fence(err)
		return nil, err
	}
	return openView(j.dir, j.root)
}

// openView opens every published source; an open descriptor keeps its inode readable even
// if a later collection removes the name.
func openView(dir *secure.Dir, root Manifest) (*View, error) {
	view := &View{Manifest{copyBody(root.Body), root.SHA256}, map[string]*os.File{}}
	for _, descriptor := range view.sources() {
		file, err := dir.File(descriptor.Path, false)
		if err != nil {
			view.Close()
			return nil, err
		}
		view.Files[descriptor.Path] = file
	}
	return view, nil
}

func (v *View) sources() []File {
	files := []File{}
	if v.Root.Body.Snapshot != nil {
		files = append(files, v.Root.Body.Snapshot.File)
	}
	for _, segment := range v.Root.Body.SealedSegments {
		files = append(files, segment.File)
	}
	return files
}

// verify checks every source's size and SHA-256 before any of it is read.
func (v *View) verify(budget Budget) error {
	for _, descriptor := range v.sources() {
		if err := verifyFD(v.Files[descriptor.Path], descriptor, budget); err != nil {
			return err
		}
	}
	return nil
}

func (v *View) replay(budget Budget, apply func(Event) error) error {
	for _, segment := range v.Root.Body.SealedSegments {
		callback := func(event Event) error {
			if err := budget.check(); err != nil {
				return err
			}
			return apply(event)
		}
		result, err := scan(v.Files[segment.File.Path], v.Root.Body.StoreGeneration, segment.StartingSequence, callback)
		if err != nil {
			return err
		}
		if result.sequence != segment.EndingSequence || uint64(result.good) != segment.File.Bytes {
			return fault.Corrupt
		}
	}
	return nil
}
