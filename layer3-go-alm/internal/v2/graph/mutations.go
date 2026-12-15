package graph

import (
	"github.com/mfn/layer3_alm/internal/v2/contracts"
	"github.com/mfn/layer3_alm/internal/v2/fault"
	"github.com/mfn/layer3_alm/internal/v2/index"
)

func (tx *Tx) poolPut(e PoolPut) (func(), error) {
	if e.Descriptor.Capacity == 0 || e.Descriptor.VectorSpace.Validate() != nil {
		return nil, fault.Corrupt
	}
	p := newPool(e.Descriptor)
	released := uint64(0)
	if old, exists := tx.state.pools.Get(e.PoolID); exists {
		if old.descriptor.VectorSpace != e.Descriptor.VectorSpace {
			return nil, fault.Conflict
		}
		if uint64(old.nodes.Len()) > e.Descriptor.Capacity {
			return nil, fault.Capacity
		}
		next := *old
		p = &next
		p.descriptor = e.Descriptor
		released = old.bytes
	}
	plan, err := index.Prepare(tx.state.pools, []index.Pair[*pool]{{Key: e.PoolID, Value: p}}, nil, tx.deadline)
	if err != nil {
		return nil, err
	}
	used, err := tx.replacement(released+tx.state.pools.Bytes(), p.bytes+plan.Bytes())
	if err != nil {
		return nil, err
	}
	return func() { tx.state.pools = plan.Apply(); tx.state.used = used }, nil
}

// poolDelete drops the pool with everything in it. An absent pool is a committed no-op, as in
// the other layers: a delete sent again does not fail here and hold the pool's name.
func (tx *Tx) poolDelete(e PoolDelete) (func(), error) {
	p, err := tx.pool(e.PoolID)
	if err == fault.NotFound {
		return func() {}, nil
	}
	if err != nil {
		return nil, err
	}
	plan, err := index.Prepare(tx.state.pools, nil, []string{e.PoolID}, tx.deadline)
	if err != nil {
		return nil, err
	}
	used, err := tx.replacement(p.bytes+tx.state.pools.Bytes(), plan.Bytes())
	if err != nil {
		return nil, err
	}
	return func() { tx.state.pools = plan.Apply(); tx.state.used = used }, nil
}

// nodeDelete removes the node and every link that touches it, its trace included. An
// absent pool or node is a committed no-op.
func (tx *Tx) nodeDelete(e NodeDelete) (func(), error) {
	if !contracts.ID(e.MemoryID) {
		return nil, fault.Corrupt
	}
	p, err := tx.pool(e.PoolID)
	if err == fault.NotFound {
		return func() {}, nil
	}
	if err != nil {
		return nil, err
	}
	if !p.has(e.MemoryID) {
		return func() {}, nil
	}
	incident := p.adjacency.Value(e.MemoryID)
	keys := make([]string, 0, incident.Len())
	for key := range incident.All() {
		keys = append(keys, key)
	}
	return tx.plan(p, change{removeNodes: []string{e.MemoryID}, removeLinks: keys})
}

// observed keeps every named id as a node and writes the links as given: absolute values,
// so applying a prepared effect, replaying it or restoring a row give the same state.
func (tx *Tx) observed(e Observed) (func(), error) {
	p, err := tx.pool(e.PoolID)
	if err != nil {
		return nil, err
	}
	fresh, err := newNodes(p, e.Nodes)
	if err != nil {
		return nil, err
	}
	if err := knownEndpoints(p, e.Nodes, e.Links); err != nil {
		return nil, err
	}
	writes := make([]linkWrite, 0, len(e.Links))
	for _, l := range e.Links {
		writes = append(writes, linkWrite{Key: l.key(), Value: l})
	}
	return tx.plan(p, change{nodes: fresh, links: writes})
}

// newNodes are the named ids the pool does not keep yet, within its capacity.
func newNodes(p *pool, ids []string) ([]string, error) {
	seen := map[string]bool{}
	fresh := []string{}
	for _, id := range ids {
		if !contracts.ID(id) || seen[id] {
			return nil, fault.Corrupt
		}
		seen[id] = true
		if !p.has(id) {
			fresh = append(fresh, id)
		}
	}
	if uint64(p.nodes.Len()+len(fresh)) > p.descriptor.Capacity {
		return nil, fault.Capacity
	}
	return fresh, nil
}

// knownEndpoints: every link is valid, written once, and joins kept or named nodes.
func knownEndpoints(p *pool, ids []string, links []Link) error {
	named := map[string]bool{}
	for _, id := range ids {
		named[id] = true
	}
	seen := map[string]bool{}
	for _, l := range links {
		if !validLink(l) || seen[l.key()] {
			return fault.Corrupt
		}
		seen[l.key()] = true
		for _, id := range []string{l.From, l.To} {
			if !named[id] && !p.has(id) {
				return fault.Corrupt
			}
		}
	}
	return nil
}
