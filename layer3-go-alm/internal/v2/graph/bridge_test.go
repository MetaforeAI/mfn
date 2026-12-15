package graph

import (
	"fmt"
	"reflect"
	"testing"
	"time"

	"github.com/mfn/layer3_alm/internal/v2/contracts"
)

func bindMemory(t *testing.T, s *State, seq *uint64, at uint64, mem string, hubs ...string) {
	t.Helper()
	obs := withSubjects(told(at, []string{mem}), contracts.SubjectBinding{MemoryID: mem, SubjectIDs: hubs})
	observeAt(t, s, *seq, at, obs)
	*seq++
}

// subjectChainFixture builds 1 -> H1 -> 2 -> H2 -> 3 -> ... -> (hops+1) with every hub at
// exact degree hubDeg (attaching leaf filler memories when hubDeg > 2).
func subjectChainFixture(t *testing.T, hops, hubDeg int, at uint64) (*State, []string) {
	t.Helper()
	capacity := uint64((hops+1)*hubDeg + 32)
	s := fixture(t, capacity)
	seq, filler := uint64(1), 1000
	hubs := make([]string, hops)
	for i := 0; i < hops; i++ {
		hubs[i] = subjID(uint64(100 + i))
	}
	for m := 1; m <= hops+1; m++ {
		bound := []string{}
		if m > 1 {
			bound = append(bound, hubs[m-2])
		}
		if m <= hops {
			bound = append(bound, hubs[m-1])
		}
		bindMemory(t, s, &seq, at, fmt.Sprint(m), bound...)
	}
	for _, hub := range hubs {
		for extra := 2; extra < hubDeg; extra++ {
			bindMemory(t, s, &seq, at, fmt.Sprint(filler), hub)
			filler++
		}
	}
	return s, hubs
}

func assertDescending(t *testing.T, nodes map[string]activated, ids ...string) {
	t.Helper()
	prev := 2.0
	for _, id := range ids {
		got, ok := nodes[id]
		if !ok {
			t.Fatalf("missing node %s in %+v", id, nodes)
		}
		if got.Total >= prev || got.Total < DefaultConfig().Hebbian.Threshold {
			t.Fatalf("node %s total %.6f not strictly below %.6f or below threshold", id, got.Total, prev)
		}
		prev = got.Total
	}
}

func assertBridgedWirePath(t *testing.T, node activated, via string, wantDepth uint8) {
	t.Helper()
	if node.Path == nil || node.Path.Via != via || node.Path.Depth != wantDepth {
		t.Fatalf("node %s path=%+v want via=%s depth=%d", node.MemoryID, node.Path, via, wantDepth)
	}
	if node.Path.Edge.Weight <= 0 || node.Path.Edge.Weight > 1 {
		t.Fatalf("node %s edge weight out of (0,1]: %+v", node.MemoryID, node.Path.Edge)
	}
	if _, ok := edgeSubjectEndpoint(node.Path.Edge.LinkID); !ok {
		t.Fatalf("node %s final edge not via subject hub: %+v", node.MemoryID, node.Path.Edge)
	}
	if node.Support != 0 {
		t.Fatalf("node %s bridged memory must have zero direct support: %+v", node.MemoryID, node)
	}
}

func TestTransitiveLowDegreeSubjectChainThreeAndFourHops(t *testing.T) {
	for _, deg := range []int{2, 6} {
		s, _ := subjectChainFixture(t, 5, deg, 1000)
		res := spread(t, s, 1000, cue("1"))
		if res.Truncated {
			t.Fatalf("deg=%d unexpectedly truncated: %+v", deg, res)
		}
		nodes := nodeMap(res)
		assertDescending(t, nodes, "1", "2", "3", "4", "5")
		assertBridgedWirePath(t, nodes["2"], "1", 2)
		for _, id := range []string{"3", "4", "5"} {
			assertBridgedWirePath(t, nodes[id], "1", 3)
		}
		if _, ok := nodes["6"]; ok {
			t.Fatalf("deg=%d exceeded transitive bridge round cap and reached hop 5: %+v", deg, nodes["6"])
		}
		qScaled := contracts.DefaultNeighborhood()
		qScaled.Seeds = []contracts.Seed{{MemoryID: "1", Cue: 0.6}}
		scaled := nodeMap(spread(t, s, 1000, qScaled))
		assertDescending(t, scaled, "1", "2", "3", "4")
	}
}

