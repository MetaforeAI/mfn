package graph

import (
	"encoding/json"
	"fmt"
	"math"
	"reflect"
	"strconv"
	"testing"

	"github.com/mfn/layer3_alm/internal/v2/contracts"
	"github.com/mfn/layer3_alm/internal/v2/storage"
)

const (
	may2023US = uint64(1_683_504_000_000_000)
	dec2026US = uint64(1_796_428_800_000_000)
)

func subjID(offset uint64) string { return strconv.FormatUint(contracts.SubjectIDBase+offset, 10) }

func withSubjects(obs contracts.Observe, bindings ...contracts.SubjectBinding) contracts.Observe {
	obs.Subjects = bindings
	return obs
}

func nodeMap(result neighborhoodResult) map[string]activated {
	out := make(map[string]activated, len(result.Nodes))
	for _, node := range result.Nodes {
		out[node.MemoryID] = node
	}
	return out
}

func TestHistoricalNowUSControlsDecay(t *testing.T) {
	s := fixture(t, 20)
	observeAt(t, s, 1, dec2026US, told(may2023US, []string{"1", "2"}))
	observeAt(t, s, 2, dec2026US, told(may2023US, []string{"3"}, "2"))

	freshLinks := linksAmong(t, s, may2023US, "1", "2", "3")
	agedLinks := linksAmong(t, s, dec2026US, "1", "2", "3")
	if len(freshLinks) != 2 || !near(freshLinks[0].Weight, .28) || !near(freshLinks[1].Weight, .28) {
		t.Fatalf("2023 links: %+v", freshLinks)
	}
	if len(agedLinks) != 2 || !near(agedLinks[0].Weight, .1) || !near(agedLinks[1].Weight, .1) {
		t.Fatalf("2026 aged links should decay to floor: %+v", agedLinks)
	}
	fresh := nodeMap(spread(t, s, may2023US, cue("1")))
	aged := nodeMap(spread(t, s, dec2026US, cue("1")))
	if _, ok := fresh["3"]; !ok || !near(fresh["2"].Total, .28) {
		t.Fatalf("2023 spread lost 2-hop link: %+v", fresh)
	}
	if _, ok := aged["3"]; ok || len(aged) != 1 || !near(aged["1"].Total, .1) {
		t.Fatalf("2026 spread did not decay to floor: %+v", aged)
	}
}

func TestSubjectHubPotentiationReplayAndRetry(t *testing.T) {
	s, replayed := fixture(t, 40), fixture(t, 40)
	s0, s1 := subjID(0), subjID(1)
	obs := withSubjects(
		told(1000, []string{"1", "2"}),
		contracts.SubjectBinding{MemoryID: "1", SubjectIDs: []string{s0, s1}},
		contracts.SubjectBinding{MemoryID: "2", SubjectIDs: []string{s0}},
	)
	res, prepared := observeAt(t, s, 1, 1000, obs)
	if res.Applied != 4 || len(res.Together) != 4 {
		t.Fatalf("observe with subjects result: %+v", res)
	}
	for _, id := range []string{"1", "2", s0, s1} {
		if trace, ok := linkOf(t, s, id, id); !ok || trace.Weight != 1 || trace.Potentiations != 1 {
			t.Fatalf("trace %s: %+v %v", id, trace, ok)
		}
	}
	for _, pair := range [][2]string{{"1", "2"}, {"1", s0}, {"1", s1}, {"2", s0}} {
		if l, ok := linkOf(t, s, pair[0], pair[1]); !ok || !near(l.Weight, .28) {
			t.Fatalf("link %v: %+v %v", pair, l, ok)
		}
	}
	ev := storage.Event{Receipt: storage.Receipt{
		StoreGeneration: identity(1).StoreGeneration, WriterEpoch: identity(1).WriterEpoch,
		Sequence: 1, OperationID: identity(1).OperationID,
	}, Payload: prepared.Payload}
	if err := replayed.Replay(ev); err != nil {
		t.Fatalf("replay with subjects failed: %v", err)
	}
	pOrig, _ := s.pools.Get("a")
	pCopy, _ := replayed.pools.Get("a")
	if !reflect.DeepEqual(collect(pOrig), collect(pCopy)) || replayed.used != s.used {
		t.Fatal("subject hub replay state mismatch")
	}
	validState(t, replayed)
	retryBody, err := s.ObserveResultAt("a", obs, 1, due())
	var retryRes observeResult
	if err != nil || json.Unmarshal(retryBody, &retryRes) != nil || !reflect.DeepEqual(retryRes, res) {
		t.Fatalf("retry result mismatch: %+v vs %+v (%v)", retryRes, res, err)
	}
}

