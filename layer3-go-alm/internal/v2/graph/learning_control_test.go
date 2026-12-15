package graph

import (
	"encoding/json"
	"fmt"
	"math/rand"
	"reflect"
	"testing"

	"github.com/mfn/layer3_alm/internal/v2/storage"
)

type learningScore struct {
	Hits          int     `json:"hits"`
	Queries       int     `json:"queries"`
	TargetSupport float64 `json:"target_support"`
}

// These IDs declare planted labels before any graph output is read.
func learningIDs(seed, pair int) (string, string) {
	return fmt.Sprint(seed*100 + pair + 1), fmt.Sprint(seed*100 + pair + 51)
}

func learnControl(t *testing.T, seed, mode int) (*State, *State) {
	s, replayed := fixture(t, 8), fixture(t, 8)
	sequence := uint64(1)
	rng := rand.New(rand.NewSource(int64(seed * 7919)))
	for round := 0; round < 12; round++ {
		order := []int{0, 1, 2, 3}
		if mode == 2 {
			rng.Shuffle(len(order), func(i, j int) { order[i], order[j] = order[j], order[i] })
		}
		sequence = learnRound(t, s, replayed, seed, mode, order, sequence)
	}
	return s, replayed
}

func learnRound(t *testing.T, s, replayed *State, seed, mode int, order []int, sequence uint64) uint64 {
	for pair := 0; pair < 4; pair++ {
		source, _ := learningIDs(seed, pair)
		_, target := learningIDs(seed, order[pair])
		groups := [][]string{{source, target}}
		if mode == 1 {
			groups = [][]string{{source}, {target}}
		}
		sequence = learnGroups(t, s, replayed, groups, sequence)
	}
	return sequence
}

func learnGroups(t *testing.T, s, replayed *State, groups [][]string, sequence uint64) uint64 {
	for _, group := range groups {
		_, prepared := observeAt(t, s, sequence, 1000, experience(1000, group))
		origin := identity(sequence)
		event := storage.Event{Receipt: storage.Receipt{StoreGeneration: origin.StoreGeneration,
			WriterEpoch: origin.WriterEpoch, Sequence: sequence, OperationID: origin.OperationID}, Payload: prepared.Payload}
		if err := replayed.Replay(event); err != nil {
			t.Fatal(err)
		}
		sequence++
	}
	return sequence
}

func evaluateControl(t *testing.T, s, replayed *State, seed int) learningScore {
	pool, _ := s.pools.Get("a")
	before := collect(pool)
	score := learningScore{}
	for pair := 0; pair < 4; pair++ {
		source, target := learningIDs(seed, pair)
		q := cue(source)
		q.MaxNodes = 1
		result := spread(t, s, 1000, q)
		if !reflect.DeepEqual(result, spread(t, s, 1000, q)) || !reflect.DeepEqual(result, spread(t, replayed, 1000, q)) {
			t.Fatal("read/replay changed the answer")
		}
		score.Queries++
		for _, node := range result.Nodes {
			if node.MemoryID == target {
				score.Hits++
				score.TargetSupport += node.Support
			}
		}
	}
	unknown := spread(t, s, 1000, cue("9999999"))
	if len(unknown.Nodes) != 0 {
		t.Fatal("unknown identity invented evidence")
	}
	validState(t, s)
	if !reflect.DeepEqual(before, collect(pool)) {
		t.Fatal("query mutated canonical nodes/links")
	}
	return score
}

func TestLearningControlAssociations(t *testing.T) {
	wins := 0
	for seed := 1; seed <= 12; seed++ {
		scores := [3]learningScore{}
		for mode := 0; mode < 3; mode++ {
			s, replayed := learnControl(t, seed, mode)
			scores[mode] = evaluateControl(t, s, replayed, seed)
		}
		if scores[0].Hits > scores[1].Hits && scores[0].Hits > scores[2].Hits {
			wins++
		}
		report, err := json.Marshal(map[string]any{"layer": "l3", "seed": seed, "qualified": false,
			"trained": scores[0], "unassociated": scores[1], "shuffled": scores[2], "scope": "known identities; absolute-effect replay"})
		if err != nil {
			t.Fatal(err)
		}
		fmt.Printf("MFN_LEARNING %s\n", report)
		if scores[0].Hits != 4 {
			t.Errorf("seed%d lost a planted association: %+v", seed, scores[0])
		}
	}
	if wins < 10 {
		t.Fatalf("fewer than10/12 paired scene wins: %d", wins)
	}
}
