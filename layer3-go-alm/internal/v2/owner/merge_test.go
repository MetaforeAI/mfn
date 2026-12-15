package owner

import (
	"encoding/json"
	"os"
	"reflect"
	"strconv"
	"testing"
	"time"

	"github.com/mfn/layer3_alm/internal/v2/contracts"
	"github.com/mfn/layer3_alm/internal/v2/protocol"
	"github.com/mfn/layer3_alm/internal/v2/storage"
)

// sampled are ids the full experiences write: first, last and middle memories of experiences.
var sampled = []string{"1001", "1002", "1043", "1000", "1004", "1041", "1100"}

// largePool creates pool "a" with room for every node a test writes.
func largePool(t *testing.T, e *Engine) {
	t.Helper()
	r := request(t, "pool.put", "a", map[string]any{"capacity": 1 << 20, "vector_space": contracts.VectorSpace{ID: "test", Dimensions: 2, Mode: "caller"}})
	nativeCommit(t, e.Execute(r, due()))
}

// fill observes full experiences first..first+count: 26 new rows each (4 nodes, 22 links).
func fill(t *testing.T, e *Engine, first, count int) {
	t.Helper()
	for index := first; index < first+count; index++ {
		observe(t, e, full(index))
	}
}

func committedSequence(t *testing.T, e *Engine) uint64 {
	t.Helper()
	metrics, err := e.journal.Stats(due())
	if err != nil {
		t.Fatal(err)
	}
	return metrics.CommittedSequence
}

// The ceiling: past the pool size whose full copy fits the scheduled deadline, a scheduled
// checkpoint still succeeds, and after it the checkpoint covers every committed event.
func TestScheduledCheckpointKeepsTheJournalCoveredPastTheCopyDeadline(t *testing.T) {
	config := configuration(t)
	e := engine(t, config)
	largePool(t, e)
	fill(t, e, 0, 300)
	if _, err := e.snapshotForTest(due()); err != nil {
		t.Fatal(err)
	}
	copied := e.journal.LastMerge()
	e.policy.deadline = copied.Duration / 4
	for round := 0; round < 3; round++ {
		fill(t, e, 300+5*round, 5)
		if err := e.scheduledSnapshot(); err != nil {
			t.Fatalf("round %d: a scheduled checkpoint of %d rows under a %v deadline failed: %v", round, copied.Writes, e.policy.deadline, err)
		}
		coveredByCheckpoint(t, config.Directory, committedSequence(t, e))
	}
}

// Deleting a node in a checkpoint visits the node's own links, not every link of its pool:
// the rows read stay within a small multiple of the rows written.
func TestACheckpointOfDeletesReadsTheDeletedLinksNotThePool(t *testing.T) {
	config := configuration(t)
	e := engine(t, config)
	largePool(t, e)
	fill(t, e, 0, 300)
	if _, err := e.snapshotForTest(due()); err != nil {
		t.Fatal(err)
	}
	rows := e.journal.LastMerge().Writes
	const deleted = 40
	for index := 0; index < deleted; index++ {
		id := strconv.Itoa(1000 + contracts.MaxArrived*index)
		nativeCommit(t, e.Execute(request(t, "memory.delete", "a", contracts.MemoryRef{MemoryID: id}), due()))
	}
	if _, err := e.snapshotForTest(due()); err != nil {
		t.Fatal(err)
	}
	merge := e.journal.LastMerge()
	if bound := 6*rows + 200*deleted; merge.Reads > bound {
		t.Fatalf("a checkpoint of %d deletes over %d rows read %d rows (bound %d)", deleted, rows, merge.Reads, bound)
	}
}

