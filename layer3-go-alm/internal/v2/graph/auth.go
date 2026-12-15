package graph

import (
	"github.com/mfn/layer3_alm/internal/v2/contracts"
	"github.com/mfn/layer3_alm/internal/v2/fault"
	"github.com/mfn/layer3_alm/internal/v2/storage"
)

const maxObserveSubjects = contracts.MaxArrived * contracts.MaxSubjectsPerMemory

// MaxObserveLinks is every link one experience can write: each arrived memory's trace,
// every arrived/previous pair, and each subject hub's trace and memory-subject pair.
const MaxObserveLinks = contracts.MaxArrived + contracts.MaxArrived*(contracts.MaxArrived-1)/2 + contracts.MaxArrived*contracts.MaxPrevious + 2*maxObserveSubjects

// MaxObserveNodes is every id one experience names: arrived, previous and bound subject hubs.
const MaxObserveNodes = contracts.MaxArrived + contracts.MaxPrevious + maxObserveSubjects

// authentic checks an effect's shape and origin: journal events (event set) are written by
// that event; checkpoint rows (event nil) are written at or before the boundary.
func authentic(value any, boundary storage.Boundary, event *contracts.ReceiptIdentity) error {
	if err := validPool(value); err != nil {
		return err
	}
	ok := false
	switch v := value.(type) {
	case PoolPut:
		ok = v.Kind == "pool_put" && v.Descriptor.Capacity > 0 && v.Descriptor.VectorSpace.Validate() == nil
	case PoolDelete:
		ok = event != nil && v.Kind == "pool_delete"
	case NodeDelete:
		ok = event != nil && v.Kind == "memory_delete" && contracts.ID(v.MemoryID)
	case Observed:
		ok = event != nil && observedOrigin(v, event.Sequence)
	case NodeRow:
		ok = event == nil && v.Kind == "node" && contracts.ID(v.MemoryID)
	case LinkRow:
		ok = event == nil && v.Kind == "link" && validLink(v.Link) && v.Link.Sequence <= boundary.Sequence
	}
	if !ok {
		return fault.Corrupt
	}
	return nil
}

// observedOrigin: 1..MaxObserveNodes distinct named ids, at most MaxObserveLinks links, each written by
// this event and joining named ids only.
func observedOrigin(v Observed, sequence uint64) bool {
	if v.Kind != "experience_observe" || len(v.Nodes) == 0 || len(v.Nodes) > MaxObserveNodes || len(v.Links) > MaxObserveLinks {
		return false
	}
	named := map[string]bool{}
	for _, id := range v.Nodes {
		if !contracts.ID(id) || named[id] {
			return false
		}
		named[id] = true
	}
	seen := map[string]bool{}
	for _, l := range v.Links {
		if !validLink(l) || l.Sequence != sequence || !named[l.From] || !named[l.To] || seen[l.key()] {
			return false
		}
		seen[l.key()] = true
	}
	return true
}
