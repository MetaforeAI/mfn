package owner

import (
	"testing"

	"github.com/mfn/layer3_alm/internal/v2/contracts"
)

func TestAbsentMemoryDeleteCommitsWithoutPoolAndNeverReexecutesAfterRecovery(t *testing.T) {
	config := configuration(t)
	e := engine(t, config)
	deletion := request(t, "memory.delete", "a", contracts.MemoryRef{MemoryID: "1"})
	firstReceipt := nativeCommit(t, e.Execute(deletion, due()))
	if stats(t, e)["pools"] != 0 {
		t.Fatal("absent delete created pool")
	}
	if _, err := e.snapshotForTest(due()); err != nil {
		t.Fatal(err)
	}
	if err := e.Close(due()); err != nil {
		t.Fatal(err)
	}
	e = engine(t, config)
	if nativeCommit(t, e.Execute(deletion, due())) != firstReceipt {
		t.Fatal("no-op identity lost")
	}
	create(t, e)
	observe(t, e, experience([]string{"1"}))
	if nativeCommit(t, e.Execute(deletion, due())) != firstReceipt || stats(t, e)["nodes"] != 1 {
		t.Fatal("retry deleted a later node")
	}
	nativeCommit(t, e.Execute(request(t, "memory.delete", "a", contracts.MemoryRef{MemoryID: "99"}), due()))
	if err := e.Close(due()); err != nil {
		t.Fatal(err)
	}
	e = engine(t, config)
	if stats(t, e)["nodes"] != 1 {
		t.Fatal("replay reexecuted earlier no-op")
	}
}
