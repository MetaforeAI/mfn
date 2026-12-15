package graph

import (
	"encoding/json"
	"errors"
	"reflect"
	"strconv"
	"testing"

	"github.com/mfn/layer3_alm/internal/v2/contracts"
	"github.com/mfn/layer3_alm/internal/v2/fault"
)

// linkSetFixture: 3 followed 2 (.28), then 1 and 2 arrived together (.28), 4 alone; 100, 9
// and 10 arrived together (numeric order differs from text order).
func linkSetFixture(t *testing.T) *State {
	s := chainFixture(t)
	observeAt(t, s, 5, 1000, experience(1000, []string{"100", "9", "10"}))
	return s
}

func linksAmong(t *testing.T, s *State, now uint64, ids ...string) []setLink {
	t.Helper()
	body, err := s.Links("a", contracts.Links{MemoryIDs: ids}, now, due())
	if err != nil {
		t.Fatal(err)
	}
	var result struct {
		Links []setLink `json:"links"`
	}
	if err := json.Unmarshal(body, &result); err != nil || result.Links == nil {
		t.Fatalf("links answer %s: %v", body, err)
	}
	return result.Links
}

func TestLinksAnswerArrivedTogetherAndWithThePreviousTurnOnly(t *testing.T) {
	links := linksAmong(t, linkSetFixture(t), 1000, "3", "4", "1", "99", "2")
	if len(links) != 2 || links[0].From != "1" || links[0].To != "2" || !near(links[0].Weight, .28) ||
		links[1].From != "2" || links[1].To != "3" || !near(links[1].Weight, .28) {
		t.Fatalf("links among 1..4 and 99: %+v", links)
	}
}

func TestLinksOfPairsNeverLinkedAndOfUnknownIdsAreEmpty(t *testing.T) {
	s := linkSetFixture(t)
	if links := linksAmong(t, s, 1000, "1", "3", "4"); len(links) != 0 {
		t.Fatalf("pairs never linked answered %+v", links)
	}
	if links := linksAmong(t, s, 1000, "98", "99"); len(links) != 0 {
		t.Fatalf("unknown ids answered %+v", links)
	}
}

func TestLinksAreOrderedNumericallyFromBelowTo(t *testing.T) {
	links := linksAmong(t, linkSetFixture(t), 1000, "100", "10", "9", "2", "1")
	expected := []setLink{{"1", "2", .28}, {"9", "10", .28}, {"9", "100", .28}, {"10", "100", .28}}
	if len(links) != len(expected) {
		t.Fatalf("order: %+v", links)
	}
	for index, link := range links {
		if link.From != expected[index].From || link.To != expected[index].To || !near(link.Weight, expected[index].Weight) {
			t.Fatalf("order: %+v", links)
		}
	}
}

// edgeWeights reads, from the neighborhood's wire answer, each path edge's decayed weight.
func edgeWeights(t *testing.T, s *State, now uint64, seed string) map[string]float64 {
	t.Helper()
	q := contracts.DefaultNeighborhood()
	q.Seeds = []contracts.Seed{{MemoryID: seed, Cue: 1}}
	body, err := s.Neighborhood("a", q, now, due())
	if err != nil {
		t.Fatal(err)
	}
	var answer struct {
		Nodes []struct {
			Path *struct {
				Edge struct {
					LinkID string  `json:"link_id"`
					Weight float64 `json:"weight"`
				} `json:"edge"`
			} `json:"path"`
		} `json:"nodes"`
	}
	if err := json.Unmarshal(body, &answer); err != nil {
		t.Fatal(err)
	}
	weights := map[string]float64{}
	for _, node := range answer.Nodes {
		if node.Path != nil {
			weights[node.Path.Edge.LinkID] = node.Path.Edge.Weight
		}
	}
	return weights
}

func TestLinksWeightIsDecayedExactlyAsTheNeighborhoodReadsIt(t *testing.T) {
	s := linkSetFixture(t)
	later := uint64(1000 + halfLifeUS/3)
	spread := edgeWeights(t, s, later, "2")
	links := linksAmong(t, s, later, "1", "2", "3")
	if len(links) != 2 || len(spread) != 2 {
		t.Fatalf("links %+v, spread edges %v", links, spread)
	}
	for _, link := range links {
		weight, ok := spread[link.From+":"+link.To]
		if !ok || weight != link.Weight || near(link.Weight, .28) {
			t.Fatalf("link %+v, neighborhood edge %v %v", link, weight, ok)
		}
	}
}

// heldLinks copies every link and node a pool keeps, and the charged bytes.
func heldLinks(t *testing.T, s *State) (map[string]Link, map[string]bool, uint64) {
	t.Helper()
	p, ok := s.pools.Get("a")
	if !ok {
		t.Fatal("pool a missing")
	}
	links, nodes := map[string]Link{}, map[string]bool{}
	for key, l := range p.links.All() {
		links[key] = l
	}
	for key := range p.nodes.All() {
		nodes[key] = true
	}
	return links, nodes, s.used
}

func TestLinksWritesAndPotentiatesNothing(t *testing.T) {
	s := linkSetFixture(t)
	links, nodes, used := heldLinks(t, s)
	linksAmong(t, s, 1000+halfLifeUS, "1", "2", "3", "77")
	afterLinks, afterNodes, afterUsed := heldLinks(t, s)
	if !reflect.DeepEqual(links, afterLinks) || !reflect.DeepEqual(nodes, afterNodes) || used != afterUsed {
		t.Fatal("the read changed what layer 3 keeps")
	}
	if _, kept := afterNodes["77"]; kept {
		t.Fatal("the read started keeping an unknown id")
	}
	validState(t, s)
}

func TestLinksOfAnAbsentPoolIsNotFound(t *testing.T) {
	s := linkSetFixture(t)
	if _, err := s.Links("missing", contracts.Links{MemoryIDs: []string{"1", "2"}}, 1000, due()); !errors.Is(err, fault.NotFound) {
		t.Fatal("an absent pool answered")
	}
}

func TestLinksAcceptsThirtyTwoIDsInOneCall(t *testing.T) {
	s := fixture(t, 64)
	ids := make([]string, 0, contracts.MaxLinkSet)
	for index := 1; index <= contracts.MaxLinkSet; index++ {
		ids = append(ids, strconv.Itoa(index))
	}
	for start := 0; start < len(ids); start += 4 {
		observeAt(t, s, uint64(start/4+1), 1000, experience(1000, ids[start:start+4]))
	}
	q := contracts.Links{MemoryIDs: ids}
	if err := q.Validate(); err != nil {
		t.Fatalf("32 ids failed validation: %v", err)
	}
	links := linksAmong(t, s, 1000, ids...)
	// 8 disjoint groups of 4 => 8 * C(4,2) = 48 together links, ordered numerically.
	if len(links) != 48 || links[0].From != "1" || links[0].To != "2" || links[47].From != "31" || links[47].To != "32" {
		t.Fatalf("32-id links: len=%d first=%+v last=%+v", len(links), links[0], links[len(links)-1])
	}
}
