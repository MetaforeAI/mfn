package owner

import (
	"os"
	"sort"
	"strconv"
	"testing"
	"time"

	"github.com/mfn/layer3_alm/internal/v2/contracts"
)

// Observe latency while the pool grows: the link table is rebuilt in one step under the state
// mutex each time it doubles (independent QA, F10: QA_GROWTH=<experiences>).
func TestObserveLatencyAtTableGrowth(t *testing.T) {
	target, _ := strconv.Atoi(os.Getenv("QA_GROWTH"))
	if target == 0 {
		t.Skip("QA_GROWTH=<experiences>")
	}
	e := engine(t, configuration(t))
	largePool(t, e)
	var all []time.Duration
	for index := 0; index < target; index++ {
		started := time.Now()
		observe(t, e, full(index))
		elapsed := time.Since(started)
		all = append(all, elapsed)
		if elapsed > 200*time.Millisecond {
			t.Logf("slow observe #%d at %d links: %v", index, stats(t, e)["associations"], elapsed)
		}
	}
	sort.Slice(all, func(i, j int) bool { return all[i] < all[j] })
	t.Logf("%d observes: p50 %v p99 %v max %v; links %d", len(all), all[len(all)/2], all[len(all)*99/100], all[len(all)-1], stats(t, e)["associations"])
	hubReads(t, e, target)
}

func hubReads(t *testing.T, e *Engine, target int) {
	seeds := []contracts.Seed{}
	for index := 0; index < 32; index++ {
		seeds = append(seeds, contracts.Seed{MemoryID: strconv.Itoa(1003 + 4*index), Cue: 1}, contracts.Seed{MemoryID: strconv.Itoa(1000 + 4*index), Cue: 0.5})
	}
	started := time.Now()
	body, err := e.state.Neighborhood("a", contracts.Neighborhood{Seeds: seeds, MaxNodes: 256}, uint64(time.Now().UnixMicro()), due())
	t.Logf("a 64-seed neighborhood over %d links: %v (%d bytes, err %v)", stats(t, e)["associations"], time.Since(started), len(body), err)
	started = time.Now()
	nativeCommit(t, e.Execute(request(t, "memory.delete", "a", contracts.MemoryRef{MemoryID: "1003"}), time.Now().Add(120*time.Second)))
	t.Logf("memory.delete of a memory in its windows: %v", time.Since(started))
}
