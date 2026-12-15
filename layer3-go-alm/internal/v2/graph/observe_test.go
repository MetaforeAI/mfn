package graph

import (
	"encoding/json"
	"errors"
	"reflect"
	"sort"
	"strings"
	"testing"

	"github.com/mfn/layer3_alm/internal/v2/contracts"
	"github.com/mfn/layer3_alm/internal/v2/fault"
	"github.com/mfn/layer3_alm/internal/v2/storage"
)

const halfLifeUS = 2592000 * 1_000_000

func TestObserveKeepsANodePerArrivedIdAndLinksEveryTwoArrived(t *testing.T) {
	s := fixture(t, 20)
	result, _ := observeAt(t, s, 1, 1000, experience(1000, []string{"1", "2", "3"}))
	expectedPairs := []observePair{{"1", "2"}, {"1", "3"}, {"2", "3"}}
	if result.Applied != 3 || len(result.Skipped) != 0 || result.Skipped == nil || result.Sequence != 1 || !reflect.DeepEqual(result.Together, expectedPairs) {
		t.Fatalf("result: %+v", result)
	}
	for _, pair := range [][2]string{{"1", "2"}, {"1", "3"}, {"2", "3"}} {
		if l, ok := linkOf(t, s, pair[0], pair[1]); !ok || !near(l.Weight, .28) || l.Potentiations != 1 || l.LastPotentiatedAtUS != 1000 || l.Sequence != 1 {
			t.Fatalf("arrived pair %v: %+v %v", pair, l, ok)
		}
	}
	for _, id := range []string{"1", "2", "3"} {
		if trace, ok := linkOf(t, s, id, id); !ok || trace.Weight != 1 || trace.kind() != traceKind {
			t.Fatalf("trace %s: %+v %v", id, trace, ok)
		}
	}
	stats, err := s.Stats(due())
	if err != nil || stats["nodes"] != 3 || stats["associations"] != 3+3 || stats["pools"] != 1 {
		t.Fatalf("stats: %v %v", stats, err)
	}
	if _, has := stats["memories"]; has {
		t.Fatal("stats count memories")
	}
	validState(t, s)
}

func TestObservePotentiatesWithDecayAndKeepsNoOrder(t *testing.T) {
	s := fixture(t, 20)
	observeAt(t, s, 1, 1000, experience(1000, []string{"10", "9"}))
	observeAt(t, s, 2, 1000, experience(1000, []string{"9", "10"}))
	l, ok := linkOf(t, s, "10", "9")
	if !ok || l.From != "9" || l.To != "10" || !near(l.Weight, .28+.2*(1-.28)) || l.Potentiations != 2 || l.Sequence != 2 {
		t.Fatalf("both orders must reach one undirected link: %+v", l)
	}
	later := uint64(1000 + halfLifeUS)
	observeAt(t, s, 3, later, experience(later, []string{"9", "10"}))
	decayed := (.28 + .2*(1-.28)) / 2
	if l, _ = linkOf(t, s, "9", "10"); !near(l.Weight, decayed+.2*(1-decayed)) || l.LastPotentiatedAtUS != later || l.Potentiations != 3 {
		t.Fatalf("decay then potentiate: %+v", l)
	}
	p, _ := s.pools.Get("a")
	for key, l := range p.links.All() {
		if l.kind() != togetherKind && l.kind() != traceKind || key != l.key() {
			t.Fatalf("link %s has kind %s", key, l.kind())
		}
	}
}

func TestObserveRefusesPastCapacityAndFutureTimesAndAbsentPool(t *testing.T) {
	s := fixture(t, 2)
	tx, _ := s.Begin(due())
	_, err := tx.prepareObserve("a", experience(1000, []string{"1", "2", "3"}), identity(1), 1000)
	if !errors.Is(err, fault.Capacity) {
		t.Fatalf("capacity: %v", err)
	}
	_, err = tx.prepareObserve("a", experience(1000+contracts.MaxObserveLeadUS+1, []string{"1"}), identity(1), 1000)
	if !errors.Is(err, contracts.ErrRecord) {
		t.Fatalf("future: %v", err)
	}
	_, err = tx.prepareObserve("b", experience(1000, []string{"1"}), identity(1), 1000)
	if !errors.Is(err, fault.NotFound) {
		t.Fatalf("absent pool: %v", err)
	}
	tx.Close()
	if stats, _ := s.Stats(due()); stats["nodes"] != 0 || stats["associations"] != 0 {
		t.Fatalf("a refused observe changed state: %v", stats)
	}
}