func TestSeededSubjectOneHopAndUnseededSubjectTwoHopBridge(t *testing.T) {
	s := fixture(t, 40)
	hub := subjID(10)
	for index, mem := range []string{"1", "2", "3"} {
		obs := withSubjects(told(1000, []string{mem}), contracts.SubjectBinding{MemoryID: mem, SubjectIDs: []string{hub}})
		observeAt(t, s, uint64(index+1), 1000, obs)
	}
	seededDamped := 0.28 / math.Log(math.E+3)
	unseededDamped := 0.28 / math.Sqrt(1+math.Log(1+3))

	qOneHop := contracts.DefaultNeighborhood()
	qOneHop.Seeds = []contracts.Seed{{MemoryID: hub, Cue: 0.65}}
	oneHop := nodeMap(spread(t, s, 1000, qOneHop))
	if got := oneHop["2"]; !near(got.Total, 0.65*seededDamped) || got.Path == nil || got.Path.Depth != 1 {
		t.Fatalf("1-hop seeded subject: %+v want %.6f", got, 0.65*seededDamped)
	}

	qTwoHop := contracts.DefaultNeighborhood()
	qTwoHop.Seeds = []contracts.Seed{{MemoryID: "1", Cue: 0.6}}
	twoHop := nodeMap(spread(t, s, 1000, qTwoHop))
	wantTwo := 0.6 * 0.28 * unseededDamped
	if got, ok := twoHop["2"]; !ok || !near(got.Total, wantTwo) || got.Path == nil || got.Path.Depth != 2 || got.Path.Via != "1" {
		t.Fatalf("2-hop subject bridge: %+v (ok=%v) want %.6f", got, ok, wantTwo)
	}
}

func hubWithDegree(t *testing.T, degree int, hub string) *State {
	t.Helper()
	s := fixture(t, uint64(degree+10))
	for i := 1; i <= degree; i++ {
		mem := fmt.Sprint(i)
		obs := withSubjects(told(1000, []string{mem}), contracts.SubjectBinding{MemoryID: mem, SubjectIDs: []string{hub}})
		observeAt(t, s, uint64(i), 1000, obs)
	}
	return s
}

func TestUnseededSubjectHubDegreeCapAndSeededBypass(t *testing.T) {
	hubAtCap := subjID(20)
	sCap := hubWithDegree(t, MaxUnseededSubjectHubDegree, hubAtCap)
	// Memory 1 -> hub (deg=64) -> peers; with cue=1 and 2x potentiation on 1-hub & 2-hub so total >= 0.02.
	observeAt(t, sCap, 100, 1000, withSubjects(told(1000, []string{"1"}), contracts.SubjectBinding{MemoryID: "1", SubjectIDs: []string{hubAtCap}}))
	observeAt(t, sCap, 101, 1000, withSubjects(told(1000, []string{"2"}), contracts.SubjectBinding{MemoryID: "2", SubjectIDs: []string{hubAtCap}}))
	atCap := nodeMap(spread(t, sCap, 1000, cue("1")))
	if _, ok := atCap["2"]; !ok {
		t.Fatal("unseeded hub at exact degree cap 64 was skipped")
	}

	hubOver := subjID(21)
	sOver := hubWithDegree(t, MaxUnseededSubjectHubDegree+1, hubOver)
	observeAt(t, sOver, 200, 1000, withSubjects(told(1000, []string{"1"}), contracts.SubjectBinding{MemoryID: "1", SubjectIDs: []string{hubOver}}))
	observeAt(t, sOver, 201, 1000, withSubjects(told(1000, []string{"2"}), contracts.SubjectBinding{MemoryID: "2", SubjectIDs: []string{hubOver}}))
	unseededRes := spread(t, sOver, 1000, cue("1"))
	unseeded := nodeMap(unseededRes)
	if _, ok := unseeded["2"]; ok || unseededRes.Truncated {
		t.Fatalf("unseeded hub deg=%d must skip expansion without truncating: %+v", MaxUnseededSubjectHubDegree+1, unseededRes)
	}
	seeded := nodeMap(spread(t, sOver, 1000, cue(hubOver)))
	want := (0.28 + 0.2*(1-0.28)) / math.Log(math.E+float64(MaxUnseededSubjectHubDegree+1))
	if got, ok := seeded["2"]; !ok || !near(got.Total, want) {
		t.Fatalf("direct-seeded hub deg=%d failed: %+v (ok=%v) want %.6f", MaxUnseededSubjectHubDegree+1, got, ok, want)
	}
}

