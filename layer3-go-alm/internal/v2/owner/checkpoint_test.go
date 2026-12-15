package owner

import (
	"strconv"
	"testing"
	"time"

	"github.com/mfn/layer3_alm/internal/v2/contracts"
)

// full is an experience at its bounds: 4 arrived memories whose previous are the last
// memories of the three experiences before it: 4 traces and 6 + 12 pairs, 22 links (the
// first three experiences: fewer).
func full(index int) contracts.Observe {
	arrived := []string{}
	for offset := 0; offset < contracts.MaxArrived; offset++ {
		arrived = append(arrived, strconv.Itoa(1000+contracts.MaxArrived*index+offset))
	}
	previous := []string{}
	for before := max(0, index-contracts.MaxPrevious); before < index; before++ {
		previous = append(previous, strconv.Itoa(1000+contracts.MaxArrived*before+contracts.MaxArrived-1))
	}
	return told(arrived, previous...)
}

// perRound experiences of 22 links write as many rows as 100 of the earlier 170.
const perRound = 800

// A checkpoint of many links (each one a row) finishes within the scheduler's 5 s deadline
// (stretched under the race detector), three times: each also copies every row before it.
func TestCheckpointOfManyLinksFinishesWithinTheScheduledDeadline(t *testing.T) {
	config := configuration(t)
	e := engine(t, config)
	r := request(t, "pool.put", "a", map[string]any{"capacity": 16384, "vector_space": contracts.VectorSpace{ID: "test", Dimensions: 2, Mode: "caller"}})
	nativeCommit(t, e.Execute(r, due()))
	for round := 0; round < 3; round++ {
		for index := 0; index < perRound; index++ {
			observe(t, e, full(perRound*round+index))
		}
		started := time.Now()
		if _, err := e.snapshotForTest(started.Add(checkpointBudgetScale * 5 * time.Second)); err != nil {
			t.Fatalf("round %d: checkpoint of %d links failed after %v: %v", round, stats(t, e)["associations"], time.Since(started), err)
		}
		t.Logf("round %d: %d links checkpointed in %v", round, stats(t, e)["associations"], time.Since(started))
	}
}
