package index

import (
	"os"
	"strconv"
	"testing"
	"time"
)

// filled is a table of live items k0..k(live-1), written in batches.
func filled(t *testing.T, live int) *Table[int] {
	t.Helper()
	table := New[int]()
	writes := make([]Pair[int], 0, 1000)
	for index := 0; index < live; index++ {
		writes = append(writes, Pair[int]{Key: "k" + strconv.Itoa(index), Value: index})
		if len(writes) == cap(writes) || index == live-1 {
			plan, err := Prepare(table, writes, nil, due())
			if err != nil {
				t.Fatal(err)
			}
			table = plan.Apply()
			writes = writes[:0]
		}
	}
	return table
}

// churn deletes the oldest item and inserts a new one, pairs times: the item count is constant.
func churn(t *testing.T, table *Table[int], live, first, pairs int) *Table[int] {
	t.Helper()
	for step := 0; step < pairs; step++ {
		oldest, next := first+step, first+step+live
		plan, err := Prepare(table, []Pair[int]{{Key: "k" + strconv.Itoa(next), Value: next}}, []string{"k" + strconv.Itoa(oldest)}, due())
		if err != nil {
			t.Fatal(err)
		}
		table = plan.Apply()
	}
	return table
}

func neverUsed(table *Table[int]) int {
	empty := 0
	for _, s := range table.slots {
		if s.state == 0 {
			empty++
		}
	}
	return empty
}

// Delete-and-insert churn at a constant item count keeps a quarter of the slots never used,
// so a lookup of an absent key ends within a bounded probe (independent QA, F2: tombstones
// used to consume every never-used slot).
func TestChurnAtConstantSizeKeepsAQuarterOfTheSlotsEmpty(t *testing.T) {
	const live = 10_000
	table := filled(t, live)
	for round := 1; round <= 10; round++ {
		table = churn(t, table, live, (round-1)*30_000, 30_000)
		if table.Len() != live {
			t.Fatalf("churn changed the item count: %d", table.Len())
		}
		if empty := neverUsed(table); empty < len(table.slots)/4 {
			t.Fatalf("after %d delete+insert pairs at %d items: %d of %d slots never used", round*30_000, live, empty, len(table.slots))
		}
	}
}

// The reviewer's timing at 100,000 items and 1.8M pairs (90 s): QA_CHURN=1.
func TestChurnAtConstantSizeKeepsAMissFast(t *testing.T) {
	if os.Getenv("QA_CHURN") == "" {
		t.Skip("slow: QA_CHURN=1")
	}
	const live = 100_000
	table := filled(t, live)
	miss := func() time.Duration {
		started := time.Now()
		for index := 0; index < 200; index++ {
			table.Get("absent-" + strconv.Itoa(index))
		}
		return time.Since(started) / 200
	}
	first := miss()
	for round := 0; round < 6; round++ {
		table = churn(t, table, live, round*300_000, 300_000)
		t.Logf("after %d pairs: miss %v, never-used %d of %d", (round+1)*300_000, miss(), neverUsed(table), len(table.slots))
	}
	if last := miss(); last > 20*first+50*time.Microsecond {
		t.Fatalf("a lookup of an absent key went from %v to %v with the item count unchanged", first, last)
	}
}
