package graph

import (
	"encoding/json"
	"errors"
	"fmt"
	"reflect"
	"testing"

	"github.com/mfn/layer3_alm/internal/v2/storage"
)

// session tells ids one at a time as the coordinator sends a session: each with previous =
// the last memory of each of the (at most three) experiences before it, oldest first.
func session(t *testing.T, s *State, sequence uint64, at uint64, ids ...string) uint64 {
	t.Helper()
	for index, id := range ids {
		previous := ids[max(0, index-3):index]
		observeAt(t, s, sequence, at, told(at, []string{id}, previous...))
		sequence++
	}
	return sequence
}

func TestObserveLinksEachArrivedMemoryToEveryPreviousMemoryItKeeps(t *testing.T) {
	s := fixture(t, 20)
	observeAt(t, s, 1, 1000, told(1000, []string{"7"}))
	observeAt(t, s, 2, 1000, told(1000, []string{"8"}, "7"))
	result, _ := observeAt(t, s, 3, 1000, told(1000, []string{"5", "6"}, "3", "8", "7"))
	if result.Applied != 1+2*2 || len(result.Skipped) != 0 {
		t.Fatalf("result: %+v", result)
	}
	for _, pair := range [][2]string{{"5", "8"}, {"5", "7"}, {"6", "8"}, {"6", "7"}, {"5", "6"}} {
		if l, ok := linkOf(t, s, pair[0], pair[1]); !ok || !near(l.Weight, .28) || l.Potentiations != 1 || l.LastPotentiatedAtUS != 1000 {
			t.Fatalf("%v: %+v %v", pair, l, ok)
		}
	}
	p, _ := s.pools.Get("a")
	if p.has("3") {
		t.Fatal("a previous memory never seen was kept as a node")
	}
	validState(t, s)
}

// The coordinator names the last memory of each turn, so a turn of several memories is
// reached through its last one and the turn before it is reached too.
func TestATurnOfSeveralMemoriesDoesNotHideTheTurnBeforeIt(t *testing.T) {
	s := fixture(t, 20)
	observeAt(t, s, 1, 1000, told(1000, []string{"1"}))
	observeAt(t, s, 2, 2000, told(2000, []string{"10", "11", "12", "13"}, "1"))
	observeAt(t, s, 3, 3000, told(3000, []string{"20"}, "1", "13"))
	if !linked(t, s, "20", "13") || !linked(t, s, "20", "1") {
		t.Fatal("20 is not linked to the last memories of the two turns before it")
	}
	for _, id := range []string{"10", "11", "12"} {
		if linked(t, s, "20", id) {
			t.Fatalf("20 linked to %s, which the experience did not name", id)
		}
	}
}

// Nothing is inferred from times or ids: the links are exactly the ones the payload names.
func TestTheLinksAreThePayloadsWhateverTheTimesAndIds(t *testing.T) {
	s := fixture(t, 20)
	observeAt(t, s, 1, 5000, told(5000, []string{"30"}))
	observeAt(t, s, 2, 6000, told(6000, []string{"20"}, "30"))
	observeAt(t, s, 3, 4000, told(4000, []string{"10"}, "30", "20"))
	observeAt(t, s, 4, 4500, told(4500, []string{"5"}, "30", "20", "10"))
	for _, other := range []string{"30", "20", "10"} {
		if !linked(t, s, "5", other) {
			t.Fatalf("5 is not linked to %s though the experience named it", other)
		}
	}
	p, _ := s.pools.Get("a")
	if got := p.adjacency.Value("5").Len() - 1; got != 3 {
		t.Fatalf("5 has %d links, want the 3 named", got)
	}
}

