package owner

import (
	"fmt"
	"os"
	"strconv"
	"testing"

	"github.com/mfn/layer3_alm/internal/v2/graph"
	"github.com/mfn/layer3_alm/internal/v2/storage"
)

func mustSize(path string) int64 {
	info, err := os.Stat(path)
	if err != nil {
		return -1
	}
	return info.Size()
}

// reopens: a copy of the store as it is on disk now opens and closes cleanly.
func reopens(t *testing.T, config storage.Config, seals int) {
	t.Helper()
	copied := copyStore(t, config, everything)
	reopened, err := assemble(copied, graph.CanonicalBytes, graph.DefaultConfig())
	if err != nil {
		m := manifestOf(t, config.Directory)
		t.Fatalf("after %d admin.snapshot calls (%d sealed segments, %d byte manifest) the store does not open: %v", seals, len(m.Body.SealedSegments), mustSize(config.Directory+"/manifest.v2.json"), err)
	}
	close(reopened.done)
	if err := reopened.Close(due()); err != nil {
		t.Fatal(err)
	}
}

// A quiet pool sealed by thousands of admin.snapshot calls (and pins), each after one new
// experience, still opens (independent QA, F1: after about 1,680 the manifest its own reader
// refuses was published, and the store never opened again). QA_SEAL_LIMIT=1: 2,400 seals.
func TestAStoreSealedThousandsOfTimesReopens(t *testing.T) {
	if os.Getenv("QA_SEAL_LIMIT") == "" {
		t.Skip("slow: QA_SEAL_LIMIT=1")
	}
	config := configuration(t)
	e := engine(t, config)
	largePool(t, e)
	fill(t, e, 0, 5)
	admin(t, e, "admin.snapshot", map[string]any{})
	for seal := 1; seal <= 2400; seal++ {
		sealAndPin(t, e, config, seal)
		if seal%50 == 0 {
			reopens(t, config, seal)
		}
	}
}

// sealAndPin observes one new memory, then admin.snapshot, and every tenth time a pin and its
// release; the manifest never holds more than storage.MaxSealedSegments sealed segments.
func sealAndPin(t *testing.T, e *Engine, config storage.Config, seal int) {
	t.Helper()
	observe(t, e, experience([]string{strconv.Itoa(100 + seal)}))
	if response := e.Execute(request(t, "admin.snapshot", "", map[string]any{}), due()); response.Status != "ok" {
		t.Fatalf("seal %d refused: %+v", seal, response.Error)
	}
	if seal%10 == 0 {
		id := fmt.Sprintf("10000000-abcd-4000-8000-%012x", seal)
		admin(t, e, "admin.checkpoint.pin", map[string]any{"lease_id": id})
		admin(t, e, "admin.checkpoint.release", map[string]any{"lease_id": id})
	}
	if sealed := len(manifestOf(t, config.Directory).Body.SealedSegments); sealed > storage.MaxSealedSegments {
		t.Fatalf("after %d seals the manifest holds %d sealed segments", seal, sealed)
	}
}

// Seals and pins on a quiet pool with no scheduler: the sealed list stays within its bound
// (at the bound admin.snapshot merges), the store reopens, and a seal with nothing journalled
// since the last one adds no segment.
func TestSealsAndPinsOnAQuietPoolStayBoundedAndReopen(t *testing.T) {
	config := configuration(t)
	e := engine(t, config)
	largePool(t, e)
	fill(t, e, 0, 5)
	admin(t, e, "admin.snapshot", map[string]any{})
	for seal := 1; seal <= 2*storage.MaxSealedSegments+40; seal++ {
		sealAndPin(t, e, config, seal)
		if seal%storage.MaxSealedSegments == 0 {
			reopens(t, config, seal)
		}
	}
	sealed := len(manifestOf(t, config.Directory).Body.SealedSegments)
	for repeat := 0; repeat < 20; repeat++ {
		admin(t, e, "admin.snapshot", map[string]any{})
	}
	if after := len(manifestOf(t, config.Directory).Body.SealedSegments); after != sealed {
		t.Fatalf("20 seals with nothing new journalled took the sealed list from %d to %d", sealed, after)
	}
	reopens(t, config, 2*storage.MaxSealedSegments+60)
}
