package owner

import (
	"math/rand"
	"os"
	"path/filepath"
	"strconv"
	"testing"
	"time"

	"github.com/mfn/layer3_alm/internal/v2/graph"
	"github.com/mfn/layer3_alm/internal/v2/storage"
)

// A SIGKILL at a random moment of a workload that merges, seals and pins constantly leaves a
// store that opens and holds every acknowledged operation exactly once, plus at most the one in
// flight (independent QA kill loop: QA_KILLS=<count>; QA_CONTROL=1 makes the model lose an
// operation, which must fail).
func TestAKillAtAnyMomentKeepsEveryAcknowledgedOperation(t *testing.T) {
	cycles, _ := strconv.Atoi(os.Getenv("QA_KILLS"))
	if cycles == 0 {
		t.Skip("QA_KILLS=<count>")
	}
	dir := t.TempDir()
	os.Chmod(dir, 0700)
	t0 := uint64(time.Now().UnixMicro()) - 3_600_000_000
	config := storage.Defaults(filepath.Join(dir, "layer3"), dir)
	model, applied := newQAModel(), 0
	rnd := rand.New(rand.NewSource(time.Now().UnixNano()))
	orphaned := 0
	for cycle := 0; cycle < cycles; cycle++ {
		acked := runChild(t, dir, applied, t0, rnd)
		for n := applied; n <= acked; n++ {
			if os.Getenv("QA_CONTROL") == "" || n != 17 {
				model.apply(qaScript(n))
			}
		}
		model, applied = recovered(t, config, model, acked+1, t0, cycle)
		if len(orphans(t, config.Directory)) != 0 {
			orphaned++
		}
	}
	t.Logf("%d cycles, %d operations; reopened stores holding an unnamed candidate or temporary file: %d", cycles, applied, orphaned)
}

// recovered opens the killed store and checks it holds the model, or the model plus the one
// operation in flight; it returns the model and operation count that matched.
func recovered(t *testing.T, config storage.Config, model *qaModel, applied int, t0 uint64, cycle int) (*qaModel, int) {
	t.Helper()
	e, err := assemble(config, graph.CanonicalBytes, graph.DefaultConfig())
	if err != nil {
		t.Fatalf("cycle %d: the store killed after op %d does not open: %v", cycle, applied-1, err)
	}
	close(e.done)
	defer func() {
		if err := e.Close(due()); err != nil {
			t.Fatalf("cycle %d: clean close after recovery: %v", cycle, err)
		}
	}()
	store := qaRead(t, e, t0)
	next := model.clone()
	next.apply(qaScript(applied))
	switch {
	case store.differs(model) == "":
		return model, applied
	case store.differs(next) == "":
		return next, applied + 1
	}
	t.Fatalf("cycle %d: the store matches neither %d nor %d applied: %s | %s", cycle, applied, applied+1, store.differs(model), store.differs(next))
	return nil, 0
}
