package owner

import (
	"fmt"
	"github.com/mfn/layer3_alm/internal/v2/fault"
	"github.com/mfn/layer3_alm/internal/v2/secure"
	"os"
	"strings"
	"testing"
	"time"
)

func TestDurablePinsSurviveRecoveryEnforce128AndNormalizeUUIDCase(t *testing.T) {
	config := configuration(t)
	e := engine(t, config)
	create(t, e)
	observe(t, e, experience([]string{"1"}))
	if _, err := e.snapshotForTest(due()); err != nil {
		t.Fatal(err)
	}
	id := "10000000-abcd-4000-8000-000000000001"
	first, err := e.journal.Pin(id, due())
	if err != nil {
		t.Fatal(err)
	}
	repeated, err := e.journal.Pin(strings.ToUpper(id), due())
	if err != nil || repeated.SHA256 != first.SHA256 {
		t.Fatal("pin UUID case changed ownership")
	}
	for i := 2; i <= 128; i++ {
		if _, err := e.journal.Pin(fmt.Sprintf("10000000-abcd-4000-8000-%012x", i), due()); err != nil {
			t.Fatal(err)
		}
	}
	if _, err := e.journal.Pin("10000000-abcd-4000-8000-000000000999", due()); err != fault.Capacity {
		t.Fatal("pin bound missing")
	}
	if err := e.Close(due()); err != nil {
		t.Fatal(err)
	}
	e = engine(t, config)
	restored, err := e.journal.Pin(id, due())
	if err != nil || restored.SHA256 != first.SHA256 {
		t.Fatal("durable lease lost on restart")
	}
	if err := e.journal.Release(strings.ToUpper(id), due()); err != nil {
		t.Fatal(err)
	}
	if err := e.journal.Release(id, due()); err != nil {
		t.Fatal("release not idempotent")
	}
	if _, err := e.journal.Pin("10000000-abcd-4000-8000-000000000999", due()); err != nil {
		t.Fatal("released slot not reusable")
	}
}

// A merge waits for the engine-wide snapshot lock: while another job holds it the merge
// publishes nothing (its budget's deadline ends the wait with fault.Locked), and once the lock
// is free it runs.
func TestCheckpointUsesSharedEngineExclusionWithoutChangingPublishedSources(t *testing.T) {
	config := configuration(t)
	e := engine(t, config)
	create(t, e)
	root, err := secure.Open(config.SnapshotRoot)
	if err != nil {
		t.Fatal(err)
	}
	defer root.Close()
	lock, err := root.Lock("snapshot.lock")
	if err != nil {
		t.Fatal(err)
	}
	before, _ := os.ReadFile(config.Directory + "/manifest.v2.json")
	if _, err := e.snapshotForTest(time.Now().Add(300 * time.Millisecond)); err != fault.Locked {
		t.Fatalf("a merge did not wait for the held lock: %v", err)
	}
	if after, _ := os.ReadFile(config.Directory + "/manifest.v2.json"); string(after) != string(before) {
		t.Fatal("a merge changed the published sources while another job held the lock")
	}
	done := make(chan error, 1)
	go func() { _, err := e.snapshotForTest(due()); done <- err }()
	time.Sleep(200 * time.Millisecond)
	lock.Close()
	if err := <-done; err != nil {
		t.Fatal(err)
	}
}
