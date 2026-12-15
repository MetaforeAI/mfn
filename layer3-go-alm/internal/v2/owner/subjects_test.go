package owner

import (
	"encoding/json"
	"math"
	"reflect"
	"strconv"
	"testing"

	"github.com/mfn/layer3_alm/internal/v2/contracts"
)

const historical2023US = uint64(1_683_504_000_000_000)

func subjectID(offset uint64) string { return strconv.FormatUint(contracts.SubjectIDBase+offset, 10) }

func executeLinks(t *testing.T, e *Engine, payload map[string]any) []struct {
	From   string  `json:"from"`
	To     string  `json:"to"`
	Weight float64 `json:"weight"`
} {
	t.Helper()
	resp := e.Execute(request(t, "internal.graph.links", "a", payload), due())
	var out struct {
		Links []struct {
			From   string  `json:"from"`
			To     string  `json:"to"`
			Weight float64 `json:"weight"`
		} `json:"links"`
	}
	if resp.Status != "ok" || json.Unmarshal(resp.Result, &out) != nil {
		t.Fatalf("links response: %+v", resp)
	}
	return out.Links
}

func executeNeighborhood(t *testing.T, e *Engine, payload map[string]any) map[string]float64 {
	t.Helper()
	resp := e.Execute(request(t, "internal.graph.neighborhood", "a", payload), due())
	var out struct {
		Nodes []struct {
			MemoryID string  `json:"memory_id"`
			Total    float64 `json:"total"`
		} `json:"nodes"`
	}
	if resp.Status != "ok" || json.Unmarshal(resp.Result, &out) != nil {
		t.Fatalf("neighborhood response: %+v", resp)
	}
	totals := make(map[string]float64, len(out.Nodes))
	for _, node := range out.Nodes {
		totals[node.MemoryID] = node.Total
	}
	return totals
}

func TestNowUSOverridesWallClockThroughOwnerDispatch(t *testing.T) {
	e := engine(t, configuration(t))
	create(t, e)
	t1 := contracts.Observe{OccurredAtUS: historical2023US, Session: contracts.Session{Kind: "chat", ID: "s1"},
		Arrived: []string{"1", "2"}, Previous: []string{}, Fired: []contracts.Fired{}}
	t2 := contracts.Observe{OccurredAtUS: historical2023US, Session: contracts.Session{Kind: "chat", ID: "s1"},
		Arrived: []string{"3"}, Previous: []string{"2"}, Fired: []contracts.Fired{}}
	observe(t, e, t1)
	observe(t, e, t2)

	linksAt2023 := executeLinks(t, e, map[string]any{"memory_ids": []string{"1", "2", "3"}, "now_us": historical2023US})
	linksAtWall := executeLinks(t, e, map[string]any{"memory_ids": []string{"1", "2", "3"}})
	if len(linksAt2023) != 2 || math.Abs(linksAt2023[0].Weight-0.28) > 1e-12 {
		t.Fatalf("links at 2023 now_us: %+v", linksAt2023)
	}
	if len(linksAtWall) != 2 || math.Abs(linksAtWall[0].Weight-0.1) > 1e-12 {
		t.Fatalf("links at wall clock should decay to floor: %+v", linksAtWall)
	}
	seeds := []map[string]any{{"memory_id": "1", "cue": 1.0}}
	near2023 := executeNeighborhood(t, e, map[string]any{"seeds": seeds, "now_us": historical2023US})
	nearWall := executeNeighborhood(t, e, map[string]any{"seeds": seeds})
	if _, ok := near2023["3"]; !ok || math.Abs(near2023["2"]-0.28) > 1e-12 {
		t.Fatalf("neighborhood at 2023 now_us: %+v", near2023)
	}
	if _, ok := nearWall["3"]; ok || len(nearWall) != 1 || math.Abs(nearWall["1"]-0.1) > 1e-12 {
		t.Fatalf("neighborhood at wall clock should decay to floor: %+v", nearWall)
	}
}