// A merge rewrites the pool, so the scheduler waits until the journal is at least half the
// checkpoint, and then until it reaches the floor or the interval has passed; 64 sealed
// segments make it due at once, whatever the bytes.
func TestAMergeIsDueOnlyOnceTheJournalIsHalfTheCheckpoint(t *testing.T) {
	p := defaultPolicy()
	const mib = 1024 * 1024
	for _, c := range []struct {
		durable storage.Durable
		since   time.Duration
		due     bool
	}{
		{storage.Durable{JournalBytes: 1024 * mib, Events: 0}, time.Hour, false},
		{storage.Durable{JournalBytes: 24, CheckpointBytes: 0, Events: 1}, 4 * time.Minute, false},
		{storage.Durable{JournalBytes: 24, CheckpointBytes: 0, Events: 1}, 5 * time.Minute, true},
		{storage.Durable{JournalBytes: 100 * mib, CheckpointBytes: 300 * mib, Events: 9}, time.Hour, false},
		{storage.Durable{JournalBytes: 150 * mib, CheckpointBytes: 300 * mib, Events: 9}, time.Hour, true},
		{storage.Durable{JournalBytes: 150 * mib, CheckpointBytes: 300 * mib, Events: 9}, time.Second, false},
		{storage.Durable{JournalBytes: 256 * mib, CheckpointBytes: 400 * mib, Events: 9}, 0, true},
		{storage.Durable{JournalBytes: 256 * mib, CheckpointBytes: 600 * mib, Events: 9}, time.Hour, false},
		{storage.Durable{JournalBytes: mib, CheckpointBytes: 600 * mib, Events: 9, Segments: 63}, time.Hour, false},
		{storage.Durable{JournalBytes: mib, CheckpointBytes: 600 * mib, Events: 9, Segments: 64}, 0, true},
	} {
		if p.due(c.durable, c.since) != c.due {
			t.Fatalf("%+v after %v: due must be %v", c.durable, c.since, c.due)
		}
	}
}

func manifestOf(t *testing.T, directory string) storage.Manifest {
	t.Helper()
	body, err := os.ReadFile(directory + "/manifest.v2.json")
	var value storage.Manifest
	if err != nil || json.Unmarshal(body, &value) != nil || value.Body.Snapshot == nil {
		t.Fatalf("manifest: %v %s", err, body)
	}
	return value
}

func admin(t *testing.T, e *Engine, operation string, payload any) protocol.Response {
	t.Helper()
	response := e.Execute(request(t, operation, "", payload), due())
	if response.Status != "ok" {
		t.Fatalf("%s: %+v", operation, response)
	}
	return response
}

// With a checkpoint published, admin.snapshot seals the journal and copies no row; a pin then
// holds the checkpoint and the sealed segments, and a copy of them restores the same mapping.
func TestAdminSnapshotSealsOnceACheckpointExistsAndAPinStillRestores(t *testing.T) {
	config := configuration(t)
	e := engine(t, config)
	largePool(t, e)
	fill(t, e, 0, 20)
	admin(t, e, "admin.snapshot", map[string]any{})
	first := manifestOf(t, config.Directory)
	merged := e.journal.LastMerge()
	fill(t, e, 20, 5)
	admin(t, e, "admin.snapshot", map[string]any{})
	sealed := manifestOf(t, config.Directory)
	if *sealed.Body.Snapshot != *first.Body.Snapshot || len(sealed.Body.SealedSegments) != 1 || e.journal.LastMerge() != merged {
		t.Fatalf("admin.snapshot rebuilt the checkpoint or did not seal: %+v", sealed.Body)
	}
	if sealed.Body.SealedSegments[0].EndingSequence != committedSequence(t, e) {
		t.Fatal("the sealed journal does not end at the committed boundary")
	}
	now := uint64(time.Now().UnixMicro()) + 1_000_000
	expected := mapping(t, e, now, sampled)
	lease, err := e.journal.Pin("10000000-abcd-4000-8000-000000000001", due())
	if err != nil {
		t.Fatal(err)
	}
	restored := restoreLease(t, config, lease)
	if actual := mapping(t, engine(t, restored), now, sampled); !reflect.DeepEqual(actual, expected) {
		t.Fatal("a pinned checkpoint plus its sealed segments restored a different mapping")
	}
}
