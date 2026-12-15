package protocol

import (
	"reflect"
	"strconv"
	"testing"

	"github.com/mfn/layer3_alm/internal/v2/contracts"
)

func TestNowUSWireDecodeForNeighborhoodAndLinks(t *testing.T) {
	req, err := graphRequest(t, "internal.graph.neighborhood", `{"seeds":[{"memory_id":"1","cue":0.5}],"now_us":1683504000000000}`)
	if err != nil {
		t.Fatalf("neighborhood now_us refused: %v", err)
	}
	n := req.Action.(contracts.Neighborhood)
	if n.NowUS == nil || *n.NowUS != 1683504000000000 {
		t.Fatalf("neighborhood now_us: %+v", n)
	}
	req, err = graphRequest(t, "internal.graph.links", `{"memory_ids":["1","2"],"now_us":1683504000000000}`)
	if err != nil {
		t.Fatalf("links now_us refused: %v", err)
	}
	l := req.Action.(contracts.Links)
	if l.NowUS == nil || *l.NowUS != 1683504000000000 {
		t.Fatalf("links now_us: %+v", l)
	}
	bad := [][2]string{
		{"internal.graph.neighborhood", `{"seeds":[{"memory_id":"1","cue":0.5}],"now_us":0}`},
		{"internal.graph.neighborhood", `{"seeds":[{"memory_id":"1","cue":0.5}],"now_us":-1}`},
		{"internal.graph.neighborhood", `{"seeds":[{"memory_id":"1","cue":0.5}],"now_us":"100"}`},
		{"internal.graph.links", `{"memory_ids":["1","2"],"now_us":0}`},
		{"internal.graph.links", `{"memory_ids":["1","2"],"now_us":-1}`},
		{"internal.graph.links", `{"memory_ids":["1","2"],"now_us":"100"}`},
	}
	for _, item := range bad {
		if _, err := graphRequest(t, item[0], item[1]); err == nil {
			t.Fatalf("%s accepted %s", item[0], item[1])
		}
	}
}

func TestDecayWireDecodeForNeighborhoodAndLinks(t *testing.T) {
	for _, mode := range []string{contracts.DecayDefault, contracts.DecayFlat} {
		req, err := graphRequest(t, "internal.graph.neighborhood", `{"seeds":[{"memory_id":"1","cue":0.5}],"decay":"`+mode+`"}`)
		if err != nil || req.Action.(contracts.Neighborhood).Decay == nil || *req.Action.(contracts.Neighborhood).Decay != mode {
			t.Fatalf("neighborhood decay=%s: %+v (%v)", mode, req.Action, err)
		}
		req, err = graphRequest(t, "internal.graph.links", `{"memory_ids":["1","2"],"decay":"`+mode+`"}`)
		if err != nil || req.Action.(contracts.Links).Decay == nil || *req.Action.(contracts.Links).Decay != mode {
			t.Fatalf("links decay=%s: %+v (%v)", mode, req.Action, err)
		}
	}
	req, err := graphRequest(t, "internal.graph.neighborhood", `{"seeds":[{"memory_id":"1","cue":0.5}],"decay":null}`)
	if err != nil || req.Action.(contracts.Neighborhood).Decay != nil {
		t.Fatalf("neighborhood decay=null should match now_us pointer convention: %+v (%v)", req.Action, err)
	}
	req, err = graphRequest(t, "internal.graph.links", `{"memory_ids":["1","2"],"decay":null}`)
	if err != nil || req.Action.(contracts.Links).Decay != nil {
		t.Fatalf("links decay=null should match now_us pointer convention: %+v (%v)", req.Action, err)
	}
	for _, raw := range []string{`""`, `"none"`, `"FLAT"`, `"Default"`, `123`, `true`, `[]`, `{}`} {
		for _, op := range [][2]string{
			{"internal.graph.neighborhood", `{"seeds":[{"memory_id":"1","cue":0.5}],"decay":` + raw + `}`},
			{"internal.graph.links", `{"memory_ids":["1","2"],"decay":` + raw + `}`},
		} {
			_, err := graphRequest(t, op[0], op[1])
			wire, ok := err.(*WireError)
			if !ok || wire.Code != "invalid_request" || wire.Retryable {
				t.Fatalf("%s accepted or misreported decay %s: %v", op[0], raw, err)
			}
		}
	}
}

func TestObserveSubjectsWireDecodeAndIntentHash(t *testing.T) {
	s0 := strconv.FormatUint(contracts.SubjectIDBase, 10)
	s1 := strconv.FormatUint(contracts.SubjectIDBase+7, 10)
	payload := replace(t, "subjects", `[{"memory_id":"41","subject_ids":["`+s0+`","`+s1+`"]},{"memory_id":"42","subject_ids":["`+s0+`"]}]`)
	req, err := graphRequest(t, "internal.experience.observe", payload)
	if err != nil {
		t.Fatalf("observe with subjects refused: %v", err)
	}
	obs := req.Action.(contracts.Observe)
	want := []contracts.SubjectBinding{
		{MemoryID: "41", SubjectIDs: []string{s0, s1}},
		{MemoryID: "42", SubjectIDs: []string{s0}},
	}
	if !reflect.DeepEqual(obs.Subjects, want) {
		t.Fatalf("subjects: %+v", obs.Subjects)
	}
	hWith, err := req.IntentHash()
	if err != nil {
		t.Fatal(err)
	}
	baseReq, err := graphRequest(t, "internal.experience.observe", observeExample)
	if err != nil {
		t.Fatal(err)
	}
	hWithout, err := baseReq.IntentHash()
	if err != nil || hWith == hWithout {
		t.Fatalf("intent hash must distinguish subjects: err=%v", err)
	}
	badSubjects := []string{
		`null`,
		`[{"memory_id":"41","subject_ids":null}]`,
		`[{"memory_id":"41"}]`,
		`[{"memory_id":"41","subject_ids":["` + s0 + `"],"extra":1}]`,
		`[{"memory_id":"99","subject_ids":["` + s0 + `"]}]`,
		`[{"memory_id":"41","subject_ids":["42"]}]`,
	}
	for _, raw := range badSubjects {
		if _, err := graphRequest(t, "internal.experience.observe", replace(t, "subjects", raw)); err == nil {
			t.Fatalf("observe accepted invalid subjects %s", raw)
		}
	}
}
