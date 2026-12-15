package graph

import (
	"container/heap"
	"time"
)

const maxDirectCandidates = 1 << 18

// Direct evidence is reduced before selection; fanout applies only to multi-hop.
// Scratch and ranking are bounded independently of configured adjacency size.
func (w *walk) direct(seeds []pulse) []pulse {
	candidates := w.collectDirect(seeds)
	selected := &directHeap{}
	for id, candidate := range candidates {
		if w.directExpired() {
			break
		}
		if node := w.nodes[id]; node != nil {
			node.Support, node.Spread, node.Path = candidate.Support, candidate.Spread, candidate.Path
			continue
		}
		heap.Push(selected, candidate)
		if uint64(selected.Len()) > w.q.MaxNodes {
			heap.Pop(selected)
			w.result.Truncated = true
		}
	}
	frontier := []pulse{}
	for selected.Len() > 0 && !w.directExpired() {
		candidate := heap.Pop(selected).(*activated)
		node := w.admit(candidate.MemoryID, 1)
		node.Support, node.Spread, node.Path = candidate.Support, candidate.Spread, candidate.Path
		w.expanded[node.MemoryID] = true
		frontier = append(frontier, pulse{node.MemoryID, node.Path.Via, node.Spread})
	}
	return byOutgoing(frontier)
}

func (w *walk) collectDirect(seeds []pulse) map[string]*activated {
	candidates := map[string]*activated{}
	for _, seed := range seeds {
		if !w.collectSeed(candidates, seed) {
			break
		}
	}
	return candidates
}

func (w *walk) collectSeed(candidates map[string]*activated, seed pulse) bool {
	for _, link := range w.incident(seed.id, 0) {
		if w.directExpired() {
			return false
		}
		if len(candidates) == maxDirectCandidates && candidates[link.id] == nil {
			w.result.Truncated = true
			return false
		}
		accumulateDirect(candidates, seed, link)
	}
	return true
}

func (w *walk) directExpired() bool {
	if !time.Now().Before(w.deadline) {
		w.expired, w.result.Truncated = true, true
	}
	return w.expired
}

func accumulateDirect(candidates map[string]*activated, seed pulse, link spreadLink) {
	node := candidates[link.id]
	if node == nil {
		node = &activated{MemoryID: link.id}
		candidates[link.id] = node
	}
	contribution := seed.out * link.edge.Weight
	node.Support += contribution
	node.Spread = max(node.Spread, contribution)
	path := spreadPath{seed.via, 1, link.edge, contribution}
	if node.Path == nil || strongerContribution(path, *node.Path) {
		node.Path = &path
	}
}

// Worst candidate first; the retained heap is at most max_nodes + 1 entries.
type directHeap []*activated

func (h directHeap) Len() int { return len(h) }
func (h directHeap) Less(i, j int) bool {
	if h[i].Support != h[j].Support {
		return h[i].Support < h[j].Support
	}
	return numeric(h[i].MemoryID) > numeric(h[j].MemoryID)
}
func (h directHeap) Swap(i, j int) { h[i], h[j] = h[j], h[i] }
func (h *directHeap) Push(x any)   { *h = append(*h, x.(*activated)) }
func (h *directHeap) Pop() any {
	old := *h
	n := len(old)
	x := old[n-1]
	*h = old[:n-1]
	return x
}