func TestUnseededSubjectHubSinglePotentiationAtCapAndAbove(t *testing.T) {
	hubCap := subjID(22)
	sCap := hubWithDegree(t, MaxUnseededSubjectHubDegree, hubCap)
	want := 0.28 * 0.28 / math.Sqrt(1+math.Log(1+float64(MaxUnseededSubjectHubDegree)))
	if want < sCap.config.Hebbian.Threshold {
		t.Fatalf("expected 2-hop weight at deg=%d >= threshold %.2f, got %.6f", MaxUnseededSubjectHubDegree, sCap.config.Hebbian.Threshold, want)
	}
	atCap := nodeMap(spread(t, sCap, 1000, cue("1")))
	if got, ok := atCap["10"]; !ok || got.Path == nil || got.Path.Depth != 2 || !near(got.Total, want) || got.Total < sCap.config.Hebbian.Threshold {
		t.Fatalf("unseeded deg=%d 2-hop peer: %+v (ok=%v) want %.6f", MaxUnseededSubjectHubDegree, got, ok, want)
	}
	qScaled := contracts.DefaultNeighborhood()
	qScaled.Seeds = []contracts.Seed{{MemoryID: "1", Cue: 0.6}}
	if got, ok := nodeMap(spread(t, sCap, 1000, qScaled))["10"]; !ok || !near(got.Total, 0.6*want) || got.Total < sCap.config.Hebbian.Threshold {
		t.Fatalf("unseeded deg=%d cue=0.6 peer: %+v (ok=%v) want %.6f", MaxUnseededSubjectHubDegree, got, ok, 0.6*want)
	}

	hubOver := subjID(23)
	sOver := hubWithDegree(t, MaxUnseededSubjectHubDegree+1, hubOver)
	overRes := spread(t, sOver, 1000, cue("1"))
	over := nodeMap(overRes)
	if _, ok := over["10"]; ok || len(over) != 2 || overRes.Truncated {
		t.Fatalf("unseeded deg=%d must block expansion without truncating: %+v", MaxUnseededSubjectHubDegree+1, overRes)
	}
}

func TestSubjectHubIDFDampingRanksLowDegreeHigher(t *testing.T) {
	s := fixture(t, 120)
	lowHub, highHub := subjID(30), subjID(31)
	seq := uint64(1)
	// Memory 1 connects to both lowHub (deg=2, peer 2) and highHub (deg=40, peers 100..138).
	observeAt(t, s, seq, 1000, withSubjects(told(1000, []string{"1"}), contracts.SubjectBinding{MemoryID: "1", SubjectIDs: []string{lowHub, highHub}}))
	seq++
	observeAt(t, s, seq, 1000, withSubjects(told(1000, []string{"2"}), contracts.SubjectBinding{MemoryID: "2", SubjectIDs: []string{lowHub}}))
	seq++
	for i := 100; i < 139; i++ {
		mem := fmt.Sprint(i)
		observeAt(t, s, seq, 1000, withSubjects(told(1000, []string{mem}), contracts.SubjectBinding{MemoryID: mem, SubjectIDs: []string{highHub}}))
		seq++
	}
	twoHop := nodeMap(spread(t, s, 1000, cue("1")))
	if twoHop["2"].Total <= twoHop["100"].Total || twoHop["100"].Total < 0.02 {
		t.Fatalf("2-hop IDF damping: low=%+v high=%+v", twoHop["2"], twoHop["100"])
	}
	oneHop := nodeMap(spread(t, s, 1000, cue(lowHub, highHub)))
	if oneHop["2"].Total <= oneHop["100"].Total {
		t.Fatalf("1-hop IDF damping: low=%+v high=%+v", oneHop["2"], oneHop["100"])
	}
}

func TestSubjectEdgesDoNotEvictNormalMemoryNeighbors(t *testing.T) {
	s := fixture(t, 64)
	seq := uint64(1)
	// Seed 1 -> bridge memory 2 (depth 1). Memory 2 has 8 normal memory neighbors (10..17, w=0.28)
	// and 8 subject hubs potentiated 4x (much stronger weight than 0.28).
	observeAt(t, s, seq, 1000, told(1000, []string{"1", "2"}))
	seq++
	for i := 10; i < 18; i++ {
		observeAt(t, s, seq, 1000, told(1000, []string{"2", fmt.Sprint(i)}))
		seq++
	}
	hubs := make([]string, 8)
	for i := 0; i < 8; i++ {
		hubs[i] = subjID(uint64(40 + i))
	}
	for round := 0; round < 4; round++ {
		obs := withSubjects(told(1000, []string{"2"}), contracts.SubjectBinding{MemoryID: "2", SubjectIDs: hubs})
		observeAt(t, s, seq, 1000, obs)
		seq++
	}
	got := nodeMap(spread(t, s, 1000, cue("1")))
	for i := 10; i < 18; i++ {
		if _, ok := got[fmt.Sprint(i)]; !ok {
			t.Fatalf("normal memory neighbor %d evicted by stronger subject edges", i)
		}
	}
	for _, hub := range hubs {
		if _, ok := got[hub]; !ok {
			t.Fatalf("subject hub %s missing from depth-2 spread", hub)
		}
	}
}

