package owner

import (
	"os"
	"testing"
	"time"

	"github.com/mfn/layer3_alm/internal/v2/graph"
	"github.com/mfn/layer3_alm/internal/v2/storage"
	"golang.org/x/sys/unix"
)

func lockWAL(t *testing.T, path string) *os.File {
	t.Helper()
	file, err := os.OpenFile(path, os.O_RDWR, 0)
	if err != nil {
		t.Fatal(err)
	}
	if err := unix.Flock(int(file.Fd()), unix.LOCK_EX|unix.LOCK_NB); err != nil {
		file.Close()
		t.Fatal(err)
	}
	t.Cleanup(func() { file.Close() })
	return file
}

func inflight(t *testing.T, e *Engine) {
	t.Helper()
	deadline := due()
	for time.Now().Before(deadline) {
		metrics, err := e.journal.Stats(deadline)
		if err != nil {
			t.Fatal(err)
		}
		if metrics.InFlightEvents == 1 {
			return
		}
		time.Sleep(time.Millisecond)
	}
	t.Fatal("real writer did not reach stalled in-flight work")
}

func committed(t *testing.T, e *Engine, r storage.Receipt) {
	t.Helper()
	if result := e.journal.Wait(r, due()); result.State != "committed" {
		t.Fatalf("not committed: %+v", result)
	}
}

func TestFailedShutdownRetainsWriterLeaseUntilOwnedWorkerStops(t *testing.T) {
	config := configuration(t)
	e := engine(t, config)
	create(t, e)
	lock := lockWAL(t, config.Directory+"/journal.v2")
	receipt, _, err := e.admit(request(t, "internal.experience.observe", "a", experience([]string{"1", "2"})), due())
	if err != nil {
		t.Fatal(err)
	}
	inflight(t, e)
	if err := e.Close(time.Now().Add(10 * time.Millisecond)); err == nil {
		t.Fatal("stalled shutdown claimed clean")
	}
	if other, err := open(config, 1024*1024, graph.DefaultConfig()); err == nil {
		other.Close(due())
		t.Fatal("live writer lease released")
	}
	lock.Close()
	committed(t, e, receipt)
	if err := e.Close(due()); err != nil {
		t.Fatal(err)
	}
	e = engine(t, config)
	if counts := stats(t, e); counts["nodes"] != 2 || counts["associations"] != 3 {
		t.Fatalf("accepted continuation lost: %v", counts)
	}
}
