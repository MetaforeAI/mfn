package owner

import (
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"runtime"
	"runtime/pprof"
	"slices"
	"sort"
	"strconv"
	"testing"
	"time"

	"github.com/mfn/layer3_alm/internal/v2/fault"
	"github.com/mfn/layer3_alm/internal/v2/graph"
	"github.com/mfn/layer3_alm/internal/v2/secure"
	"github.com/mfn/layer3_alm/internal/v2/storage"
)

// A due merge that finds snapshot.lock held runs as soon as the lock frees (independent QA,
// F3: it waited 27.7 s, the scheduler's 30 s back-off, while layer 1 retries after 1 s).
func TestADueMergeRunsAsSoonAsTheLockFrees(t *testing.T) {
	config := configuration(t)
	e, err := assemble(config, graph.CanonicalBytes, graph.DefaultConfig())
	if err != nil {
		t.Fatal(err)
	}
	cleanup(t, e)
	e.policy = checkpointPolicy{floor: 0, interval: 0, ratio: 1 << 20, deadline: time.Second, limit: time.Hour}
	largePool(t, e)
	fill(t, e, 0, 20)
	root, err := secure.Open(config.SnapshotRoot)
	if err != nil {
		t.Fatal(err)
	}
	defer root.Close()
	lock, err := root.Lock("snapshot.lock")
	if err != nil {
		t.Fatal(err)
	}
	go e.schedule()
	time.Sleep(2500 * time.Millisecond)
	if e.snapshotSuccesses.Load() != 0 {
		t.Fatal("a merge published while another job held snapshot.lock")
	}
	freed := time.Now()
	lock.Close()
	for e.snapshotSuccesses.Load() == 0 && time.Since(freed) < 60*time.Second {
		time.Sleep(20 * time.Millisecond)
	}
	if waited := time.Since(freed); waited > checkpointBudgetScale*3*time.Second {
		t.Fatalf("a due merge waited %v after snapshot.lock was freed", waited)
	}
}

// Beside a real layer 1 checkpointing on the same engine root (the reviewer's l1_contend.py):
// every due merge publishes, after waiting at most for the job that held the lock when it
// became due, never for every later one. QA_CONTEND_DIR=<engine data dir>, QA_WAIT=<seconds>,
// QA_MAX_WAIT=<seconds> (default 60: one layer 1 checkpoint of a 600 MB store takes 25 to 35 s,
// and no lock protocol can hand the lock over before its holder finishes).
func TestADueMergeIsNotStarvedByAnotherOwnersCheckpoints(t *testing.T) {
	dir := os.Getenv("QA_CONTEND_DIR")
	if dir == "" {
		t.Skip("QA_CONTEND_DIR=<engine data dir shared with a running layer 1>")
	}
	total, _ := strconv.Atoi(os.Getenv("QA_WAIT"))
	if total == 0 {
		total = 400
	}
	e, err := assemble(storage.Defaults(filepath.Join(dir, "layer3"), dir), graph.CanonicalBytes, graph.DefaultConfig())
	if err != nil {
		t.Fatal(err)
	}
	cleanup(t, e)
	e.policy = checkpointPolicy{floor: 0, interval: 0, ratio: 1 << 20, deadline: time.Second, limit: time.Hour}
	largePool(t, e)
	go e.schedule()
	waits := contendedMerges(t, e, time.Duration(total)*time.Second)
	sort.Slice(waits, func(i, j int) bool { return waits[i] < waits[j] })
	t.Logf("%d merges: fastest %v, median %v, slowest %v", len(waits), waits[0], waits[len(waits)/2], waits[len(waits)-1])
	limit, _ := strconv.Atoi(os.Getenv("QA_MAX_WAIT"))
	if limit == 0 {
		limit = 60
	}
	if waits[len(waits)-1] > time.Duration(limit)*time.Second {
		t.Fatalf("a due merge waited %v for snapshot.lock", waits[len(waits)-1])
	}
}