func decayPtr(mode string) *string { return &mode }

func linksWithDecay(t *testing.T, s *State, now uint64, decay *string, ids ...string) []setLink {
	t.Helper()
	body, err := s.Links("a", contracts.Links{MemoryIDs: ids, Decay: decay}, now, due())
	if err != nil {
		t.Fatal(err)
	}
	var result struct {
		Links []setLink `json:"links"`
	}
	if err := json.Unmarshal(body, &result); err != nil {
		t.Fatal(err)
	}
	return result.Links
}

func cueWithDecay(decay *string, ids ...string) contracts.Neighborhood {
	q := cue(ids...)
	q.Decay = decay
	return q
}

func TestDecayFlatAndDefaultAfter200Days(t *testing.T) {
	const dayUS = uint64(86_400_000_000)
	t0, at30d, at200d := uint64(1000), uint64(1000)+30*dayUS, uint64(1000)+200*dayUS
	s := fixture(t, 20)
	observeAt(t, s, 1, t0, told(t0, []string{"1", "2"}))
	observeAt(t, s, 2, t0, told(t0, []string{"3"}, "2"))
	observeAt(t, s, 3, t0, told(t0, []string{"1", "2"}))
	w12 := 0.28 + 0.2*(1-0.28)

	flatLinks := linksWithDecay(t, s, at200d, decayPtr(contracts.DecayFlat), "1", "2", "3")
	if len(flatLinks) != 2 || !near(flatLinks[0].Weight, w12) || !near(flatLinks[1].Weight, 0.28) {
		t.Fatalf("flat links at 200d: %+v", flatLinks)
	}
	flatNodes := nodeMap(spread(t, s, at200d, cueWithDecay(decayPtr(contracts.DecayFlat), "1")))
	if !near(flatNodes["1"].Strength, 1) || !near(flatNodes["2"].Total, w12) || !near(flatNodes["3"].Total, w12*0.28) || !near(flatNodes["3"].Path.Edge.Weight, 0.28) {
		t.Fatalf("flat neighborhood at 200d: %+v", flatNodes)
	}
	for _, mode := range []*string{nil, decayPtr(contracts.DecayDefault)} {
		halfLinks := linksWithDecay(t, s, at30d, mode, "1", "2", "3")
		if len(halfLinks) != 2 || !near(halfLinks[0].Weight, w12*0.5) || !near(halfLinks[1].Weight, 0.14) {
			t.Fatalf("30d half-life links (%v): %+v", mode, halfLinks)
		}
		halfNodes := nodeMap(spread(t, s, at30d, cueWithDecay(mode, "1")))
		if !near(halfNodes["1"].Strength, 0.5) || !near(halfNodes["2"].Total, w12*0.25) {
			t.Fatalf("30d half-life neighborhood (%v): %+v", mode, halfNodes)
		}
		agedLinks := linksWithDecay(t, s, at200d, mode, "1", "2", "3")
		if len(agedLinks) != 2 || !near(agedLinks[0].Weight, 0.1) || !near(agedLinks[1].Weight, 0.1) {
			t.Fatalf("200d decayed links (%v): %+v", mode, agedLinks)
		}
		agedNodes := nodeMap(spread(t, s, at200d, cueWithDecay(mode, "1")))
		if len(agedNodes) != 1 || !near(agedNodes["1"].Strength, 0.1) || !near(agedNodes["1"].Total, 0.1) {
			t.Fatalf("200d decayed neighborhood (%v): %+v", mode, agedNodes)
		}
	}
}

func TestDecayFlatReturnsStoredSubUnitTraceStrength(t *testing.T) {
	const dayUS = uint64(86_400_000_000)
	t0, at30d, at230d := uint64(1000), uint64(1000)+30*dayUS, uint64(1000)+230*dayUS
	s := fixture(t, 10)
	observeAt(t, s, 1, t0, told(t0, []string{"1"}))
	observeAt(t, s, 2, at30d, told(at30d, []string{"1"}))
	// Trace decays 1.0 -> 0.5 after 30d, then potentiates 0.5 + 0.2*(1 - 0.5) = 0.6.
	flat := nodeMap(spread(t, s, at230d, cueWithDecay(decayPtr(contracts.DecayFlat), "1")))
	if !near(flat["1"].Strength, 0.6) || !near(flat["1"].Total, 0.6) {
		t.Fatalf("flat sub-unit trace strength: %+v", flat["1"])
	}
}