func TestTransitiveChainFromSeededSubjectHub(t *testing.T) {
	s := fixture(t, 64)
	seq := uint64(1)
	owner, ticket, comp, policy := subjID(200), subjID(201), subjID(202), subjID(203)
	// Owner hub has deg=10 (1 chain memory + 9 other owner memories); chain hubs have deg=2.
	bindMemory(t, s, &seq, 1000, "1", owner, ticket)
	bindMemory(t, s, &seq, 1000, "2", ticket, comp)
	bindMemory(t, s, &seq, 1000, "3", comp, policy)
	bindMemory(t, s, &seq, 1000, "4", policy)
	for i := 50; i < 59; i++ {
		bindMemory(t, s, &seq, 1000, fmt.Sprint(i), owner)
	}
	q := contracts.DefaultNeighborhood()
	q.Seeds = []contracts.Seed{{MemoryID: owner, Cue: 0.65}}
	res := spread(t, s, 1000, q)
	if res.Truncated {
		t.Fatalf("seeded subject chain truncated: %+v", res)
	}
	nodes := nodeMap(res)
	assertDescending(t, nodes, "1", "2", "3", "4")
	if nodes["1"].Path == nil || nodes["1"].Path.Depth != 1 {
		t.Fatalf("depth-1 seeded subject node: %+v", nodes["1"])
	}
	for _, id := range []string{"2", "3", "4"} {
		assertBridgedWirePath(t, nodes[id], owner, 3)
	}
}

func TestTransitiveChainFromTogetherEdgeAndDepthTwoHub(t *testing.T) {
	s := fixture(t, 40)
	seq := uint64(1)
	h1, h2, h3 := subjID(210), subjID(211), subjID(212)
	observeAt(t, s, seq, 1000, told(1000, []string{"1", "2"}))
	seq++
	observeAt(t, s, seq, 1000, told(1000, []string{"2", "20"}))
	seq++
	bindMemory(t, s, &seq, 1000, "2", h1)
	bindMemory(t, s, &seq, 1000, "3", h1, h2)
	bindMemory(t, s, &seq, 1000, "4", h2, h3)
	bindMemory(t, s, &seq, 1000, "5", h3)

	nodes := nodeMap(spread(t, s, 1000, cue("1")))
	// Direct 2-hop together neighbor (20) must outrank 1-together + subject bridge (3).
	assertDescending(t, nodes, "1", "2", "20", "3", "4", "5")
	for _, id := range []string{"3", "4", "5"} {
		assertBridgedWirePath(t, nodes[id], "1", 3)
	}
}

func TestTransitiveSubjectBridgeExactCapAndHighDegreeCutoff(t *testing.T) {
	// Exact MaxChainedSubjectHubDegree (8) chains through 3 and 4 bridges.
	sAtCap, _ := subjectChainFixture(t, 4, MaxChainedSubjectHubDegree, 1000)
	atCap := nodeMap(spread(t, sAtCap, 1000, cue("1")))
	assertDescending(t, atCap, "1", "2", "3", "4", "5")

	// High-degree hub (deg=9) on the 2nd bridge blocks all leakage beyond memory 2.
	sOverSecond := fixture(t, 64)
	seq := uint64(1)
	hLow, hHigh := subjID(220), subjID(221)
	bindMemory(t, sOverSecond, &seq, 1000, "1", hLow)
	bindMemory(t, sOverSecond, &seq, 1000, "2", hLow, hHigh)
	for i := 30; i < 38; i++ {
		bindMemory(t, sOverSecond, &seq, 1000, fmt.Sprint(i), hHigh)
	}
	resSecond := spread(t, sOverSecond, 1000, cue("1"))
	nodesSecond := nodeMap(resSecond)
	if _, ok := nodesSecond["2"]; !ok || resSecond.Truncated {
		t.Fatalf("expected memory 2 without truncation: %+v", resSecond)
	}
	for i := 30; i < 38; i++ {
		if _, ok := nodesSecond[fmt.Sprint(i)]; ok {
			t.Fatalf("forbidden node %d leaked through deg=%d hub", i, MaxChainedSubjectHubDegree+1)
		}
	}
}

