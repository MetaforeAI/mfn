package owner

import (
	"bytes"
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"sync/atomic"
	"testing"

	"github.com/mfn/layer3_alm/internal/v2/graph"
	"github.com/mfn/layer3_alm/internal/v2/storage"
)

// orphans lists checkpoint and temporary files in dir that the manifest neither publishes nor
// retires.
func orphans(t *testing.T, dir string) []string {
	t.Helper()
	body, err := os.ReadFile(dir + "/manifest.v2.json")
	if err != nil {
		t.Fatal(err)
	}
	var m storage.Manifest
	if err := json.Unmarshal(body, &m); err != nil {
		t.Fatal(err)
	}
	known := map[string]bool{}
	if m.Body.Snapshot != nil {
		known[m.Body.Snapshot.File.Path] = true
	}
	for _, f := range m.Body.RetiredFiles {
		known[f.Path] = true
	}
	entries, _ := os.ReadDir(dir)
	var result []string
	for _, e := range entries {
		n := e.Name()
		if (strings.HasPrefix(n, "checkpoint-") || strings.HasPrefix(n, "pending-")) && !known[n] {
			result = append(result, n)
		}
	}
	return result
}

// A kill during a merge leaves an unpublished candidate; the next open reclaims it (independent
// QA, F6: it survived reopen, three later merges and a clean close).
func TestAKilledMergesCandidateIsReclaimedAtOpen(t *testing.T) {
	config := configuration(t)
	var killed storage.Config
	var armed atomic.Bool
	var once sync.Once
	config.Phase = func(name string) {
		if name == "candidate" && armed.Load() {
			once.Do(func() { killed = copyStore(t, config, everything) })
		}
	}
	e := engine(t, config)
	largePool(t, e)
	fill(t, e, 0, 200)
	if _, err := e.snapshotForTest(due()); err != nil {
		t.Fatal(err)
	}
	fill(t, e, 200, 100)
	armed.Store(true)
	if _, err := e.snapshotForTest(due()); err != nil {
		t.Fatal(err)
	}
	if got := orphans(t, killed.Directory); len(got) != 1 {
		t.Fatalf("the copy taken at the candidate step should hold exactly one orphan, has %v", got)
	}
	candidate := orphans(t, killed.Directory)[0]
	engine(t, killed)
	if got := orphans(t, killed.Directory); len(got) != 0 {
		t.Fatalf("orphan candidate %s survives reopen: %v", candidate, got)
	}
}

// A kill between the intent marker and the first manifest (the first start of a store, nothing
// acknowledged) opens as an empty store (independent QA, F9: it never opened again).
func TestAKillDuringTheFirstStartOpensAsAnEmptyStore(t *testing.T) {
	for _, state := range []string{"intent only", "intent and journal header", "part of the intent marker"} {
		t.Run(state, func(t *testing.T) {
			config := configuration(t)
			if err := os.Mkdir(config.Directory, 0700); err != nil {
				t.Fatal(err)
			}
			marker := "MFN-CI2\n"
			if state == "part of the intent marker" {
				marker = marker[:4]
			}
			if err := os.WriteFile(config.Directory+"/intent.v2", []byte(marker), 0600); err != nil {
				t.Fatal(err)
			}
			if state == "intent and journal header" {
				header := append([]byte("MFNWAL2\n"), make([]byte, 16)...)
				header[8] = 1
				if err := os.WriteFile(config.Directory+"/journal.v2", header, 0600); err != nil {
					t.Fatal(err)
				}
			}
			e, err := assemble(config, graph.CanonicalBytes, graph.DefaultConfig())
			if err != nil {
				t.Fatalf("a store holding no acknowledged write does not open after a kill in its first start: %v", err)
			}
			close(e.done)
			cleanup(t, e)
			create(t, e)
		})
	}
}

// A store whose manifest is gone while its journal holds events is not a killed first start
// (events are admitted only after the first manifest): it refuses to open and its journal is
// left byte for byte.
func TestAStoreWithoutAManifestWhoseJournalHoldsEventsIsRefusedAndUntouched(t *testing.T) {
	config := configuration(t)
	e := engine(t, config)
	largePool(t, e)
	fill(t, e, 0, 5)
	if err := e.Close(due()); err != nil {
		t.Fatal(err)
	}
	journal := filepath.Join(config.Directory, "journal.v2")
	before, err := os.ReadFile(journal)
	if err != nil || len(before) <= 24 {
		t.Fatalf("the journal holds no event: %d bytes, %v", len(before), err)
	}
	onlyFirstStartFiles(t, config.Directory)
	if e, err := assemble(config, graph.CanonicalBytes, graph.DefaultConfig()); err == nil {
		close(e.done)
		cleanup(t, e)
		t.Fatal("a store that lost its manifest opened as an empty store")
	}
	if after, err := os.ReadFile(journal); err != nil || !bytes.Equal(before, after) {
		t.Fatalf("the journal was touched: %v", err)
	}
}