func TestAPreviousMemoryNotKeptGivesNoLinkAndNoNode(t *testing.T) {
	s := fixture(t, 20)
	observeAt(t, s, 1, 1000, told(1000, []string{"2"}, "9"))
	session(t, s, 2, 1000, "3", "4")
	apply(t, s, nodeDelete("a", "4"))
	result, _ := observeAt(t, s, 4, 1000, told(1000, []string{"5"}, "3", "4"))
	p, _ := s.pools.Get("a")
	if result.Applied != 1 || p.has("9") || p.has("4") || !linked(t, s, "5", "3") {
		t.Fatalf("a previous memory never seen or deleted was linked or came back: %+v", result)
	}
	validState(t, s)
}

func TestADuplicatedPreviousMemoryIsLinkedOnce(t *testing.T) {
	s := fixture(t, 20)
	observeAt(t, s, 1, 1000, told(1000, []string{"7"}))
	result, _ := observeAt(t, s, 2, 1000, told(1000, []string{"8"}, "7", "7"))
	if l, _ := linkOf(t, s, "7", "8"); result.Applied != 1 || l.Potentiations != 1 {
		t.Fatalf("a repeated previous memory potentiated twice: %+v %+v", result, l)
	}
}

func TestFiredMemoriesMakeNoNodeTraceOrLink(t *testing.T) {
	s := fixture(t, 20)
	observeAt(t, s, 1, 1000, told(1000, []string{"8"}))
	before, _ := linkOf(t, s, "8", "8")
	result, _ := observeAt(t, s, 2, 5000, experience(5000, []string{"1", "2"}, "8", .9, "9", .5))
	if result.Applied != 1 || linked(t, s, "1", "8") || linked(t, s, "2", "9") {
		t.Fatalf("fired memories were linked: %+v", result)
	}
	p, _ := s.pools.Get("a")
	if p.has("9") || p.nodes.Len() != 3 {
		t.Fatal("a fired memory was kept as a node")
	}
	if after, _ := linkOf(t, s, "8", "8"); after != before {
		t.Fatalf("a fired memory's trace was potentiated: %+v then %+v", before, after)
	}
}

func TestThePreviousMemoriesTracesAreLeftAsTheyWere(t *testing.T) {
	s := fixture(t, 20)
	session(t, s, 1, 1000, "1", "2", "3")
	before := map[string]Link{}
	for _, id := range []string{"1", "2", "3"} {
		before[id], _ = linkOf(t, s, id, id)
	}
	observeAt(t, s, 4, 9000, told(9000, []string{"4"}, "1", "2", "3"))
	for id, trace := range before {
		if after, _ := linkOf(t, s, id, id); after != trace {
			t.Fatalf("the trace of previous memory %s changed: %+v then %+v", id, trace, after)
		}
	}
	if trace, _ := linkOf(t, s, "4", "4"); trace.LastPotentiatedAtUS != 9000 || trace.Weight != 1 {
		t.Fatalf("the arrived trace: %+v", trace)
	}
}

// Two sessions told in turns in one pool never link to each other.
func TestInterleavedSessionsStayApart(t *testing.T) {
	s := fixture(t, 40)
	a, b := []string{"1", "2", "3", "4", "5"}, []string{"11", "12", "13", "14", "15"}
	for index := range a {
		for offset, ids := range [][]string{a, b} {
			at := uint64(1000 + 2*index + offset)
			observeAt(t, s, uint64(2*index+offset+1), at, told(at, []string{ids[index]}, ids[max(0, index-3):index]...))
		}
	}
	for _, x := range a {
		for _, y := range b {
			if linked(t, s, x, y) {
				t.Fatalf("%s of one session is linked to %s of the other", x, y)
			}
		}
	}
	if !linked(t, s, "5", "2") || linked(t, s, "5", "1") || !linked(t, s, "15", "12") || linked(t, s, "15", "11") {
		t.Fatal("each session's memories are linked to their own three before")
	}
}