func TestHighDegreeFirstHubDoesNotChainFurther(t *testing.T) {
	s := fixture(t, 64)
	seq := uint64(1)
	hBroad, hNarrow := subjID(230), subjID(231)
	// Memory 1 -> hBroad (deg=9) -> memory 2 (reaches depth 2) -> hNarrow (deg=2) -> forbidden 99.
	bindMemory(t, s, &seq, 1000, "1", hBroad)
	bindMemory(t, s, &seq, 1000, "2", hBroad, hNarrow)
	bindMemory(t, s, &seq, 1000, "99", hNarrow)
	for i := 40; i < 47; i++ {
		bindMemory(t, s, &seq, 1000, fmt.Sprint(i), hBroad)
	}
	res := spread(t, s, 1000, cue("1"))
	nodes := nodeMap(res)
	if _, ok := nodes["2"]; !ok || res.Truncated {
		t.Fatalf("existing 2-hop deg=9 bridge must remain intact: %+v", res)
	}
	if _, ok := nodes["99"]; ok {
		t.Fatalf("node 99 leaked transitively past deg=%d first hub: %+v", MaxChainedSubjectHubDegree+1, nodes["99"])
	}
}

func TestTransitiveSubjectBridgeAntiCycleAndDiamondPreference(t *testing.T) {
	s := fixture(t, 64)
	seq := uint64(1)
	h1, hNarrow, hWider, h3, hCycle := subjID(240), subjID(241), subjID(242), subjID(243), subjID(244)
	// 1 -> h1 -> 2 -> (hNarrow deg=2 | hWider deg=6) -> 3 -> h3 -> 4, plus cycle edge 4 <-> hCycle <-> 3.
	bindMemory(t, s, &seq, 1000, "1", h1)
	bindMemory(t, s, &seq, 1000, "2", h1, hNarrow, hWider)
	bindMemory(t, s, &seq, 1000, "3", hNarrow, hWider, h3, hCycle)
	bindMemory(t, s, &seq, 1000, "4", h3, hCycle)
	for i := 70; i < 74; i++ {
		bindMemory(t, s, &seq, 1000, fmt.Sprint(i), hWider)
	}
	first := spread(t, s, 1000, cue("1"))
	second := spread(t, s, 1000, cue("1"))
	if !reflect.DeepEqual(first, second) {
		t.Fatal("transitive bridging is non-deterministic across identical reads")
	}
	nodes := nodeMap(first)
	if nodes["1"].Spread != 0 {
		t.Fatalf("seed received cycle echo: %+v", nodes["1"])
	}
	assertDescending(t, nodes, "1", "2", "3", "4")
	if hub, ok := edgeSubjectEndpoint(nodes["3"].Path.Edge.LinkID); !ok || hub != hNarrow {
		t.Fatalf("diamond did not prefer lower-degree hub %s: %+v", hNarrow, nodes["3"].Path)
	}
	p, _ := s.pools.Get("a")
	before := collect(p)
	_ = spread(t, s, 1000, cue("1"))
	if !reflect.DeepEqual(before, collect(p)) {
		t.Fatal("transitive bridging mutated canonical graph state")
	}
}

func TestTransitiveSubjectBridgeRespectsDecayAndFlatMode(t *testing.T) {
	const dayUS = uint64(86_400_000_000)
	t0, aged := uint64(1000), uint64(1000)+200*dayUS
	s, _ := subjectChainFixture(t, 3, 2, t0)

	defNodes := nodeMap(spread(t, s, aged, cueWithDecay(decayPtr(contracts.DecayDefault), "1")))
	if len(defNodes) != 1 || !near(defNodes["1"].Total, 0.1) {
		t.Fatalf("aged default-decay chain must not resurrect stale hops: %+v", defNodes)
	}
	flatNodes := nodeMap(spread(t, s, aged, cueWithDecay(decayPtr(contracts.DecayFlat), "1")))
	assertDescending(t, flatNodes, "1", "2", "3", "4")
}

