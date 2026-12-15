package graph

import (
	"sort"
	"time"

	"github.com/mfn/layer3_alm/internal/v2/contracts"
	"github.com/mfn/layer3_alm/internal/v2/jsonx"
)

type hitLink struct {
	LinkID string  `json:"link_id"`
	Kind   string  `json:"kind"`
	Weight float64 `json:"weight"` // decayed at read time
}

// spreadPath is a node's largest single spread contribution.
type spreadPath struct {
	Via          string  `json:"via"` // the seed the contribution started from
	Depth        uint8   `json:"depth"`
	Edge         hitLink `json:"edge"`
	Contribution float64 `json:"contribution"`
}

// activated is one node of the result: total = (cue + spread) · strength; support is the sum
// of what every seed sends it over a direct link.
type activated struct {
	MemoryID string      `json:"memory_id"`
	Cue      float64     `json:"cue"`
	Spread   float64     `json:"spread"`
	Support  float64     `json:"support"`
	Strength float64     `json:"strength"`
	Total    float64     `json:"total"`
	Path     *spreadPath `json:"path"`
	bridged  bool
}

type neighborhoodResult struct {
	Nodes         []activated `json:"nodes"`
	MissingSeeds  []string    `json:"missing_seeds"`
	Truncated     bool        `json:"truncated"`
	NodesExamined uint64      `json:"nodes_examined"`
	EdgesExamined uint64      `json:"edges_examined"`
}

// pulse is activation leaving a node at one depth.
type pulse struct {
	id, via string
	out     float64
}

// Activation flows outward and laterally, never back: a node first reached at depth k
// sends only to nodes first reached at depth k or later (seeds are depth 0).

// walk is one bounded spreading activation.
type walk struct {
	p              *pool
	q              contracts.Neighborhood
	config         Config
	now            uint64
	deadline       time.Time
	nodes          map[string]*activated
	expanded       map[string]bool
	bridgedHubs    map[string]bool
	levels         map[string]uint8 // depth at which each node was first reached
	reached        int              // non-seed nodes admitted, bounded by max_nodes
	bridgeHubCount int
	flat           bool
	expired        bool
	result         neighborhoodResult
}

// Neighborhood spreads the seeds' cue activation over decayed links to the configured
// depth and fanout. A node's spread is its strongest single chain from a seed
// (a_j = max over senders of a_i·w_ij), not the sum over paths, so a dense cluster does
// not raise it above the cue. Each node is scaled by its decayed trace strength; the
// nodes at or above the threshold return, total descending then numeric memory_id.
func (s *State) Neighborhood(name string, q contracts.Neighborhood, now uint64, deadline time.Time) ([]byte, error) {
	tx, err := s.Begin(deadline)
	if err != nil {
		return nil, err
	}
	defer tx.Close()
	p, err := tx.pool(name)
	if err != nil {
		return nil, err
	}
	w := &walk{p: p, q: q, config: s.config, now: now, flat: contracts.FlatDecay(q.Decay), deadline: deadline,
		nodes: map[string]*activated{}, expanded: map[string]bool{}, bridgedHubs: map[string]bool{}, levels: map[string]uint8{},
		result: neighborhoodResult{Nodes: []activated{}, MissingSeeds: []string{}}}
	w.run()
	w.finish()
	return jsonx.Encode(w.result, jsonx.MaxBytes)
}

func (w *walk) run() {
	d1 := w.direct(w.seeds())
	frontier := d1
	for depth := uint8(2); uint64(depth) <= w.config.Hebbian.MaxDepth && len(frontier) != 0 && !w.expired; depth++ {
		frontier = w.level(frontier, depth)
	}
	if w.config.Hebbian.MaxDepth >= 2 && !w.expired {
		w.bridgeSubjects(d1, frontier)
	}
}

// seeds admits the kept seeds as the depth-0 frontier; the others are missing_seeds.
func (w *walk) seeds() []pulse {
	frontier := []pulse{}
	for _, seed := range w.q.Seeds {
		w.result.NodesExamined++
		if !w.p.has(seed.MemoryID) {
			w.result.MissingSeeds = append(w.result.MissingSeeds, seed.MemoryID)
			continue
		}
		w.nodes[seed.MemoryID] = &activated{MemoryID: seed.MemoryID, Cue: seed.Cue}
		w.expanded[seed.MemoryID], w.levels[seed.MemoryID] = true, 0
		w.recordExpandedHub(seed.MemoryID)
		frontier = append(frontier, pulse{seed.MemoryID, seed.MemoryID, seed.Cue})
	}
	return byOutgoing(frontier)
}

// level propagates every pulse over its fanout strongest links. Every reached node keeps
// its strongest contribution as spread; a node not yet expanded carries that same
// contribution, with its via, to the next depth.
func (w *walk) level(frontier []pulse, depth uint8) []pulse {
	next := map[string]*pulse{}
	for _, from := range frontier {
		w.recordExpandedHub(from.id)
		for _, link := range w.strongest(from.id, depth-1) {
			w.deliver(from, link, depth, next)
		}
		if w.expired {
			break
		}
	}
	result := make([]pulse, 0, len(next))
	for id, item := range next {
		w.expanded[id] = true
		result = append(result, *item)
	}
	return byOutgoing(result)
}

func (w *walk) deliver(from pulse, link spreadLink, depth uint8, next map[string]*pulse) {
	node := w.admit(link.id, depth)
	if node == nil {
		return
	}
	contribution := from.out * link.edge.Weight
	node.Spread = max(node.Spread, contribution)
	path := spreadPath{from.via, depth, link.edge, contribution}
	if node.Path == nil || strongerContribution(path, *node.Path) {
		node.Path = &path
	}
	if w.expanded[link.id] {
		return
	}
	carried := pulse{link.id, from.via, contribution}
	if next[link.id] == nil || strongerPulse(carried, *next[link.id]) {
		next[link.id] = &carried
	}
}

// admit returns the node's activation record, creating it within max_nodes.
func (w *walk) admit(id string, depth uint8) *activated {
	if node := w.nodes[id]; node != nil {
		return node
	}
	if uint64(w.reached) == w.q.MaxNodes {
		w.result.Truncated = true
		return nil
	}
	w.reached++
	w.nodes[id], w.levels[id] = &activated{MemoryID: id}, depth
	return w.nodes[id]
}

// finish scales by strength, applies the threshold and orders the result.
func (w *walk) finish() {
	hebbian := w.config.Hebbian
	for id, node := range w.nodes {
		node.Strength = hebbian.strength(w.p, id, w.now, w.flat)
		node.Total = (node.Cue + node.Spread) * node.Strength
	}
	w.capBridgedBelowNonBridged()
	for _, node := range w.nodes {
		if node.Total >= hebbian.Threshold {
			w.result.Nodes = append(w.result.Nodes, *node)
		}
	}
	sort.Slice(w.result.Nodes, func(i, j int) bool { return activatedFirst(w.result.Nodes[i], w.result.Nodes[j]) })
}
