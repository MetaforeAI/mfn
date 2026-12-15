package graph

import (
	"encoding/json"
	"fmt"
	"reflect"
	"sort"
	"testing"
	"time"

	"github.com/mfn/layer3_alm/internal/v2/contracts"
)

// chainFixture: 3 follows 2 (2-3 at .28), then 1 and 2 arrive together (1-2 at .28), 4
// alone. 1 and 3 never share an experience or a window.
func chainFixture(t *testing.T) *State {
	s := fixture(t, 20)
	observeAt(t, s, 1, 1000, told(1000, []string{"2"}))
	observeAt(t, s, 2, 1000, told(1000, []string{"3"}, "2"))
	observeAt(t, s, 3, 1000, told(1000, []string{"1", "2"}))
	observeAt(t, s, 4, 1000, told(1000, []string{"4"}))
	return s
}

func spread(t *testing.T, s *State, now uint64, q contracts.Neighborhood) neighborhoodResult {
	t.Helper()
	body, err := s.Neighborhood("a", q, now, due())
	if err != nil {
		t.Fatal(err)
	}
	var result neighborhoodResult
	if err := json.Unmarshal(body, &result); err != nil {
		t.Fatal(err)
	}
	return result
}

func cue(seeds ...string) contracts.Neighborhood {
	q := contracts.DefaultNeighborhood()
	for _, seed := range seeds {
		q.Seeds = append(q.Seeds, contracts.Seed{MemoryID: seed, Cue: 1})
	}
	return q
}

func totals(result neighborhoodResult) string {
	text := ""
	for _, node := range result.Nodes {
		text += fmt.Sprintf("%s:%.4f ", node.MemoryID, node.Total)
	}
	return text
}

func TestSpreadReachesWhatArrivedTogetherAndWhatWentBeforeIt(t *testing.T) {
	result := spread(t, chainFixture(t), 1000, cue("1", "99"))
	if totals(result) != "1:1.0000 2:0.2800 3:0.0784 " {
		t.Fatalf("spread: %s", totals(result))
	}
	path := result.Nodes[2].Path
	expected := &spreadPath{Via: "1", Depth: 2, Edge: hitLink{LinkID: "2:3", Kind: togetherKind, Weight: .28}, Contribution: .28 * .28}
	if path == nil || path.Via != expected.Via || path.Depth != 2 || path.Edge.LinkID != "2:3" || path.Edge.Kind != togetherKind || !near(path.Edge.Weight, .28) || !near(path.Contribution, expected.Contribution) {
		t.Fatalf("path: %+v", path)
	}
	if result.Nodes[0].Path != nil || !reflect.DeepEqual(result.MissingSeeds, []string{"99"}) || result.Truncated {
		t.Fatalf("seed path, missing seeds or truncation: %+v", result)
	}
	if result.EdgesExamined != 3 {
		t.Fatalf("a trace was examined: %d edges", result.EdgesExamined)
	}
}

func TestSpreadScalesByDecayedTraceStrength(t *testing.T) {
	later := uint64(1000 + halfLifeUS)
	result := spread(t, chainFixture(t), later, cue("1"))
	if len(result.Nodes) != 2 || !near(result.Nodes[0].Strength, .5) || !near(result.Nodes[0].Total, .5) || !near(result.Nodes[1].Total, .14*.5) {
		t.Fatalf("decayed spread: %s %+v", totals(result), result.Nodes)
	}
}

func TestSpreadThresholdAndMaxNodes(t *testing.T) {
	s := chainFixture(t)
	if result := spread(t, s, 1000, cue("1")); len(result.Nodes) != 3 {
		t.Fatalf("default: %s", totals(result))
	}
	bounded := cue("1")
	bounded.MaxNodes = 1
	if result := spread(t, s, 1000, bounded); totals(result) != "1:1.0000 2:0.2800 " || !result.Truncated {
		t.Fatalf("max_nodes: %s %v", totals(result), result.Truncated)
	}
	s.config.Hebbian.Threshold = .1
	if result := spread(t, s, 1000, cue("1")); totals(result) != "1:1.0000 2:0.2800 " {
		t.Fatalf("threshold: %s", totals(result))
	}
}

func TestSpreadNeverFlowsBackAndOrdersByTotalThenId(t *testing.T) {
	s := fixture(t, 40)
	for index := 0; index < 12; index++ {
		observeAt(t, s, uint64(index+1), 1000, experience(1000, []string{"1", fmt.Sprint(20 + index)}))
	}
	result := spread(t, s, 1000, cue("1"))
	if len(result.Nodes) != 1+12 {
		t.Fatalf("all direct evidence, independent of multi-hop fanout: %s", totals(result))
	}
	ids := []string{}
	for _, node := range result.Nodes[1:] {
		ids = append(ids, node.MemoryID)
		if node.Spread != node.Total || node.Path == nil || node.Path.Depth != 1 {
			t.Fatalf("node %+v", node)
		}
	}
	if !sort.SliceIsSorted(ids, func(i, j int) bool { return numeric(ids[i]) < numeric(ids[j]) }) || ids[0] != "20" {
		t.Fatalf("order: %v", ids)
	}
	if result.Nodes[0].Spread != 0 {
		t.Fatal("a seed received its own echo")
	}
}

// topicFixture: six anchors 1..6, each arriving with its partner 11..16 in one session, so
// every pair is linked to its window: a dense cluster.
func topicFixture(t *testing.T) (*State, []string) {
	s := fixture(t, 20)
	ids := []string{}
	for pair := 1; pair <= 6; pair++ {
		previous := []string{}
		if len(ids) > 0 {
			previous = []string{ids[len(ids)-1]}
		}
		anchor, partner := fmt.Sprint(pair), fmt.Sprint(10+pair)
		observeAt(t, s, uint64(pair), 1000, told(1000, []string{anchor, partner}, previous...))
		ids = append(ids, anchor, partner)
	}
	return s, ids
}

