package owner

import (
	"encoding/json"
	"os"
	"reflect"
	"strings"
	"testing"
	"time"

	"github.com/mfn/layer3_alm/internal/v2/contracts"
)

var held = []string{"1", "2", "3", "4", "5", "17", "18446744073709551615"}

// experiences writes a small mapping: pairs, links to a previous turn and a repeated pair.
func experiences(t *testing.T, e *Engine) {
	t.Helper()
	observe(t, e, told([]string{"17"}))
	observe(t, e, told([]string{"4"}))
	observe(t, e, told([]string{"1", "2"}))
	observe(t, e, told([]string{"2", "3", "18446744073709551615"}, "17"))
	observe(t, e, told([]string{"1", "2"}, "4"))
	observe(t, e, told([]string{"5"}))
}

func TestLinksAndWeightsAreTheSameAfterReopenFromTheJournal(t *testing.T) {
	config := configuration(t)
	e := engine(t, config)
	create(t, e)
	experiences(t, e)
	now := uint64(time.Now().UnixMicro()) + 1_000_000
	expected, counts := mapping(t, e, now, held), stats(t, e)
	if counts["nodes"] != 7 || counts["associations"] != 7+9 {
		t.Fatalf("counts: %v", counts)
	}
	retry := request(t, "internal.experience.observe", "a", experience([]string{"1", "3"}))
	first := nativeCommit(t, e.Execute(retry, due()))
	expected, counts = mapping(t, e, now, held), stats(t, e)
	for cycle := 0; cycle < 2; cycle++ {
		if err := e.Close(due()); err != nil {
			t.Fatal(err)
		}
		e = engine(t, config)
		if actual := mapping(t, e, now, held); !reflect.DeepEqual(actual, expected) || !reflect.DeepEqual(stats(t, e), counts) {
			t.Fatalf("cycle %d: journal replay changed the mapping", cycle)
		}
		upper := strings.ToUpper(*retry.OperationID)
		retry.OperationID = &upper
		response := e.Execute(retry, due())
		if nativeCommit(t, response) != first || !reflect.DeepEqual(mapping(t, e, now, held), expected) {
			t.Fatal("a retried observe potentiated again or changed its receipt")
		}
		var result map[string]any
		if json.Unmarshal(response.Result, &result) != nil || result["applied"] != float64(1) || len(result["skipped"].([]any)) != 0 || result["sequence"] != float64(first.Sequence) || len(result["together"].([]any)) != 1 {
			t.Fatalf("retry answer: %s", response.Result)
		}
	}
}

type manifestBody struct {
	Body struct {
		Snapshot *struct {
			CoveredSequence uint64 `json:"covered_sequence"`
		} `json:"snapshot"`
		SealedSegments         []any  `json:"sealed_segments"`
		ActiveStartingSequence uint64 `json:"active_starting_sequence"`
	} `json:"body"`
}

// coveredByCheckpoint: every committed event so far is in the checkpoint, none in a journal segment.
func coveredByCheckpoint(t *testing.T, directory string, sequence uint64) {
	t.Helper()
	body, err := os.ReadFile(directory + "/manifest.v2.json")
	var value manifestBody
	if err != nil || json.Unmarshal(body, &value) != nil || value.Body.Snapshot == nil {
		t.Fatalf("manifest: %v", err)
	}
	if value.Body.Snapshot.CoveredSequence != sequence || value.Body.ActiveStartingSequence != sequence+1 || len(value.Body.SealedSegments) != 0 {
		t.Fatalf("checkpoint does not cover the store: %s", body)
	}
}

func TestLinksAndWeightsAreTheSameAfterReopenFromTheCheckpoint(t *testing.T) {
	config := configuration(t)
	e := engine(t, config)
	create(t, e)
	experiences(t, e)
	now := uint64(time.Now().UnixMicro()) + 1_000_000
	expected, counts := mapping(t, e, now, held), stats(t, e)
	snapshot, err := e.snapshotForTest(due())
	if err != nil {
		t.Fatal(err)
	}
	if err := e.Close(due()); err != nil {
		t.Fatal(err)
	}
	coveredByCheckpoint(t, config.Directory, snapshot.CoveredSequence)
	e = engine(t, config)
	if !reflect.DeepEqual(mapping(t, e, now, held), expected) || !reflect.DeepEqual(stats(t, e), counts) {
		t.Fatal("checkpoint restore changed the mapping")
	}
	observe(t, e, told([]string{"3", "5"}, "1"))
	expected, counts = mapping(t, e, now, held), stats(t, e)
	if err := e.Close(due()); err != nil {
		t.Fatal(err)
	}
	e = engine(t, config)
	if !reflect.DeepEqual(mapping(t, e, now, held), expected) || !reflect.DeepEqual(stats(t, e), counts) {
		t.Fatal("checkpoint plus journal changed the mapping")
	}
}

func TestDeleteRemovesTheNodeAndItsLinksAndStaysDeletedAfterReopen(t *testing.T) {
	config := configuration(t)
	e := engine(t, config)
	create(t, e)
	experiences(t, e)
	deletion := request(t, "memory.delete", "a", contracts.MemoryRef{MemoryID: "2"})
	receipt := nativeCommit(t, e.Execute(deletion, due()))
	now := uint64(time.Now().UnixMicro()) + 1_000_000
	expected := mapping(t, e, now, held)
	if !strings.Contains(expected["2"], `"missing_seeds":["2"]`) || strings.Contains(expected["1"], `"memory_id":"2"`) || strings.Contains(expected["3"], `"memory_id":"2"`) {
		t.Fatalf("deleted node still reached: %v", expected)
	}
	if counts := stats(t, e); counts["nodes"] != 6 || counts["associations"] != 16-6 {
		t.Fatalf("delete counts: %v", counts)
	}
	for _, withSnapshot := range []bool{false, true} {
		if withSnapshot {
			if _, err := e.snapshotForTest(due()); err != nil {
				t.Fatal(err)
			}
		}
		if err := e.Close(due()); err != nil {
			t.Fatal(err)
		}
		e = engine(t, config)
		if !reflect.DeepEqual(mapping(t, e, now, held), expected) || nativeCommit(t, e.Execute(deletion, due())) != receipt {
			t.Fatalf("delete lost after reopen (checkpoint %v)", withSnapshot)
		}
	}
	nativeCommit(t, e.Execute(request(t, "pool.delete", "a", map[string]any{}), due()))
	if _, err := e.snapshotForTest(due()); err != nil {
		t.Fatal(err)
	}
	if err := e.Close(due()); err != nil {
		t.Fatal(err)
	}
	e = engine(t, config)
	if counts := stats(t, e); counts["pools"] != 0 || counts["nodes"] != 0 || counts["associations"] != 0 {
		t.Fatalf("empty checkpoint: %v", counts)
	}
}
