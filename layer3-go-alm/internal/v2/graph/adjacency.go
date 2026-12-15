package graph

import (
	"sort"

	"github.com/mfn/layer3_alm/internal/v2/index"
)

// linkChanges is, per node, the link keys a change adds to or removes from its incident set.
func linkChanges(p *pool, c change) map[string]*adjacencyChange {
	result := map[string]*adjacencyChange{}
	take := func(id string) *adjacencyChange {
		if result[id] == nil {
			result[id] = &adjacencyChange{}
		}
		return result[id]
	}
	old := map[string]bool{}
	for _, key := range c.removeLinks {
		old[key] = true
	}
	for _, write := range c.links {
		old[write.Key] = true
	}
	for key := range old {
		if l, ok := p.links.Get(key); ok {
			for _, id := range endpoints(l) {
				take(id).removes = append(take(id).removes, key)
			}
		}
	}
	for _, write := range c.links {
		for _, id := range endpoints(write.Value) {
			take(id).writes = append(take(id).writes, index.Pair[bool]{Key: write.Key, Value: true})
		}
	}
	for _, id := range c.nodes {
		take(id)
	}
	for _, id := range c.removeNodes {
		take(id)
	}
	return result
}

// endpoints of a link, once each: a trace touches one node.
func endpoints(l Link) []string {
	if l.From == l.To {
		return []string{l.From}
	}
	return []string{l.From, l.To}
}

func (tx *Tx) incident(p *pool, c change, plan *poolPlan) ([]index.Pair[*index.Table[bool]], []string, uint64, uint64, error) {
	changes := linkChanges(p, c)
	ids := make([]string, 0, len(changes))
	for id := range changes {
		ids = append(ids, id)
	}
	sort.Strings(ids)
	deleted := map[string]bool{}
	for _, id := range c.removeNodes {
		deleted[id] = true
	}
	writes := make([]index.Pair[*index.Table[bool]], 0, len(ids))
	oldBytes, newBytes := uint64(0), uint64(0)
	for _, id := range ids {
		old := p.adjacency.Value(id)
		oldBytes += old.Bytes()
		if deleted[id] {
			continue
		}
		value := changes[id]
		next, err := index.Prepare(old, value.writes, value.removes, tx.deadline)
		if err != nil {
			return nil, nil, 0, 0, err
		}
		plan.incident = append(plan.incident, next)
		newBytes += next.Bytes()
		writes = append(writes, index.Pair[*index.Table[bool]]{Key: id, Value: next.Target()})
	}
	return writes, c.removeNodes, oldBytes, newBytes, nil
}
