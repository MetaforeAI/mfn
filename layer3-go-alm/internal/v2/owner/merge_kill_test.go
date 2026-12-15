package owner

import (
	"encoding/json"
	"os"
	"path/filepath"
	"reflect"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/mfn/layer3_alm/internal/v2/graph"
	"github.com/mfn/layer3_alm/internal/v2/storage"
)

// copyStore copies the store's files as they are on disk now (what a killed process leaves)
// into a new private root.
func copyStore(t *testing.T, config storage.Config, names func(string) bool) storage.Config {
	t.Helper()
	target := configuration(t)
	if err := os.Mkdir(target.Directory, 0700); err != nil {
		t.Fatal(err)
	}
	if err := os.Mkdir(target.Directory+"/pins", 0700); err != nil {
		t.Fatal(err)
	}
	for _, folder := range []string{"", "pins"} {
		entries, err := os.ReadDir(filepath.Join(config.Directory, folder))
		if err != nil {
			t.Fatal(err)
		}
		for _, entry := range entries {
			if entry.IsDir() || !names(entry.Name()) {
				continue
			}
			body, err := os.ReadFile(filepath.Join(config.Directory, folder, entry.Name()))
			if err != nil {
				t.Fatal(err)
			}
			if err := os.WriteFile(filepath.Join(target.Directory, folder, entry.Name()), body, 0600); err != nil {
				t.Fatal(err)
			}
		}
	}
	return target
}

// restoreLease copies exactly the files a pin names, its manifest and the intent marker: the
// layer-only restore a backup performs.
func restoreLease(t *testing.T, config storage.Config, lease storage.Lease) storage.Config {
	t.Helper()
	wanted := map[string]bool{"intent.v2": true, lease.ActiveFile.Path: true, lease.Manifest.Body.Snapshot.File.Path: true}
	for _, segment := range lease.Manifest.Body.SealedSegments {
		wanted[segment.File.Path] = true
	}
	target := copyStore(t, config, func(name string) bool { return wanted[name] })
	body, err := json.Marshal(lease.Manifest)
	if err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(target.Directory+"/manifest.v2.json", body, 0600); err != nil {
		t.Fatal(err)
	}
	return target
}

func everything(string) bool { return true }

// A kill at each step of a merge leaves a store that opens with the same mapping: before
// publication the candidate is an unreferenced file; after it, the retired files are either
// still present or already gone while the manifest still lists them.
func TestAKillAtEachMergeStepRecoversTheSameMapping(t *testing.T) {
	config := configuration(t)
	var mu sync.Mutex
	copies := map[string]storage.Config{}
	config.Phase = func(name string) {
		mu.Lock()
		defer mu.Unlock()
		copies[name] = copyStore(t, config, everything)
	}
	e := engine(t, config)
	largePool(t, e)
	fill(t, e, 0, 20)
	if _, err := e.snapshotForTest(due()); err != nil {
		t.Fatal(err)
	}
	fill(t, e, 20, 10)
	deleteMemories(t, e, "1000", "11")
	now := uint64(time.Now().UnixMicro()) + 1_000_000
	expected, counts := mapping(t, e, now, sampled), kept(t, e)
	copies = map[string]storage.Config{}
	if _, err := e.snapshotForTest(due()); err != nil {
		t.Fatal(err)
	}
	for _, phase := range []string{"captured", "candidate", "published", "collected"} {
		restored, ok := copies[phase]
		if !ok {
			t.Fatalf("the merge never reached %s", phase)
		}
		reopened := engine(t, restored)
		if actual := mapping(t, reopened, now, sampled); !reflect.DeepEqual(actual, expected) || !reflect.DeepEqual(kept(t, reopened), counts) {
			t.Fatalf("a kill at %s changed the mapping: %v %v\n%v\n%v", phase, kept(t, reopened), counts, actual, expected)
		}
		if _, err := reopened.snapshotForTest(due()); err != nil {
			t.Fatalf("after a kill at %s the next merge failed: %v", phase, err)
		}
	}
}

// kept is what the pool keeps: pools, nodes and links. The charged canonical bytes are left
// out: table capacities follow their history, and a store restored after deletes from a
// checkpoint holds the same items in tighter tables than one that replayed the deletes.
func kept(t *testing.T, e *Engine) map[string]uint64 {
	t.Helper()
	counts := stats(t, e)
	delete(counts, "canonical_bytes")
	return counts
}

func deleteMemories(t *testing.T, e *Engine, ids ...string) {
	t.Helper()
	for _, id := range ids {
		nativeCommit(t, e.Execute(request(t, "memory.delete", "a", map[string]string{"memory_id": id}), due()))
	}
}