func TestTransitiveSubjectBridgeMaxNodesMaxDepthOneAndDeadline(t *testing.T) {
	s, _ := subjectChainFixture(t, 4, 2, 1000)
	bounded := cue("1")
	bounded.MaxNodes = 2
	res := spread(t, s, 1000, bounded)
	nodes := nodeMap(res)
	if !res.Truncated || len(nodes) > 3 {
		t.Fatalf("max_nodes=2 not enforced: %+v", res)
	}
	if _, ok := nodes["3"]; ok {
		t.Fatalf("max_nodes=2 admitted transitive node 3: %+v", res)
	}

	sDepth1, _ := subjectChainFixture(t, 3, 2, 1000)
	sDepth1.config.Hebbian.MaxDepth = 1
	d1Nodes := nodeMap(spread(t, sDepth1, 1000, cue("1")))
	if _, ok := d1Nodes["2"]; ok {
		t.Fatalf("MaxDepth=1 must not run transitive bridging: %+v", d1Nodes)
	}

	tx, _ := s.Begin(due())
	p, _ := tx.pool("a")
	tx.Close()
	w := &walk{p: p, q: cue("1"), config: s.config, now: 1000, deadline: due(),
		nodes: map[string]*activated{}, expanded: map[string]bool{}, bridgedHubs: map[string]bool{},
		levels: map[string]uint8{}, result: neighborhoodResult{Nodes: []activated{}, MissingSeeds: []string{}}}
	d1 := w.direct(w.seeds())
	d2 := w.level(d1, 2)
	w.deadline = time.Now().Add(-time.Second)
	w.bridgeSubjects(d1, d2)
	if !w.expired || !w.result.Truncated {
		t.Fatal("expired deadline during bridgeSubjects did not truncate")
	}
	if _, ok := w.nodes["3"]; ok {
		t.Fatalf("expired bridgeSubjects still admitted node 3: %+v", w.nodes["3"])
	}
}

func TestTransitiveSubjectBridgeReinforcementAndDenseHubIsolation(t *testing.T) {
	s := fixture(t, 256)
	seq := uint64(1)
	h1, hWeak, hStrong, hGeneric := subjID(300), subjID(301), subjID(302), subjID(303)
	// Memory 1 -> h1 -> 2; from 2, hStrong (2x potentiated) -> 30 vs hWeak (1x) -> 31,
	// plus hGeneric (deg=40) attached to 2 must NOT leak any of 100..138.
	bindMemory(t, s, &seq, 1000, "1", h1)
	bindMemory(t, s, &seq, 1000, "2", h1, hWeak, hStrong, hGeneric)
	bindMemory(t, s, &seq, 1000, "30", hStrong)
	bindMemory(t, s, &seq, 1000, "31", hWeak)
	bindMemory(t, s, &seq, 1000, "2", hStrong)
	bindMemory(t, s, &seq, 1000, "30", hStrong)
	for i := 100; i < 139; i++ {
		bindMemory(t, s, &seq, 1000, fmt.Sprint(i), hGeneric)
	}
	res := spread(t, s, 1000, cue("1"))
	nodes := nodeMap(res)
	if res.Truncated {
		t.Fatalf("dense hub isolation unexpectedly truncated: %+v", res)
	}
	if nodes["30"].Total <= nodes["31"].Total || nodes["30"].Total >= nodes["2"].Total {
		t.Fatalf("reinforced bridge ordering invalid: m2=%+v strong=%+v weak=%+v", nodes["2"], nodes["30"], nodes["31"])
	}
	for i := 100; i < 139; i++ {
		if _, ok := nodes[fmt.Sprint(i)]; ok {
			t.Fatalf("forbidden node %d leaked via deg=40 generic hub", i)
		}
	}
}

