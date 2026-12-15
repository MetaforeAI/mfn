package index

import (
	"fmt"
	"testing"
	"time"
)

func due() time.Time { return time.Now().Add(10 * time.Second) }

func TestPreparationNeverMutatesAndApplyDoesNotAllocate(t *testing.T) {
	table := New[int]()
	writes := []Pair[int]{{"first", 1}, {"second", 2}}
	plan, err := Prepare(table, writes, nil, due())
	if err != nil {
		t.Fatal(err)
	}
	if table.Len() != 0 || table.Bytes() != 0 {
		t.Fatal("preparation mutated old table")
	}
	table = plan.Apply()
	if value, ok := table.Get("second"); !ok || value != 2 {
		t.Fatal("prepared value missing")
	}
	next, err := Prepare(table, []Pair[int]{{"second", 3}}, nil, due())
	if err != nil {
		t.Fatal(err)
	}
	if table.Value("second") != 2 {
		t.Fatal("replacement mutated before apply")
	}
	if allocations := testing.AllocsPerRun(1000, func() { table = next.Apply() }); allocations != 0 {
		t.Fatalf("apply allocated: %v", allocations)
	}
	if table.Value("second") != 3 {
		t.Fatal("replacement missing")
	}
}

func TestTombstonesAreReusableAndShrinkingReleasesOwnedSlots(t *testing.T) {
	table := New[int]()
	writes := make([]Pair[int], 1024)
	removes := make([]string, 1024)
	for i := range writes {
		key := fmt.Sprintf("key-%d", i)
		writes[i] = Pair[int]{key, i}
		removes[i] = key
	}
	for cycle := 0; cycle < 4; cycle++ {
		plan, err := Prepare(table, writes, nil, due())
		if err != nil {
			t.Fatal(err)
		}
		table = plan.Apply()
		bytes := table.Bytes()
		if table.Len() != 1024 || bytes == 0 {
			t.Fatal("fill invariant")
		}
		plan, err = Prepare(table, nil, removes, due())
		if err != nil {
			t.Fatal(err)
		}
		if table.Len() != 1024 || table.Bytes() != bytes {
			t.Fatal("delete preparation mutated table")
		}
		table = plan.Apply()
		if table.Len() != 0 || table.Bytes() != 0 {
			t.Fatal("empty table allocation retained")
		}
	}
}

func TestExpiredPreparationFailsBeforeAnyReplacement(t *testing.T) {
	table := New[int]()
	_, err := Prepare(table, []Pair[int]{{"x", 1}}, nil, time.Now().Add(-time.Second))
	if err == nil || table.Len() != 0 {
		t.Fatal("expired prepare succeeded")
	}
}