// Closing the owner cancels the scheduler's merge at its next row: Close returns at once, the
// candidate is removed and the published checkpoint is unchanged.
func TestClosingTheOwnerCancelsARunningMerge(t *testing.T) {
	config := configuration(t)
	reached := make(chan struct{})
	var owner *Engine
	var armed atomic.Bool
	config.Phase = func(name string) {
		if name == "captured" && armed.CompareAndSwap(true, false) {
			close(reached)
			<-owner.stop
		}
	}
	owner, err := assemble(config, graph.CanonicalBytes, graph.DefaultConfig())
	if err != nil {
		t.Fatal(err)
	}
	cleanup(t, owner)
	largePool(t, owner)
	fill(t, owner, 0, 10)
	if _, err := owner.snapshotForTest(due()); err != nil {
		t.Fatal(err)
	}
	fill(t, owner, 10, 10)
	published := manifestOf(t, config.Directory).Body.Snapshot
	owner.policy = checkpointPolicy{floor: 0, interval: 0, ratio: 1 << 20, deadline: time.Second, limit: time.Hour}
	armed.Store(true)
	go owner.schedule()
	select {
	case <-reached:
	case <-time.After(10 * time.Second):
		t.Fatal("the scheduler did not start a merge")
	}
	started := time.Now()
	if err := owner.Close(due()); err != nil {
		t.Fatal(err)
	}
	if elapsed := time.Since(started); elapsed > checkpointBudgetScale*time.Second {
		t.Fatalf("Close waited %v for a merge", elapsed)
	}
	if *manifestOf(t, config.Directory).Body.Snapshot != *published || owner.snapshotSuccesses.Load() != 0 {
		t.Fatal("a cancelled merge published")
	}
	entries, _ := os.ReadDir(config.Directory)
	for _, entry := range entries {
		if strings.HasPrefix(entry.Name(), "checkpoint-") && entry.Name() != published.File.Path {
			t.Fatalf("a cancelled merge left %s", entry.Name())
		}
	}
}

// An observe waits behind a merge for at most the merge's seal or publication (a few
// synchronized metadata writes), never for the copy or the hashing of the checkpoint.
func TestAnObserveWaitsForAMergesSealNotItsCopy(t *testing.T) {
	e := engine(t, configuration(t))
	largePool(t, e)
	fill(t, e, 0, 600)
	if _, err := e.snapshotForTest(due()); err != nil {
		t.Fatal(err)
	}
	done := make(chan error, 1)
	go func() { _, err := e.snapshotForTest(due()); done <- err }()
	worst, count := time.Duration(0), 0
	for running := true; running; count++ {
		select {
		case err := <-done:
			if err != nil {
				t.Fatal(err)
			}
			running = false
		default:
		}
		started := time.Now()
		observe(t, e, full(600+count))
		worst = max(worst, time.Since(started))
	}
	if limit := checkpointBudgetScale * 250 * time.Millisecond; worst > limit {
		t.Fatalf("an observe waited %v behind a merge of %d rows (limit %v)", worst, e.journal.LastMerge().Writes, limit)
	}
	t.Logf("%d observes during a merge of %d rows in %v: the longest took %v", count, e.journal.LastMerge().Writes, e.journal.LastMerge().Duration, worst)
}

// With the scheduler running, the journal never stays above the larger of its floor and half
// the checkpoint: once it is, the next check merges it.
func TestTheSchedulerKeepsTheJournalWithinHalfTheCheckpoint(t *testing.T) {
	config := configuration(t)
	e, err := assemble(config, graph.CanonicalBytes, graph.DefaultConfig())
	if err != nil {
		t.Fatal(err)
	}
	cleanup(t, e)
	e.policy = checkpointPolicy{floor: 256 * 1024, interval: time.Hour, ratio: 2, deadline: time.Second, limit: time.Hour}
	go e.schedule()
	largePool(t, e)
	fill(t, e, 0, 200)
	limit := time.Now().Add(checkpointBudgetScale * 20 * time.Second)
	for {
		durable, err := e.journal.Durable(due())
		if err != nil {
			t.Fatal(err)
		}
		if durable.JournalBytes < e.policy.floor || durable.JournalBytes*2 < durable.CheckpointBytes {
			break
		}
		if time.Now().After(limit) {
			t.Fatalf("the journal stayed at %d bytes beside a %d byte checkpoint", durable.JournalBytes, durable.CheckpointBytes)
		}
		time.Sleep(50 * time.Millisecond)
	}
	if e.snapshotSuccesses.Load() == 0 || e.snapshotFailures.Load() != 0 {
		t.Fatalf("merges: %d, failures: %d", e.snapshotSuccesses.Load(), e.snapshotFailures.Load())
	}
}