// contendedMerges makes a merge due again and again for total, and times each until it publishes.
func contendedMerges(t *testing.T, e *Engine, total time.Duration) []time.Duration {
	t.Helper()
	began := time.Now()
	var waits []time.Duration
	for round := 0; time.Since(began) < total; round++ {
		before := e.snapshotSuccesses.Load()
		fill(t, e, 10*round, 2)
		due := time.Now()
		for e.snapshotSuccesses.Load() == before && time.Since(due) < 200*time.Second {
			time.Sleep(100 * time.Millisecond)
		}
		waits = append(waits, time.Since(due))
		t.Logf("round %d (t=%.0fs): due -> published after %.1f s", round, time.Since(began).Seconds(), time.Since(due).Seconds())
		time.Sleep(3 * time.Second)
	}
	return waits
}

// healthOf answers whether the owner reports itself ready and the merge overdue.
func healthOf(t *testing.T, e *Engine) (bool, bool) {
	t.Helper()
	response := admin(t, e, "health.get", map[string]any{})
	var health struct {
		Ready    bool     `json:"ready"`
		Blockers []string `json:"readiness_blockers"`
	}
	if json.Unmarshal(response.Result, &health) != nil {
		t.Fatal("health answer")
	}
	return health.Ready, slices.Contains(health.Blockers, "merge_overdue")
}

// A merge that has been due longer than the policy's bound (here, held off by another job's
// snapshot.lock) is reported: health.get is not ready and names merge_overdue, stats.get says so;
// once it publishes, both clear.
func TestAMergeDueTooLongIsReportedInHealthAndStats(t *testing.T) {
	config := configuration(t)
	e, err := assemble(config, graph.CanonicalBytes, graph.DefaultConfig())
	if err != nil {
		t.Fatal(err)
	}
	cleanup(t, e)
	e.policy = checkpointPolicy{floor: 0, interval: 0, ratio: 1 << 20, deadline: time.Second, limit: time.Hour, overdue: 500 * time.Millisecond}
	largePool(t, e)
	fill(t, e, 0, 5)
	root, err := secure.Open(config.SnapshotRoot)
	if err != nil {
		t.Fatal(err)
	}
	defer root.Close()
	lock, err := root.Lock("snapshot.lock")
	if err != nil {
		t.Fatal(err)
	}
	go e.schedule()
	time.Sleep(2 * time.Second)
	ready, overdue := healthOf(t, e)
	var stats struct {
		Snapshots struct {
			Overdue bool    `json:"merge_overdue"`
			Due     float64 `json:"merge_due_seconds"`
		} `json:"snapshots"`
	}
	if json.Unmarshal(admin(t, e, "stats.get", map[string]any{}).Result, &stats) != nil || ready || !overdue || !stats.Snapshots.Overdue || stats.Snapshots.Due < 1 {
		t.Fatalf("an overdue merge is not reported: ready %v, blocker %v, stats %+v", ready, overdue, stats.Snapshots)
	}
	lock.Close()
	for limit := time.Now().Add(checkpointBudgetScale * 5 * time.Second); e.snapshotSuccesses.Load() == 0 && time.Now().Before(limit); {
		time.Sleep(20 * time.Millisecond)
	}
	if ready, overdue := healthOf(t, e); !ready || overdue {
		t.Fatalf("after the merge published: ready %v, overdue %v", ready, overdue)
	}
}

// holdJobLock takes the engine-wide snapshot.lock in a description of its own, as another
// owner's checkpoint would.
func holdJobLock(t *testing.T, config storage.Config) *os.File {
	t.Helper()
	root, err := secure.Open(config.SnapshotRoot)
	if err != nil {
		t.Fatal(err)
	}
	defer root.Close()
	lock, err := root.Lock("snapshot.lock")
	if err != nil {
		t.Fatal(err)
	}
	return lock
}

// jobLockFreesWithin answers whether another description can take snapshot.lock within limit.
func jobLockFreesWithin(t *testing.T, config storage.Config, limit time.Duration) bool {
	t.Helper()
	root, err := secure.Open(config.SnapshotRoot)
	if err != nil {
		t.Fatal(err)
	}
	defer root.Close()
	for until := time.Now().Add(limit); time.Now().Before(until); time.Sleep(10 * time.Millisecond) {
		if lock, err := root.Lock("snapshot.lock"); err == nil {
			lock.Close()
			return true
		}
	}
	return false
}

