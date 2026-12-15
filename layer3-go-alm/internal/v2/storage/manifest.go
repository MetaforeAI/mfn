package storage

import (
	"math"
	"strings"

	"github.com/mfn/layer3_alm/internal/v2/contracts"
	"github.com/mfn/layer3_alm/internal/v2/fault"
	"github.com/mfn/layer3_alm/internal/v2/intent"
	"github.com/mfn/layer3_alm/internal/v2/secure"
)

type File struct {
	Path   string   `json:"path"`
	Bytes  uint64   `json:"bytes"`
	SHA256 [32]byte `json:"sha256"`
}
type Segment struct {
	File             File   `json:"file"`
	StartingSequence uint64 `json:"starting_sequence"`
	EndingSequence   uint64 `json:"ending_sequence"`
}
type Snapshot struct {
	CheckpointID    string `json:"checkpoint_id"`
	CreatedAtUS     uint64 `json:"created_at_us"`
	CoveredSequence uint64 `json:"covered_sequence"`
	ReceiptCutoffUS uint64 `json:"receipt_cutoff_us"`
	File            File   `json:"file"`
}
type ManifestBody struct {
	Version                uint8     `json:"version"`
	IntentEncoding         string    `json:"intent_encoding"`
	Owner                  string    `json:"owner"`
	StoreGeneration        string    `json:"store_generation"`
	Snapshot               *Snapshot `json:"snapshot"`
	SealedSegments         []Segment `json:"sealed_segments"`
	ActivePath             string    `json:"active_path"`
	ActiveStartingSequence uint64    `json:"active_starting_sequence"`
	RetiredFiles           []File    `json:"retired_files"`
}
type Manifest struct {
	Body   ManifestBody `json:"body"`
	SHA256 [32]byte     `json:"sha256"`
}

func makeManifest(body ManifestBody) (Manifest, error) {
	if err := body.validate(); err != nil {
		return Manifest{}, err
	}
	hash, err := intent.TypedHash(body)
	return Manifest{body, hash}, err
}

func (m Manifest) validate() error {
	expected, err := makeManifest(m.Body)
	if err != nil {
		return err
	}
	if expected.SHA256 != m.SHA256 {
		return fault.Corrupt
	}
	return nil
}

func (b ManifestBody) validate() error {
	if b.Version != 2 || b.IntentEncoding != "MFN-CI2" || b.Owner != "layer3" {
		return fault.Unsupported
	}
	if _, err := contracts.NormalizeUUID(b.StoreGeneration, false); err != nil {
		return fault.Corrupt
	}
	if !walName(b.ActivePath) || len(b.SealedSegments)+len(b.RetiredFiles) > 4096 {
		return fault.Corrupt
	}
	paths := map[string]bool{b.ActivePath: true}
	next := uint64(1)
	if b.Snapshot != nil {
		s := b.Snapshot
		if !snapshotValid(*s) {
			return fault.Corrupt
		}
		paths[s.File.Path] = true
		if s.File.Path == b.ActivePath {
			return fault.Corrupt
		}
		next = s.CoveredSequence + 1
	}
	for _, segment := range b.SealedSegments {
		if !walName(segment.File.Path) || paths[segment.File.Path] || segment.File.Bytes < 24 || segment.StartingSequence != next || segment.EndingSequence < next || segment.EndingSequence == math.MaxUint64 {
			return fault.Corrupt
		}
		paths[segment.File.Path] = true
		next = segment.EndingSequence + 1
	}
	if b.ActiveStartingSequence != next {
		return fault.Corrupt
	}
	for _, file := range b.RetiredFiles {
		if !canonicalName(file.Path) || paths[file.Path] {
			return fault.Corrupt
		}
		paths[file.Path] = true
	}
	return nil
}

func snapshotValid(s Snapshot) bool {
	id, err := contracts.NormalizeUUID(s.CheckpointID, false)
	return err == nil && s.File.Path == "checkpoint-"+id+".mdb" && s.File.Bytes > 0 && s.CoveredSequence != math.MaxUint64 && s.ReceiptCutoffUS <= s.CreatedAtUS
}

func walName(name string) bool {
	if name == "journal.v2" {
		return true
	}
	if !secure.Name(name) || !strings.HasSuffix(name, ".v2") {
		return false
	}
	prefix := "wal-"
	if strings.HasPrefix(name, "pin-wal-") {
		prefix = "pin-wal-"
	}
	if !strings.HasPrefix(name, prefix) {
		return false
	}
	_, err := contracts.NormalizeUUID(strings.TrimSuffix(strings.TrimPrefix(name, prefix), ".v2"), false)
	return err == nil
}

func canonicalName(name string) bool {
	if walName(name) {
		return true
	}
	if !strings.HasPrefix(name, "checkpoint-") || !strings.HasSuffix(name, ".mdb") {
		return false
	}
	_, err := contracts.NormalizeUUID(strings.TrimSuffix(strings.TrimPrefix(name, "checkpoint-"), ".mdb"), false)
	return err == nil
}

// install publishes a manifest. An error after the rename (the directory sync, or the test
// seam Config.Inject("published")) leaves the new manifest possibly published on disk while the
// in-memory root is the old one; every caller then fences the writer.
func (d *Journal) install(body ManifestBody) error {
	m, data, err := encodeManifest(body)
	if err != nil {
		return err
	}
	if err = d.dir.Atomic("manifest.v2.json", data); err != nil {
		return err
	}
	if d.config.Inject != nil {
		if err := d.config.Inject("published"); err != nil {
			return err
		}
	}
	d.root = m
	return nil
}

func descriptor(d *secure.Dir, name string) (File, error) {
	size, hash, err := d.Digest(name)
	return File{name, size, hash}, err
}

func verified(d *secure.Dir, file File) error {
	actual, err := descriptor(d, file.Path)
	if err != nil {
		return err
	}
	if actual != file {
		return fault.Corrupt
	}
	return nil
}
