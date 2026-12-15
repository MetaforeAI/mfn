package storage

import (
	"strings"

	"github.com/mfn/layer3_alm/internal/v2/contracts"
	"github.com/mfn/layer3_alm/internal/v2/fault"
	"github.com/mfn/layer3_alm/internal/v2/secure"
)

// reclaim runs at open, once recovery has succeeded and while this process alone holds the
// writer lock. It removes the files this layer itself creates that neither the manifest nor any
// lease names: unpublished checkpoint candidates and their -lock files, segments and pin
// headers created before the manifest or lease that would have named them, and the temporary
// pending-<uuid> files of an interrupted atomic write (also in pins/). An entry of such a name
// that is not a plain file is left as it is (removeOwn). Any other name is kept.
func (j *Journal) reclaim(pins []Lease) error {
	named := namedFiles(j.root, pins)
	names, err := j.dir.Names()
	if err != nil {
		return err
	}
	for _, name := range names {
		if !named[name] && created(name) {
			if err := removeOwn(j.dir, name); err != nil {
				return err
			}
		}
	}
	if err := j.reclaimPending(); err != nil {
		return err
	}
	return j.dir.Sync()
}

func (j *Journal) reclaimPending() error {
	dir, err := j.dir.Child("pins")
	if err != nil {
		return err
	}
	defer dir.Close()
	names, err := dir.Names()
	if err != nil {
		return err
	}
	for _, name := range names {
		if pendingName(name) {
			if err := removeOwn(dir, name); err != nil {
				return err
			}
		}
	}
	return dir.Sync()
}

// removeOwn removes name when it is a plain file, as the store writes its own. Any other entry
// of the name (a symlink, a directory, a hard link, a FIFO, a file of another owner or mode) is
// not the store's to reclaim: it is left exactly as it is, never followed, opened or removed.
func removeOwn(dir *secure.Dir, name string) error {
	plain, err := dir.Plain(name)
	if err != nil || !plain {
		return err
	}
	return dir.Remove(name)
}

// strayTemporary: a temporary name whose entry is not a plain file, which open leaves as it is.
func (j *Journal) strayTemporary(name string) bool {
	plain, err := j.dir.Plain(name)
	return pendingName(name) && err == nil && !plain
}

// namedFiles: every file the manifest or a lease names.
func namedFiles(root Manifest, pins []Lease) map[string]bool {
	named := map[string]bool{}
	for _, m := range append([]Manifest{root}, leaseManifests(pins)...) {
		if m.Body.Snapshot != nil {
			named[m.Body.Snapshot.File.Path] = true
		}
		for _, segment := range m.Body.SealedSegments {
			named[segment.File.Path] = true
		}
		for _, file := range m.Body.RetiredFiles {
			named[file.Path] = true
		}
		named[m.Body.ActivePath] = true
	}
	return named
}

// headerBytes: a journal's magic and store generation (header, frame.go). A first start
// writes nothing after them before its manifest.
const headerBytes = 24

// unwritten: a file only a first start writes, holding nothing written after it. A journal
// longer than its header holds events, which a store admits only once it has a manifest: such
// a store lost its manifest and is not restarted as empty.
func (j *Journal) unwritten(name string) bool {
	if name == "journal.v2" {
		_, err := j.dir.Read(name, headerBytes)
		return err == nil
	}
	return name == "writer.lock" || name == "intent.v2" || pendingName(name)
}

func leaseManifests(pins []Lease) []Manifest {
	result := make([]Manifest, 0, len(pins))
	for _, pin := range pins {
		result = append(result, pin.Manifest)
	}
	return result
}

// created: a name only this layer gives its own files.
func created(name string) bool {
	return canonicalName(name) || pendingName(name) || canonicalName(strings.TrimSuffix(name, "-lock")) && strings.HasSuffix(name, ".mdb-lock")
}

func pendingName(name string) bool {
	_, err := contracts.NormalizeUUID(strings.TrimPrefix(name, "pending-"), false)
	return strings.HasPrefix(name, "pending-") && err == nil
}

// restartFirstStart resumes a first start killed between the intent marker and the first
// manifest: nothing was ever acknowledged, so the store opens empty. Only the files the first
// start writes may be present, holding no more than it wrote (a temporary name that is not a
// plain file is left as it is); anything else still refuses and is left as it is.
func (j *Journal) restartFirstStart() error {
	names, err := j.dir.Names()
	if err != nil {
		return err
	}
	for _, name := range names {
		if !j.unwritten(name) {
			return fault.Unsupported
		}
	}
	for _, name := range names {
		if name != "writer.lock" {
			if err := removeOwn(j.dir, name); err != nil {
				return err
			}
		}
	}
	if err := j.dir.Sync(); err != nil {
		return err
	}
	return j.initialize()
}