// One memory named by two sessions: each links to it and to what it named, never to the other's.
func TestOneMemoryNamedByTwoSessionsLinksNoBranchToTheOther(t *testing.T) {
	s := fixture(t, 20)
	session(t, s, 1, 1000, "1", "2", "3")
	observeAt(t, s, 4, 2000, told(2000, []string{"21"}, "3"))
	observeAt(t, s, 5, 2001, told(2001, []string{"4"}, "1", "2", "3"))
	observeAt(t, s, 6, 2002, told(2002, []string{"22"}, "3", "21"))
	if !linked(t, s, "21", "3") || linked(t, s, "21", "2") || linked(t, s, "21", "4") || linked(t, s, "22", "4") {
		t.Fatal("a branch was linked beyond what it named")
	}
	if !linked(t, s, "4", "1") || !linked(t, s, "22", "21") {
		t.Fatal("a branch lost a link it named")
	}
}

// A retry answers for the pairs the request names: those that exist now are applied, the
// others are skipped with why (an end not kept now, or the link deleted).
func TestARetryAnswersThePairsTheRequestNames(t *testing.T) {
	s := fixture(t, 20)
	session(t, s, 1, 1000, "1", "2", "3", "4", "5")
	value := told(1000, []string{"6"}, "3", "4", "5")
	observeAt(t, s, 6, 1000, value)
	apply(t, s, nodeDelete("a", "4"))
	body, err := s.ObserveResult("a", value, due())
	if err != nil {
		t.Fatal(err)
	}
	var result observeResult
	if err := json.Unmarshal(body, &result); err != nil {
		t.Fatal(err)
	}
	expected := observeResult{Applied: 2, Skipped: []observeSkip{{"4", "6", "missing_endpoint"}}, Together: []observePair{{"3", "6"}, {"5", "6"}}}
	if !reflect.DeepEqual(result, expected) {
		t.Fatalf("retry: %+v", result)
	}
	if l, _ := linkOf(t, s, "3", "6"); l.Potentiations != 1 {
		t.Fatal("answering a retry potentiated")
	}
}

func boundedEffect(nodes, links int) Observed {
	ids := []string{}
	for index := 1; index <= nodes; index++ {
		ids = append(ids, fmt.Sprint(index))
	}
	written := []Link{}
	for i := 0; i < len(ids) && len(written) < links; i++ {
		for j := i; j < len(ids) && len(written) < links; j++ {
			from, to := ordered(ids[i], ids[j])
			written = append(written, Link{From: from, To: to, Weight: .28, Potentiations: 1, LastPotentiatedAtUS: 1, Sequence: 9})
		}
	}
	return observed("a", ids, written)
}

func TestAnEffectBeyondTheBoundsIsRefused(t *testing.T) {
	if !observedOrigin(boundedEffect(MaxObserveNodes, MaxObserveLinks), 9) {
		t.Fatal("an effect at the bounds was refused")
	}
	if observedOrigin(boundedEffect(MaxObserveNodes+1, 1), 9) {
		t.Fatal("an effect naming one id too many was accepted")
	}
	if observedOrigin(boundedEffect(MaxObserveNodes, MaxObserveLinks+1), 9) {
		t.Fatal("an effect of one link too many was accepted")
	}
}

func TestCheckpointRowsOfFormatTwoRefuseWithTheirMessage(t *testing.T) {
	s := fixture(t, 20)
	boundary := storage.Boundary{StoreGeneration: identity(1).StoreGeneration, Sequence: 10}
	rows := map[string][]byte{
		string(nodeKey("a", "1")):                         []byte(`{"format_version":2,"kind":"node","pool_id":"a","memory_id":"1"}`),
		string(linkRowKey("a", Link{From: "1", To: "2"})): []byte(`{"format_version":2,"kind":"link","pool_id":"a","link":{"from":"1","to":"2","weight":0.28,"potentiations":1,"last_potentiated_at_us":1,"sequence":1}}`),
	}
	for key, value := range rows {
		if err := s.Restore([]byte(key), value, boundary); !errors.Is(err, ErrFiredFormat) {
			t.Fatalf("restore of a format 2 row: %v", err)
		}
		if _, err := validRow([]byte(key), value, boundary); !errors.Is(err, ErrFiredFormat) {
			t.Fatalf("verify of a format 2 row: %v", err)
		}
	}
}
