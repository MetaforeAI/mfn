package owner

import (
	"crypto/sha256"
	"fmt"
	"os"
	"path/filepath"
	"testing"

	"github.com/google/uuid"
	"github.com/mfn/layer3_alm/internal/v2/graph"
	"github.com/mfn/layer3_alm/internal/v2/storage"
	"golang.org/x/sys/unix"
)

// ownForm is one of the store's own reclaimable name forms: a prefix, a UUID, a suffix.
type ownForm struct{ prefix, suffix string }

func (f ownForm) name(id string) string { return f.prefix + id + f.suffix }

var ownForms = []ownForm{{"pending-", ""}, {"wal-", ".v2"}, {"pin-wal-", ".v2"}, {"checkpoint-", ".mdb"},
	{"checkpoint-", ".mdb-lock"}, {"pins/pending-", ""}}

// strayKinds are entries that are not a plain file the store wrote: a symlink, a directory, a
// second link to a file, a FIFO, and a regular file others may read.
var strayKinds = []string{"symlink", "directory", "hardlink", "fifo", "shared file"}

// plantStray makes path an entry of kind: a symlink to the manifest, a directory holding a
// file, a second link to a file outside the store, a FIFO, or a file of mode 0644.
func plantStray(t *testing.T, dir, path, kind string) {
	t.Helper()
	var err error
	switch kind {
	case "symlink":
		err = os.Symlink(filepath.Join(dir, "manifest.v2.json"), path)
	case "directory":
		if err = os.Mkdir(path, 0700); err == nil {
			err = os.WriteFile(filepath.Join(path, "inside"), []byte("kept"), 0600)
		}
	case "hardlink":
		other := filepath.Join(t.TempDir(), "other")
		if err = os.WriteFile(other, []byte("x"), 0600); err == nil {
			err = os.Link(other, path)
		}
	case "fifo":
		err = unix.Mkfifo(path, 0600)
	case "shared file":
		if err = os.WriteFile(path, []byte("x"), 0600); err == nil {
			err = os.Chmod(path, 0644)
		}
	}
	if err != nil {
		t.Fatal(err)
	}
}

// entryState describes an entry without following or opening it for writing: its type, mode,
// inode, link count and size, a symlink's target and a directory's names.
func entryState(t *testing.T, path string) string {
	t.Helper()
	var info unix.Stat_t
	if err := unix.Lstat(path, &info); err != nil {
		return "absent: " + err.Error()
	}
	state := fmt.Sprintf("mode %o inode %d links %d size %d", info.Mode, info.Ino, info.Nlink, info.Size)
	if target, err := os.Readlink(path); err == nil {
		state += " -> " + target
	}
	if info.Mode&unix.S_IFMT != unix.S_IFDIR {
		return state
	}
	entries, err := os.ReadDir(path)
	if err != nil {
		t.Fatal(err)
	}
	for _, entry := range entries {
		state += " " + entry.Name()
	}
	return state
}

// regularDigests is every regular file of dir and of its pins/ with its SHA-256.
func regularDigests(t *testing.T, dir string) map[string][32]byte {
	t.Helper()
	result := map[string][32]byte{}
	for _, folder := range []string{"", "pins"} {
		entries, err := os.ReadDir(filepath.Join(dir, folder))
		if err != nil {
			t.Fatal(err)
		}
		for _, entry := range entries {
			if !entry.Type().IsRegular() {
				continue
			}
			body, err := os.ReadFile(filepath.Join(dir, folder, entry.Name()))
			if err != nil {
				t.Fatal(err)
			}
			result[filepath.Join(folder, entry.Name())] = sha256.Sum256(body)
		}
	}
	return result
}

// unchangedExcept fails when a regular file of before, other than skip, is gone or changed.
func unchangedExcept(t *testing.T, dir string, before map[string][32]byte, skip string) {
	t.Helper()
	after := regularDigests(t, dir)
	for name, sum := range before {
		if got, ok := after[name]; name != skip && (!ok || got != sum) {
			t.Fatalf("%s was changed or removed", name)
		}
	}
}

// closedStore is a store with a checkpoint, a lease and a journal, closed.
func closedStore(t *testing.T) storage.Config {
	t.Helper()
	config := configuration(t)
	e := engine(t, config)
	largePool(t, e)
	fill(t, e, 0, 3)
	admin(t, e, "admin.snapshot", map[string]any{})
	admin(t, e, "admin.checkpoint.pin", map[string]any{"lease_id": uuid.NewString()})
	fill(t, e, 3, 2)
	if err := e.Close(due()); err != nil {
		t.Fatal(err)
	}
	return config
}

// At open, an entry with one of the store's own reclaimable names that is not a plain file the
// store wrote is left exactly as it is and the open goes on; a plain unnamed file of the same
// form beside it is still reclaimed, and every other file is kept byte for byte (second
// independent QA, N2: a symlink, a directory, a hard link or a FIFO refused the open).
func TestAnOwnNamedEntryThatIsNotAPlainFileIsLeftAndTheOpenGoesOn(t *testing.T) {
	for _, form := range ownForms {
		for _, kind := range strayKinds {
			t.Run(kind+" "+form.name("UUID"), func(t *testing.T) { strayIsLeftAtOpen(t, form, kind) })
		}
	}
}

func strayIsLeftAtOpen(t *testing.T, form ownForm, kind string) {
	config := closedStore(t)
	stray := filepath.Join(config.Directory, form.name(uuid.NewString()))
	plantStray(t, config.Directory, stray, kind)
	orphan := form.name(uuid.NewString())
	if err := os.WriteFile(filepath.Join(config.Directory, orphan), []byte("x"), 0600); err != nil {
		t.Fatal(err)
	}
	state, before := entryState(t, stray), regularDigests(t, config.Directory)
	reopened, err := assemble(config, graph.CanonicalBytes, graph.DefaultConfig())
	if err != nil {
		t.Fatalf("the open refused: %v", err)
	}
	close(reopened.done)
	cleanup(t, reopened)
	if now := entryState(t, stray); now != state {
		t.Fatalf("the %s was changed: %s, was %s", kind, now, state)
	}
	if _, err := os.Lstat(filepath.Join(config.Directory, orphan)); err == nil {
		t.Fatal("a plain unnamed file of the same form was not reclaimed")
	}
	unchangedExcept(t, config.Directory, before, orphan)
}

// A first start killed before its manifest still opens as an empty store when a temporary
// name in its directory is an entry that is not a plain file; that entry is left as it is.
func TestAKilledFirstStartBesideAStrayTemporaryEntryOpensEmpty(t *testing.T) {
	for _, kind := range strayKinds {
		t.Run(kind, func(t *testing.T) {
			config := configuration(t)
			if err := os.Mkdir(config.Directory, 0700); err != nil {
				t.Fatal(err)
			}
			if err := os.WriteFile(filepath.Join(config.Directory, "intent.v2"), []byte("MFN-CI2\n"), 0600); err != nil {
				t.Fatal(err)
			}
			stray := filepath.Join(config.Directory, "pending-"+uuid.NewString())
			plantStray(t, config.Directory, stray, kind)
			state := entryState(t, stray)
			e, err := assemble(config, graph.CanonicalBytes, graph.DefaultConfig())
			if err != nil {
				t.Fatalf("the first start refused: %v", err)
			}
			close(e.done)
			cleanup(t, e)
			create(t, e)
			if now := entryState(t, stray); now != state {
				t.Fatalf("the %s was changed: %s, was %s", kind, now, state)
			}
		})
	}
}