// waiterFootprint is what this process holds that a blocked lock wait would add to: its
// goroutines, its open descriptors and the threads it has created.
func waiterFootprint(t *testing.T) (goroutines, descriptors, threads int) {
	t.Helper()
	entries, err := os.ReadDir("/proc/self/fd")
	if err != nil {
		t.Fatal(err)
	}
	return runtime.NumGoroutine(), len(entries), pprof.Lookup("threadcreate").Count()
}

// Merges whose deadline passes while another job holds snapshot.lock leave at most one blocked
// waiter for the store behind them, not one per expired wait (second independent QA, N1: 300
// expired waits left 600 goroutines, 300 descriptors and 294 threads until the holder let go).
// When the holder lets go, the lock the waiter obtains for no one is released at once.
func TestExpiredLockWaitsLeaveOneWaiterBehind(t *testing.T) {
	config := configuration(t)
	e := engine(t, config)
	largePool(t, e)
	fill(t, e, 0, 5)
	lock := holdJobLock(t, config)
	goroutines, descriptors, threads := waiterFootprint(t)
	const waits = 200
	for range waits {
		_, err := e.journal.Merge(e.state, storage.Budget{Deadline: time.Now().Add(10 * time.Millisecond)})
		if !errors.Is(err, fault.Locked) {
			t.Fatalf("a merge whose deadline passed while the lock was held answered %v", err)
		}
	}
	heldGoroutines, heldDescriptors, heldThreads := waiterFootprint(t)
	t.Logf("after %d expired waits: goroutines %d -> %d, descriptors %d -> %d, threads created %d -> %d",
		waits, goroutines, heldGoroutines, descriptors, heldDescriptors, threads, heldThreads)
	if heldGoroutines-goroutines > 2 || heldDescriptors-descriptors > 2 || heldThreads-threads > 4 {
		t.Fatal("expired lock waits pile up")
	}
	lock.Close()
	if !jobLockFreesWithin(t, config, time.Second) {
		t.Fatal("the lock the abandoned waiter obtained was not released")
	}
	if after, _, _ := waiterFootprint(t); after > goroutines {
		t.Fatalf("goroutines after the release: %d, before the waits: %d", after, goroutines)
	}
}

// After expired waits, merges still waiting all get the lock in turn, the first as soon as the
// holder releases it.
func TestWaitingMergesTakeTheLockInTurnAfterExpiredWaits(t *testing.T) {
	config := configuration(t)
	e := engine(t, config)
	largePool(t, e)
	fill(t, e, 0, 5)
	lock := holdJobLock(t, config)
	for range 20 {
		e.journal.Merge(e.state, storage.Budget{Deadline: time.Now().Add(10 * time.Millisecond)})
	}
	const waiting = 4
	finished := make(chan error, waiting)
	for range waiting {
		go func() {
			_, err := e.journal.Merge(e.state, storage.Budget{Deadline: due()})
			finished <- err
		}()
	}
	time.Sleep(300 * time.Millisecond)
	freed := time.Now()
	lock.Close()
	for index := range waiting {
		if err := <-finished; err != nil {
			t.Fatalf("a waiting merge failed: %v", err)
		}
		if index == 0 && time.Since(freed) > checkpointBudgetScale*time.Second {
			t.Fatalf("the first waiting merge finished %v after the release", time.Since(freed))
		}
	}
}

// A merge waiting for the lock stops waiting when the owner closes, and the lock its waiter
// obtains later is released at once.
func TestAMergeWaitingForTheLockStopsWhenTheOwnerCloses(t *testing.T) {
	config := configuration(t)
	e := engine(t, config)
	largePool(t, e)
	fill(t, e, 0, 5)
	lock := holdJobLock(t, config)
	closing := make(chan struct{})
	finished := make(chan error, 1)
	go func() {
		_, err := e.journal.Merge(e.state, storage.Budget{Deadline: due(), Cancel: closing})
		finished <- err
	}()
	time.Sleep(200 * time.Millisecond)
	close(closing)
	select {
	case err := <-finished:
		if !errors.Is(err, fault.Closed) {
			t.Fatalf("a cancelled wait answered %v", err)
		}
	case <-time.After(time.Second):
		t.Fatal("a merge waiting for the lock did not stop when the owner closed")
	}
	lock.Close()
	if !jobLockFreesWithin(t, config, time.Second) {
		t.Fatal("the lock obtained for a cancelled merge was not released")
	}
}