// The journalled effect names ids and links only: no field could hold a memory.
func TestObserveEffectHoldsIdsAndLinksOnlyAndReplaysToTheSameState(t *testing.T) {
	s := fixture(t, 20)
	_, first := observeAt(t, s, 6, 1000, told(1000, []string{"3"}))
	_, prepared := observeAt(t, s, 7, 1000, told(1000, []string{"1", "2"}, "3"))
	var effect map[string]json.RawMessage
	if err := json.Unmarshal(prepared.Payload, &effect); err != nil {
		t.Fatal(err)
	}
	if keys := sortedKeys(effect); !reflect.DeepEqual(keys, []string{"format_version", "kind", "links", "nodes", "pool_id"}) {
		t.Fatalf("effect fields: %v", keys)
	}
	var links []map[string]json.RawMessage
	if err := json.Unmarshal(effect["links"], &links); err != nil || len(links) != 2+3 {
		t.Fatalf("links: %s %v", effect["links"], err)
	}
	for _, l := range links {
		if keys := sortedKeys(l); !reflect.DeepEqual(keys, []string{"from", "last_potentiated_at_us", "potentiations", "sequence", "to", "weight"}) {
			t.Fatalf("link fields: %v", keys)
		}
	}
	replayed := fixture(t, 20)
	for index, payload := range [][]byte{first.Payload, prepared.Payload} {
		sequence := uint64(6 + index)
		event := storage.Event{Receipt: storage.Receipt{StoreGeneration: identity(sequence).StoreGeneration, WriterEpoch: identity(sequence).WriterEpoch, Sequence: sequence, OperationID: identity(sequence).OperationID}, Payload: payload}
		if err := replayed.Replay(event); err != nil {
			t.Fatal(err)
		}
	}
	original, _ := s.pools.Get("a")
	copied, _ := replayed.pools.Get("a")
	if !reflect.DeepEqual(collect(original), collect(copied)) || replayed.used != s.used {
		t.Fatal("replay of the absolute effect differs")
	}
	validState(t, replayed)
}

func sortedKeys[V any](value map[string]V) []string {
	keys := make([]string, 0, len(value))
	for key := range value {
		keys = append(keys, key)
	}
	sort.Strings(keys)
	return keys
}

func collect(p *pool) map[string]Link {
	result := map[string]Link{}
	for key, l := range p.links.All() {
		result[key] = l
	}
	for id := range p.nodes.All() {
		result["node "+id] = Link{}
	}
	return result
}

func TestRetriedObserveAnswersFromCurrentState(t *testing.T) {
	s := fixture(t, 20)
	value := experience(1000, []string{"1", "2", "3"})
	observeAt(t, s, 1, 1000, value)
	apply(t, s, nodeDelete("a", "2"))
	body, err := s.ObserveResult("a", value, due())
	if err != nil {
		t.Fatal(err)
	}
	var result observeResult
	if err := json.Unmarshal(body, &result); err != nil {
		t.Fatal(err)
	}
	expected := observeResult{Applied: 1, Skipped: []observeSkip{{"1", "2", "missing_endpoint"}, {"2", "3", "missing_endpoint"}}, Together: []observePair{{"1", "3"}}}
	if !reflect.DeepEqual(result, expected) {
		t.Fatalf("retry result: %+v", result)
	}
	seqBody, err := s.ObserveResultAt("a", value, 1, due())
	if err != nil {
		t.Fatal(err)
	}
	var seqResult observeResult
	if err := json.Unmarshal(seqBody, &seqResult); err != nil || seqResult.Sequence != 1 || !reflect.DeepEqual(seqResult.Together, expected.Together) {
		t.Fatalf("retry with sequence: %+v %v", seqResult, err)
	}
	if l, _ := linkOf(t, s, "1", "3"); l.Potentiations != 1 {
		t.Fatal("answering a retry potentiated")
	}
}