func TestTransitiveBridgedNeverDisplacesWeakerNonBridgedUnderTightLimit(t *testing.T) {
	s := fixture(t, 128)
	seq := uint64(1)
	h1, h2, h3, hBroad := subjID(310), subjID(311), subjID(312), subjID(313)
	// Strong seed 1 drives a 3-hop chain (raw bridged 3=0.048, 4=0.043).
	bindMemory(t, s, &seq, 1000, "1", h1)
	bindMemory(t, s, &seq, 1000, "2", h1, h2)
	bindMemory(t, s, &seq, 1000, "3", h2, h3)
	bindMemory(t, s, &seq, 1000, "4", h3)
	// Weaker seed 9 (cue=0.6) connects via broad hub (deg=40) to depth-2 peer 50..53 (~0.0218).
	bindMemory(t, s, &seq, 1000, "9", hBroad)
	for i := 50; i < 89; i++ {
		bindMemory(t, s, &seq, 1000, fmt.Sprint(i), hBroad)
	}
	q := contracts.DefaultNeighborhood()
	q.Seeds = []contracts.Seed{{MemoryID: "1", Cue: 1}, {MemoryID: "9", Cue: 0.6}}
	res := spread(t, s, 1000, q)
	// Collect non-subject hits in wire order (simulating tight limit truncation) and by score.
	var nonSubject []activated
	for _, n := range res.Nodes {
		if !contracts.IsSubjectID(numeric(n.MemoryID)) && n.Cue == 0 {
			nonSubject = append(nonSubject, n)
		}
	}
	// Expect 1 (node "2") + 8 (top fanout from hBroad) = 9 non-bridged depth-2 hits, then "3", "4".
	if len(nonSubject) != 11 {
		t.Fatalf("expected 9 non-bridged + 2 bridged non-subject hits, got %d: %+v", len(nonSubject), nonSubject)
	}
	weakestNonBridged := nonSubject[8]
	firstBridged, secondBridged := nonSubject[9], nonSubject[10]
	if firstBridged.MemoryID != "3" || secondBridged.MemoryID != "4" {
		t.Fatalf("bridged nodes displaced non-bridged hits under tight limit: tail=%+v", nonSubject[8:])
	}
	if firstBridged.Spread >= weakestNonBridged.Spread || secondBridged.Spread >= firstBridged.Spread {
		t.Fatalf("score order would displace on re-sort: weak=%.6f b1=%.6f b2=%.6f",
			weakestNonBridged.Spread, firstBridged.Spread, secondBridged.Spread)
	}
	if secondBridged.Total < DefaultConfig().Hebbian.Threshold || !near(firstBridged.Spread, firstBridged.Path.Contribution) {
		t.Fatalf("bridged threshold or path contribution mismatch: b1=%+v b2=%+v", firstBridged, secondBridged)
	}
}

func TestTransitiveBridgedFillsRemainingSlotsAfterDirectAndOneBridge(t *testing.T) {
	s := fixture(t, 64)
	seq := uint64(1)
	h1, h2, h3 := subjID(320), subjID(321), subjID(322)
	// Strong seed 1 -> 3-hop chain (2, 3, 4); weak seed 9 (cue=0.1) -> direct together neighbor 70 (support=0.028).
	bindMemory(t, s, &seq, 1000, "1", h1)
	bindMemory(t, s, &seq, 1000, "2", h1, h2)
	bindMemory(t, s, &seq, 1000, "3", h2, h3)
	bindMemory(t, s, &seq, 1000, "4", h3)
	observeAt(t, s, seq, 1000, told(1000, []string{"9", "70"}))
	seq++

	q := contracts.DefaultNeighborhood()
	q.Seeds = []contracts.Seed{{MemoryID: "1", Cue: 1}, {MemoryID: "9", Cue: 0.1}}
	res := spread(t, s, 1000, q)
	var hits []activated
	for _, n := range res.Nodes {
		if !contracts.IsSubjectID(numeric(n.MemoryID)) && n.Cue == 0 {
			hits = append(hits, n)
		}
	}
	// Tight limit=4: 2 non-bridged ("2" depth-2, "70" direct support=0.028) first, then bridged "3", "4" fill remaining slots.
	wantIDs := []string{"2", "70", "3", "4"}
	if len(hits) != len(wantIDs) {
		t.Fatalf("expected 4 non-subject hits, got %d: %+v", len(hits), hits)
	}
	for i, want := range wantIDs {
		if hits[i].MemoryID != want {
			t.Fatalf("slot %d: got %s want %s (hits=%+v)", i, hits[i].MemoryID, want, hits)
		}
	}
	if hits[2].Spread >= hits[1].Support || hits[3].Spread >= hits[2].Spread {
		t.Fatalf("direct neighbor 70 displaced by score: direct=%.6f b1=%.6f b2=%.6f",
			hits[1].Support, hits[2].Spread, hits[3].Spread)
	}
}
