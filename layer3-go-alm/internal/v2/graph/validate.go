package graph

import (
	"github.com/mfn/layer3_alm/internal/v2/contracts"
	"github.com/mfn/layer3_alm/internal/v2/fault"
)

// Validate checks the recovered state before any journal tail is truncated: every node has
// its incident index and its trace, every link joins kept nodes and is indexed at both
// ends, and the charged bytes add up.
func (s *State) Validate() error {
	s.mu.Lock()
	defer s.mu.Unlock()
	total := uint64(stateBytes) + s.pools.Bytes()
	for name, p := range s.pools.All() {
		actual, err := validPoolState(name, p)
		if err != nil {
			return err
		}
		total += actual
	}
	if total != s.used || total > s.limit {
		return fault.Corrupt
	}
	return nil
}

func validPoolState(name string, p *pool) (uint64, error) {
	if !contracts.PoolID(name) || uint64(p.nodes.Len()) > p.descriptor.Capacity {
		return 0, fault.Corrupt
	}
	actual := uint64(poolBytes) + p.nodes.Bytes() + p.links.Bytes() + p.adjacency.Bytes()
	for id := range p.nodes.All() {
		if !contracts.ID(id) || !p.has(id) || p.adjacency.Value(id) == nil {
			return 0, fault.Corrupt
		}
		if _, traced := p.links.Get(linkKey(id, id)); !traced {
			return 0, fault.Corrupt
		}
		actual += nodeBytes(id) + p.adjacency.Value(id).Bytes()
	}
	for key, l := range p.links.All() {
		if err := indexedLink(p, key, l); err != nil {
			return 0, err
		}
		actual += linkBytes(l)
	}
	if err := allAdjacency(p); err != nil {
		return 0, err
	}
	if actual != p.bytes {
		return 0, fault.Corrupt
	}
	return actual, nil
}

func indexedLink(p *pool, key string, l Link) error {
	if key != l.key() || !validLink(l) || !p.has(l.From) || !p.has(l.To) {
		return fault.Corrupt
	}
	for _, id := range endpoints(l) {
		if _, ok := p.adjacency.Value(id).Get(key); !ok {
			return fault.Corrupt
		}
	}
	return nil
}

// allAdjacency: every incident index belongs to a kept node and names its own links only.
func allAdjacency(p *pool) error {
	for id, incident := range p.adjacency.All() {
		if !p.has(id) {
			return fault.Corrupt
		}
		for key := range incident.All() {
			l, ok := p.links.Get(key)
			if !ok || l.From != id && l.To != id {
				return fault.Corrupt
			}
		}
	}
	return nil
}