func TestSubjectHubsSurviveWALAndCheckpointRecovery(t *testing.T) {
	config := configuration(t)
	e := engine(t, config)
	create(t, e)
	s0, s1 := subjectID(0), subjectID(1)
	first := told([]string{"1", "2"})
	first.Subjects = []contracts.SubjectBinding{
		{MemoryID: "1", SubjectIDs: []string{s0, s1}},
		{MemoryID: "2", SubjectIDs: []string{s0}},
	}
	second := told([]string{"3"})
	second.Subjects = []contracts.SubjectBinding{{MemoryID: "3", SubjectIDs: []string{s0}}}
	observe(t, e, first)
	retryReq := request(t, "internal.experience.observe", "a", second)
	firstReceipt := nativeCommit(t, e.Execute(retryReq, due()))

	now := second.OccurredAtUS
	ids := []string{"1", "2", "3", s0, s1}
	wantMap, wantStats := mapping(t, e, now, ids), stats(t, e)
	if wantStats["nodes"] != 5 || wantStats["associations"] != 5+5 {
		t.Fatalf("unexpected subject stats: %v", wantStats)
	}
	for _, checkpoint := range []bool{false, true} {
		if checkpoint {
			if _, err := e.snapshotForTest(due()); err != nil {
				t.Fatal(err)
			}
		}
		if err := e.Close(due()); err != nil {
			t.Fatal(err)
		}
		e = engine(t, config)
		if !reflect.DeepEqual(mapping(t, e, now, ids), wantMap) || !reflect.DeepEqual(stats(t, e), wantStats) {
			t.Fatalf("recovery mismatch (checkpoint=%v)", checkpoint)
		}
		if nativeCommit(t, e.Execute(retryReq, due())) != firstReceipt {
			t.Fatalf("retry receipt changed (checkpoint=%v)", checkpoint)
		}
	}
	bridged := executeNeighborhood(t, e, map[string]any{"seeds": []map[string]any{{"memory_id": "1", "cue": 0.6}}, "now_us": now})
	if _, ok := bridged["3"]; !ok {
		t.Fatalf("2-hop subject bridge lost after checkpoint recovery: %+v", bridged)
	}
}

func TestDecayFlatThroughOwnerDispatch(t *testing.T) {
	const dayUS = uint64(86_400_000_000)
	e := engine(t, configuration(t))
	create(t, e)
	observe(t, e, contracts.Observe{OccurredAtUS: historical2023US, Session: contracts.Session{Kind: "chat", ID: "s1"},
		Arrived: []string{"1", "2"}, Previous: []string{}, Fired: []contracts.Fired{}})
	observe(t, e, contracts.Observe{OccurredAtUS: historical2023US, Session: contracts.Session{Kind: "chat", ID: "s1"},
		Arrived: []string{"3"}, Previous: []string{"2"}, Fired: []contracts.Fired{}})

	after200d := historical2023US + 200*dayUS
	flatLinks := executeLinks(t, e, map[string]any{"memory_ids": []string{"1", "2", "3"}, "now_us": after200d, "decay": "flat"})
	defLinks := executeLinks(t, e, map[string]any{"memory_ids": []string{"1", "2", "3"}, "now_us": after200d, "decay": "default"})
	if len(flatLinks) != 2 || math.Abs(flatLinks[0].Weight-0.28) > 1e-12 || math.Abs(flatLinks[1].Weight-0.28) > 1e-12 {
		t.Fatalf("flat links at +200d: %+v", flatLinks)
	}
	if len(defLinks) != 2 || math.Abs(defLinks[0].Weight-0.1) > 1e-12 {
		t.Fatalf("default links at +200d: %+v", defLinks)
	}
	seeds := []map[string]any{{"memory_id": "1", "cue": 1.0}}
	flatNear := executeNeighborhood(t, e, map[string]any{"seeds": seeds, "now_us": after200d, "decay": "flat"})
	defNear := executeNeighborhood(t, e, map[string]any{"seeds": seeds, "now_us": after200d, "decay": "default"})
	if math.Abs(flatNear["2"]-0.28) > 1e-12 || math.Abs(flatNear["3"]-0.28*0.28) > 1e-12 {
		t.Fatalf("flat neighborhood at +200d: %+v", flatNear)
	}
	if _, ok := defNear["3"]; ok || len(defNear) != 1 || math.Abs(defNear["1"]-0.1) > 1e-12 {
		t.Fatalf("default neighborhood at +200d: %+v", defNear)
	}
}
