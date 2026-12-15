package graph

import (
	"encoding/json"
	"fmt"
	"math"
	"testing"
	"time"

	"github.com/mfn/layer3_alm/internal/v2/contracts"
)

func due() time.Time { return time.Now().Add(30 * time.Second) }

func identity(sequence uint64) contracts.ReceiptIdentity {
	return contracts.ReceiptIdentity{StoreGeneration: "10000000-0000-4000-8000-000000000001", WriterEpoch: "20000000-0000-4000-8000-000000000001", Sequence: sequence,
		OperationID: fmt.Sprintf("0199dab0-0000-7000-8000-%012x", sequence)}
}

func descriptor(capacity uint64) contracts.Descriptor {
	return contracts.Descriptor{VectorSpace: contracts.VectorSpace{ID: "test", Dimensions: 2, Mode: "caller"}, Capacity: capacity}
}

func apply(t *testing.T, s *State, value any) {
	t.Helper()
	tx, err := s.Begin(due())
	if err != nil {
		t.Fatal(err)
	}
	defer tx.Close()
	prepared, err := tx.prepareEffect(value)
	if err != nil {
		t.Fatal(err)
	}
	prepared.Apply()
}

func fixture(t *testing.T, capacity uint64) *State {
	s := New(CanonicalBytes, DefaultConfig())
	apply(t, s, poolPut("a", descriptor(capacity)))
	return s
}

// experience builds an observe payload: arrived ids, then fired id/activation pairs.
func experience(at uint64, arrived []string, fired ...any) contracts.Observe {
	value := contracts.Observe{OccurredAtUS: at, Session: contracts.Session{Kind: "chat", ID: "s1"}, Arrived: arrived, Previous: []string{}, Fired: []contracts.Fired{}}
	for index := 0; index < len(fired); index += 2 {
		value.Fired = append(value.Fired, contracts.Fired{MemoryID: fired[index].(string), Activation: fired[index+1].(float64)})
	}
	return value
}

// told builds an observe payload in which arrived follows previous (oldest first), as the
// coordinator sends a session's experience.
func told(at uint64, arrived []string, previous ...string) contracts.Observe {
	value := experience(at, arrived)
	value.Previous = append([]string{}, previous...)
	return value
}

// linked reports whether a and b share a together link.
func linked(t *testing.T, s *State, a, b string) bool {
	t.Helper()
	_, ok := linkOf(t, s, a, b)
	return ok
}

// observeAt prepares and applies one experience at the owner clock now.
func observeAt(t *testing.T, s *State, sequence, now uint64, value contracts.Observe) (observeResult, Prepared) {
	t.Helper()
	tx, err := s.Begin(due())
	if err != nil {
		t.Fatal(err)
	}
	defer tx.Close()
	prepared, err := tx.prepareObserve("a", value, identity(sequence), now)
	if err != nil {
		t.Fatal(err)
	}
	prepared.Apply()
	var result observeResult
	if err := json.Unmarshal(prepared.Result, &result); err != nil {
		t.Fatal(err)
	}
	return result, prepared
}

func linkOf(t *testing.T, s *State, a, b string) (Link, bool) {
	t.Helper()
	p, ok := s.pools.Get("a")
	if !ok {
		t.Fatal("pool a missing")
	}
	from, to := ordered(a, b)
	return p.links.Get(linkKey(from, to))
}

func near(left, right float64) bool { return math.Abs(left-right) < 1e-12 }

func validState(t *testing.T, s *State) {
	t.Helper()
	if err := s.Validate(); err != nil {
		t.Fatalf("state invalid: %v", err)
	}
}