func TestDeleteRemovesTheNodeAndEveryLinkThatTouchesIt(t *testing.T) {
	s := fixture(t, 20)
	observeAt(t, s, 1, 1000, told(1000, []string{"4"}))
	observeAt(t, s, 2, 1000, told(1000, []string{"1", "2", "3"}, "4"))
	before := s.used
	apply(t, s, nodeDelete("a", "2"))
	for _, pair := range [][2]string{{"1", "2"}, {"2", "3"}, {"2", "4"}, {"2", "2"}} {
		if _, ok := linkOf(t, s, pair[0], pair[1]); ok {
			t.Fatalf("link %v survived its node", pair)
		}
	}
	for _, pair := range [][2]string{{"1", "3"}, {"1", "4"}, {"3", "4"}, {"1", "1"}} {
		if _, ok := linkOf(t, s, pair[0], pair[1]); !ok {
			t.Fatalf("link %v lost", pair)
		}
	}
	p, _ := s.pools.Get("a")
	if p.has("2") || p.nodes.Len() != 3 || s.used >= before {
		t.Fatal("node kept or charge not released")
	}
	validState(t, s)
	apply(t, s, nodeDelete("a", "2"))
	apply(t, s, nodeDelete("b", "1"))
	apply(t, s, poolDelete("a"))
	if stats, _ := s.Stats(due()); stats["pools"] != 0 || stats["nodes"] != 0 || stats["associations"] != 0 || stats["canonical_bytes"] != stateBytes {
		t.Fatalf("pool delete: %v", stats)
	}
}

// A pool deleted again, or one this layer never held, is a committed no-op as in the other
// layers: a delete sent twice must not fail here and hold the pool's name.
func TestADeleteOfAPoolNotHeldChangesNothing(t *testing.T) {
	s := fixture(t, 1<<20)
	apply(t, s, poolDelete("a"))
	before, _ := s.Stats(due())
	apply(t, s, poolDelete("a"))
	apply(t, s, poolDelete("never-put"))
	after, _ := s.Stats(due())
	if before["pools"] != after["pools"] || before["canonical_bytes"] != after["canonical_bytes"] {
		t.Fatalf("a delete of a pool not held changed the state: %v then %v", before, after)
	}
	validState(t, s)
}

func TestStoredFormatsOneAndTwoRefuseWithAClearMessage(t *testing.T) {
	for _, body := range []string{`{"format_version":1,"kind":"graph_memory_put","pool_id":"a"}`, `{"format_version":1,"kind":"pool_put","pool_id":"a"}`} {
		_, err := decode([]byte(body))
		if !errors.Is(err, ErrFormat) {
			t.Fatalf("format 1: %v", err)
		}
	}
	for _, body := range []string{`{"format_version":2,"kind":"experience_observe","pool_id":"a"}`, `{"format_version":2,"kind":"pool_put","pool_id":"a"}`} {
		if _, err := decode([]byte(body)); !errors.Is(err, ErrFiredFormat) {
			t.Fatalf("format 2: %v", err)
		}
	}
	if !strings.Contains(ErrFiredFormat.Error(), "format 2") || !strings.Contains(ErrFiredFormat.Error(), "empty store") {
		t.Fatalf("format 2 message: %v", ErrFiredFormat)
	}
	if _, err := decode([]byte(`{"format_version":4,"kind":"pool_put"}`)); !errors.Is(err, fault.Unsupported) {
		t.Fatalf("format 4: %v", err)
	}
	if _, err := decode([]byte(`{"kind":"pool_put"}`)); !errors.Is(err, fault.Corrupt) {
		t.Fatalf("no format: %v", err)
	}
}
