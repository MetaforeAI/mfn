package graph

import (
	"github.com/mfn/layer3_alm/internal/v2/fault"
	"github.com/mfn/layer3_alm/internal/v2/index"
)

type linkWrite = index.Pair[Link]

// change is one prepared edit of a pool: nodes added or removed, links written or removed.
type change struct {
	nodes       []string
	removeNodes []string
	links       []linkWrite
	removeLinks []string
}
type adjacencyChange struct {
	writes  []index.Pair[bool]
	removes []string
}
type poolPlan struct {
	nodes     index.Plan[bool]
	links     index.Plan[Link]
	adjacency index.Plan[*index.Table[bool]]
	incident  []index.Plan[bool]
	next      uint64
}

func nodeWrites(ids []string) []index.Pair[bool] {
	writes := make([]index.Pair[bool], 0, len(ids))
	for _, id := range ids {
		writes = append(writes, index.Pair[bool]{Key: id, Value: true})
	}
	return writes
}

// plan prepares every table privately and charges the change; nothing is applied yet.
func (tx *Tx) plan(p *pool, c change) (func(), error) {
	nodes, err := index.Prepare(p.nodes, nodeWrites(c.nodes), c.removeNodes, tx.deadline)
	if err != nil {
		return nil, err
	}
	links, err := index.Prepare(p.links, c.links, c.removeLinks, tx.deadline)
	if err != nil {
		return nil, err
	}
	plan := poolPlan{nodes: nodes, links: links}
	released, added := payloadChange(p, c)
	oldIndex := p.nodes.Bytes() + p.links.Bytes() + p.adjacency.Bytes()
	writes, removes, oldIncident, newIncident, err := tx.incident(p, c, &plan)
	if err != nil {
		return nil, err
	}
	plan.adjacency, err = index.Prepare(p.adjacency, writes, removes, tx.deadline)
	if err != nil {
		return nil, err
	}
	oldIndex += oldIncident
	newIndex := nodes.Bytes() + links.Bytes() + plan.adjacency.Bytes() + newIncident
	if p.bytes < released+oldIndex {
		return nil, fault.Corrupt
	}
	plan.next = p.bytes - released - oldIndex + added + newIndex
	used, err := tx.replacement(p.bytes, plan.next)
	if err != nil {
		return nil, err
	}
	return func() { plan.apply(p); tx.state.used = used }, nil
}

// payloadChange is the charge released by replaced or removed items and added by new ones.
func payloadChange(p *pool, c change) (uint64, uint64) {
	released, added := uint64(0), uint64(0)
	for _, id := range c.removeNodes {
		if p.has(id) {
			released += nodeBytes(id)
		}
	}
	for _, id := range c.nodes {
		added += nodeBytes(id)
	}
	replaced := map[string]bool{}
	for _, key := range c.removeLinks {
		replaced[key] = true
	}
	for _, write := range c.links {
		replaced[write.Key] = true
		added += linkBytes(write.Value)
	}
	for key := range replaced {
		if old, ok := p.links.Get(key); ok {
			released += linkBytes(old)
		}
	}
	return released, added
}

func (plan poolPlan) apply(p *pool) {
	for _, incident := range plan.incident {
		incident.Apply()
	}
	p.nodes = plan.nodes.Apply()
	p.links = plan.links.Apply()
	p.adjacency = plan.adjacency.Apply()
	p.bytes = plan.next
}