// onlyFirstStartFiles leaves in dir the names a first start writes, and no manifest.
func onlyFirstStartFiles(t *testing.T, dir string) {
	t.Helper()
	entries, err := os.ReadDir(dir)
	if err != nil {
		t.Fatal(err)
	}
	for _, entry := range entries {
		switch entry.Name() {
		case "writer.lock", "intent.v2", "journal.v2":
		default:
			if err := os.RemoveAll(filepath.Join(dir, entry.Name())); err != nil {
				t.Fatal(err)
			}
		}
	}
}

// At open the store reclaims only names it creates that no manifest or lease names; every other
// name, and every named file, is kept.
func TestReclaimAtOpenRemovesOnlyItsOwnUnnamedFiles(t *testing.T) {
	config := configuration(t)
	e := engine(t, config)
	largePool(t, e)
	fill(t, e, 0, 5)
	admin(t, e, "admin.snapshot", map[string]any{})
	admin(t, e, "admin.checkpoint.pin", map[string]any{"lease_id": "10000000-abcd-4000-8000-000000000001"})
	if err := e.Close(due()); err != nil {
		t.Fatal(err)
	}
	id := "10000000-abcd-4000-8000-0000000000aa"
	ours := []string{"checkpoint-" + id + ".mdb", "checkpoint-" + id + ".mdb-lock", "pending-" + id, "wal-" + id + ".v2", "pin-wal-" + id + ".v2", "pins/pending-" + id}
	foreign := []string{"notes.txt", "checkpoint-copy.mdb", "wal-" + id + ".v2.bak", "pending-x"}
	for _, name := range append(append([]string{}, ours...), foreign...) {
		if err := os.WriteFile(filepath.Join(config.Directory, name), []byte("x"), 0600); err != nil {
			t.Fatal(err)
		}
	}
	engine(t, config)
	for _, name := range ours {
		if _, err := os.Stat(filepath.Join(config.Directory, name)); err == nil {
			t.Fatalf("%s, an unnamed file of the store's own kind, was not reclaimed", name)
		}
	}
	for _, name := range foreign {
		if _, err := os.Stat(filepath.Join(config.Directory, name)); err != nil {
			t.Fatalf("%s, a name the store never creates, was removed: %v", name, err)
		}
	}
}

// storeDamages are the ways a store can lose or damage its manifest or intent marker.
var storeDamages = []struct {
	name string
	harm func(dir string) error
}{
	{"manifest removed", func(dir string) error { return os.Remove(filepath.Join(dir, "manifest.v2.json")) }},
	{"manifest emptied", func(dir string) error { return os.Truncate(filepath.Join(dir, "manifest.v2.json"), 0) }},
	{"manifest an empty object", func(dir string) error {
		return os.WriteFile(filepath.Join(dir, "manifest.v2.json"), []byte("{}"), 0600)
	}},
	{"intent cut to four bytes", func(dir string) error { return os.Truncate(filepath.Join(dir, "intent.v2"), 4) }},
	{"intent emptied", func(dir string) error { return os.Truncate(filepath.Join(dir, "intent.v2"), 0) }},
	{"intent and manifest removed", func(dir string) error {
		if err := os.Remove(filepath.Join(dir, "intent.v2")); err != nil {
			return err
		}
		return os.Remove(filepath.Join(dir, "manifest.v2.json"))
	}},
}

// damageableStore is a closed store holding events: journal only, or also merged, sealed
// again and pinned.
func damageableStore(t *testing.T, merged bool) storage.Config {
	t.Helper()
	config := configuration(t)
	e := engine(t, config)
	largePool(t, e)
	fill(t, e, 0, 20)
	if merged {
		if _, err := e.snapshotForTest(due()); err != nil {
			t.Fatal(err)
		}
		fill(t, e, 20, 5)
		admin(t, e, "admin.snapshot", map[string]any{})
		admin(t, e, "admin.checkpoint.pin", map[string]any{"lease_id": "10000000-abcd-4000-8000-000000000003"})
	}
	if err := e.Close(due()); err != nil {
		t.Fatal(err)
	}
	return config
}

// A store whose manifest or intent marker is gone or damaged is never opened, as an empty store
// or otherwise, and every regular file in it stays byte for byte as it was.
func TestADamagedStoreIsRefusedAndLeftByteForByte(t *testing.T) {
	for _, merged := range []bool{false, true} {
		for _, damage := range storeDamages {
			t.Run(fmt.Sprintf("%s, merged %v", damage.name, merged), func(t *testing.T) {
				config := damageableStore(t, merged)
				if err := damage.harm(config.Directory); err != nil {
					t.Fatal(err)
				}
				before := regularDigests(t, config.Directory)
				if e, err := assemble(config, graph.CanonicalBytes, graph.DefaultConfig()); err == nil {
					close(e.done)
					cleanup(t, e)
					t.Fatal("a damaged store opened")
				}
				unchangedExcept(t, config.Directory, before, "")
				if after := regularDigests(t, config.Directory); len(after) != len(before) {
					t.Fatalf("the refused open left %d regular files, there were %d", len(after), len(before))
				}
			})
		}
	}
}