func strongestLink(t *testing.T, s *State, ids []string) float64 {
	t.Helper()
	strongest := 0.0
	for _, a := range ids {
		for _, b := range ids {
			if l, ok := linkOf(t, s, a, b); ok && a != b {
				strongest = max(strongest, s.config.Hebbian.linkWeight(l, 1000))
			}
		}
	}
	return strongest
}

func TestSpreadIsTheStrongestChainNotTheClusterSize(t *testing.T) {
	s, ids := topicFixture(t)
	q := cue("1")
	for anchor := 2; anchor <= 6; anchor++ {
		q.Seeds = append(q.Seeds, contracts.Seed{MemoryID: fmt.Sprint(anchor), Cue: .75})
	}
	result := spread(t, s, 1000, q)
	bound := 1 * strongestLink(t, s, ids)
	for _, node := range result.Nodes {
		if node.Spread > bound+1e-12 {
			t.Fatalf("node %s spread %.4f above cue x strongest link %.4f: %s", node.MemoryID, node.Spread, bound, totals(result))
		}
		if node.Cue == .75 && node.Spread >= node.Cue {
			t.Fatalf("seed %s spread %.4f not below its cue: %s", node.MemoryID, node.Spread, totals(result))
		}
	}
	for _, node := range result.Nodes {
		if node.Cue == 0 {
			if node.MemoryID != "11" || node.Path == nil || node.Path.Via != "1" || !near(node.Spread, node.Path.Contribution) {
				t.Fatalf("first non-seed %+v, want 11 via 1: %s", node, totals(result))
			}
			return
		}
	}
	t.Fatalf("no non-seed node: %s", totals(result))
}

func TestSpreadCarriesTheStrongestContributionWithItsVia(t *testing.T) {
	s := chainFixture(t)
	observeAt(t, s, 5, 1000, experience(1000, []string{"5", "2"}))
	q := cue("1")
	q.Seeds = append(q.Seeds, contracts.Seed{MemoryID: "5", Cue: .5})
	result := spread(t, s, 1000, q)
	nodes := map[string]activated{}
	for _, node := range result.Nodes {
		nodes[node.MemoryID] = node
	}
	weight := func(a, b string) float64 {
		l, _ := linkOf(t, s, a, b)
		return s.config.Hebbian.linkWeight(l, 1000)
	}
	two, three := nodes["2"], nodes["3"]
	if !near(two.Spread, max(weight("1", "2"), .5*weight("5", "2"))) || two.Path == nil || two.Path.Via != "1" {
		t.Fatalf("node 2 %+v: %s", two, totals(result))
	}
	if !near(three.Spread, two.Spread*weight("2", "3")) || three.Path == nil || three.Path.Via != "1" || three.Path.Depth != 2 {
		t.Fatalf("node 3 carried a sum or lost its via %+v: %s", three, totals(result))
	}
}

func TestSpreadStopsAtTheDeadline(t *testing.T) {
	s := chainFixture(t)
	tx, _ := s.Begin(due())
	p, _ := tx.pool("a")
	tx.Close()
	w := &walk{p: p, q: cue("1"), config: s.config, now: 1000, deadline: time.Now(), nodes: map[string]*activated{},
		expanded: map[string]bool{}, levels: map[string]uint8{}, result: neighborhoodResult{Nodes: []activated{}, MissingSeeds: []string{}}}
	w.run()
	if !w.result.Truncated || !w.expired {
		t.Fatal("expired walk not truncated")
	}
}

// Support: 3 is linked to seeds 1 (cue 1) and 2 (cue .5); 1 and 2 to each other; 4 to 3 only.
func TestSupportSumsWhatEverySeedSendsOverItsDirectLinks(t *testing.T) {
	s := fixture(t, 20)
	for index, pair := range [][]string{{"1", "3"}, {"2", "3"}, {"3", "4"}, {"1", "2"}} {
		observeAt(t, s, uint64(index+1), 1000, told(1000, pair))
	}
	q := cue("1")
	q.Seeds = append(q.Seeds, contracts.Seed{MemoryID: "2", Cue: .5})
	nodes := map[string]activated{}
	for _, node := range spread(t, s, 1000, q).Nodes {
		nodes[node.MemoryID] = node
	}
	expected := map[string]float64{"3": .28 + .5*.28, "2": .28, "1": .5 * .28, "4": 0}
	for id, support := range expected {
		if node, ok := nodes[id]; !ok || !near(node.Support, support) {
			t.Fatalf("support of %s: %+v, want %.4f", id, node, support)
		}
	}
	if !near(nodes["3"].Spread, .28) || !near(nodes["4"].Spread, .28*.28) {
		t.Fatalf("spread is still the strongest chain: %+v %+v", nodes["3"], nodes["4"])
	}
}

func TestSupportIsOnTheWire(t *testing.T) {
	body, err := chainFixture(t).Neighborhood("a", cue("1"), 1000, due())
	if err != nil {
		t.Fatal(err)
	}
	var answer struct {
		Nodes []map[string]json.RawMessage `json:"nodes"`
	}
	if err := json.Unmarshal(body, &answer); err != nil || len(answer.Nodes) != 3 {
		t.Fatalf("answer %s: %v", body, err)
	}
	for _, node := range answer.Nodes {
		if _, ok := node["support"]; !ok {
			t.Fatalf("node without support: %s", body)
		}
	}
}
