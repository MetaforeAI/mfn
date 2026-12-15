package graph

import (
	"encoding/json"
	"fmt"
	"testing"
)

// The target is ninth at every seed, but its summed direct support is best.
// Exercise the real graph transaction/read, not a Python copy of the algorithm.
func consensusFixture(t *testing.T, seeds []int) *State {
	t.Helper()
	s := fixture(t, 100)
	sequence := uint64(1)
	for _, seed := range seeds {
		for offset := 0; offset < 8; offset++ {
			pair := []string{fmt.Sprint(seed), fmt.Sprint(100 + seed*10 + offset)}
			observeAt(t, s, sequence, 1000, experience(1000, pair))
			observeAt(t, s, sequence+1, 1000, experience(1000, pair))
			sequence += 2
		}
		observeAt(t, s, sequence, 1000, experience(1000, []string{fmt.Sprint(seed), "999"}))
		sequence++
	}
	return s
}

func TestQualifiedAuditNinthPerSeedConsensus(t *testing.T) {
	s := consensusFixture(t, []int{1, 2, 3})
	result := spread(t, s, 1000, cue("1", "2", "3"))
	support := 0.0
	for _, node := range result.Nodes {
		if node.MemoryID == "999" {
			support = node.Support
		}
	}
	passed := near(support, 3*.28)
	report, err := json.Marshal(map[string]any{"case": "l3-ninth-consensus",
		"actual": support, "expected": 3 * .28, "passed": passed})
	if err != nil {
		t.Fatal(err)
	}
	fmt.Printf("MFN_AUDIT %s\n", report)
	if !passed {
		t.Fatal("approved-plan counterexample: select only after summing all direct support")
	}
}

func TestDirectConsensusSelectedBeforeNodeBudget(t *testing.T) {
	for _, seeds := range [][]int{{1, 2, 3}, {3, 2, 1}} {
		s := consensusFixture(t, seeds)
		q := cue("3", "1", "2")
		q.MaxNodes = 1
		result := spread(t, s, 1000, q)
		found := false
		for _, node := range result.Nodes {
			if node.MemoryID == "999" {
				found = near(node.Support, 3*.28)
			}
		}
		if !found || !result.Truncated || len(result.Nodes) != 4 {
			t.Fatalf("direct selection/budget: %+v", result)
		}
	}
}
