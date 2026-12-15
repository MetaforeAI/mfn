package storage

import (
	"time"

	"github.com/google/uuid"
	"github.com/mfn/layer3_alm/internal/v2/fault"
	"github.com/mfn/layer3_alm/internal/v2/secure"
)

func copyBody(body ManifestBody) ManifestBody {
	body.SealedSegments = append([]Segment{}, body.SealedSegments...)
	body.RetiredFiles = append([]File{}, body.RetiredFiles...)
	return body
}

// seal closes the active segment, with the disk gate held; no admission/canonical lock is held
// across storage I/O. With nothing journalled since the last seal it adds no segment; with
// MaxSealedSegments already sealed it answers capacity and changes nothing.
func (j *Journal) seal() error {
	body := copyBody(j.root.Body)
	if j.sequence < body.ActiveStartingSequence {
		return nil
	}
	if len(body.SealedSegments) >= MaxSealedSegments {
		return fault.Capacity
	}
	if err := j.file.Sync(); err != nil {
		return err
	}
	old, err := descriptor(j.dir, body.ActivePath)
	if err != nil {
		return err
	}
	body.SealedSegments = append(body.SealedSegments, Segment{old, body.ActiveStartingSequence, j.sequence})
	body.ActivePath = "wal-" + uuid.NewString() + ".v2"
	body.ActiveStartingSequence = j.sequence + 1
	file, err := j.newWAL(body.ActivePath, j.generation)
	if err != nil {
		return err
	}
	if err := j.install(body); err != nil {
		file.Close()
		return err
	}
	oldFile := j.file
	j.file = file
	if err := oldFile.Close(); err != nil {
		return err
	}
	return nil
}

// collect removes retired files no pin protects. Each is hashed before removal (a corrupt
// one is kept and reported) with the disk gate released; the gate is held only to read the
// retired list and to publish it without the files removed.
func (j *Journal) collect(deadline time.Time) error {
	candidates, err := j.collectable(deadline)
	if err != nil {
		return err
	}
	removed := map[string]bool{}
	for _, file := range candidates {
		if err := j.discard(file); err != nil {
			return err
		}
		removed[file.Path] = true
	}
	if len(removed) == 0 {
		return nil
	}
	if err := j.dir.Sync(); err != nil {
		return err
	}
	j.phase("collected")
	return j.forget(removed, deadline)
}

// discard removes a retired file whose contents still match its descriptor; one already gone
// is fine, a corrupt one is kept and reported.
func (j *Journal) discard(file File) error {
	err := verified(j.dir, file)
	if missing(err) {
		return nil
	}
	if err != nil {
		return err
	}
	if err := j.dir.Remove(file.Path); err != nil && !missing(err) {
		return err
	}
	return nil
}

func (j *Journal) collectable(deadline time.Time) ([]File, error) {
	if err := secure.Until(&j.disk, deadline); err != nil {
		return nil, err
	}
	defer j.disk.Unlock()
	pins, err := j.readPins()
	if err != nil {
		return nil, err
	}
	protected := map[string]bool{}
	for _, pin := range pins {
		protected[pin.ActiveFile.Path] = true
		for _, segment := range pin.Manifest.Body.SealedSegments {
			protected[segment.File.Path] = true
		}
		if pin.Manifest.Body.Snapshot != nil {
			protected[pin.Manifest.Body.Snapshot.File.Path] = true
		}
	}
	candidates := []File{}
	for _, file := range j.root.Body.RetiredFiles {
		if !protected[file.Path] {
			candidates = append(candidates, file)
		}
	}
	return candidates, nil
}

// forget publishes the retired list without the files collect removed; files retired since
// collect read the list stay in it.
func (j *Journal) forget(removed map[string]bool, deadline time.Time) error {
	if err := secure.Until(&j.disk, deadline); err != nil {
		return err
	}
	defer j.disk.Unlock()
	body := copyBody(j.root.Body)
	body.RetiredFiles = []File{}
	for _, file := range j.root.Body.RetiredFiles {
		if !removed[file.Path] {
			body.RetiredFiles = append(body.RetiredFiles, file)
		}
	}
	if len(body.RetiredFiles) > 4096 {
		return fault.Capacity
	}
	return j.install(body)
}
