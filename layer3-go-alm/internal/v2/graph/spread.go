package graph

import (
	"math"
	"sort"
	"time"

	"github.com/mfn/layer3_alm/internal/v2/contracts"
)

// MaxUnseededSubjectHubDegree bounds the degree of an unseeded subject hub that may expand.
const MaxUnseededSubjectHubDegree = 64

type spreadLink struct {
	id   string
	edge hitLink
}

// strongest keeps, per eligible neighbor, its decayed link, then the top fanout. A trace
// never spreads: it is neither examined nor counted. For normal memory nodes, subject
// hubs are budgeted separately so they cannot evict memory-to-memory neighbors.
func (w *walk) strongest(id string, sender uint8) []spreadLink {
	links := w.incident(id, sender)
	fanout := int(w.config.Hebbian.Fanout)
	if contracts.IsSubjectID(numeric(id)) {
		return topFanout(links, fanout)
	}
	memories, subjects := splitBySubject(links)
	if len(subjects) == 0 {
		return topFanout(memories, fanout)
	}
	return append(topFanout(memories, fanout), topFanout(subjects, fanout)...)
}

func topFanout(links []spreadLink, fanout int) []spreadLink {
	sort.Slice(links, func(i, j int) bool { return strongerEdge(links[i].edge, links[j].edge) })
	return links[:min(len(links), fanout)]
}

func splitBySubject(links []spreadLink) ([]spreadLink, []spreadLink) {
	memories := make([]spreadLink, 0, len(links))
	var subjects []spreadLink
	for _, link := range links {
		if contracts.IsSubjectID(numeric(link.id)) {
			subjects = append(subjects, link)
			continue
		}
		memories = append(memories, link)
	}
	return memories, subjects
}

func (w *walk) isSeed(id string) bool {
	level, ok := w.levels[id]
	return ok && level == 0
}

func (w *walk) nonSelfDegree(id string) int {
	adj := w.p.adjacency.Value(id)
	deg := adj.Len()
	if _, traced := adj.Get(linkKey(id, id)); traced && deg > 0 {
		deg--
	}
	return deg
}

// subjectDivisor returns (divisor, expand) for outgoing links from id.
// Non-subject nodes expand normally with divisor 1; seeded subject hubs damp by
// ln(e + deg) to preserve 1-hop IDF separation; unseeded subject hubs above
// MaxUnseededSubjectHubDegree do not expand; remaining unseeded subject hubs damp
// by sqrt(1 + ln(1 + deg)).
func (w *walk) subjectDivisor(id string) (float64, bool) {
	if !contracts.IsSubjectID(numeric(id)) {
		return 1, true
	}
	deg := w.nonSelfDegree(id)
	if w.isSeed(id) {
		return math.Log(math.E + float64(deg)), true
	}
	if deg > MaxUnseededSubjectHubDegree {
		return 0, false
	}
	return math.Sqrt(1 + math.Log(1+float64(deg))), true
}

// incident scans the bounded adjacency without discarding direct evidence by fanout.
func (w *walk) incident(id string, sender uint8) []spreadLink {
	divisor, expand := w.subjectDivisor(id)
	if !expand {
		return nil
	}
	links := []spreadLink{}
	examined := uint64(0)
	for key := range w.p.adjacency.Value(id).All() {
		if !time.Now().Before(w.deadline) {
			w.expired, w.result.Truncated = true, true
			break
		}
		l := w.p.links.Value(key)
		if l.From == l.To {
			continue
		}
		if examined == min(w.config.Neighborhood.MaxEdgesPerNode, maxDirectCandidates) {
			w.result.Truncated = true
			break
		}
		examined++
		w.result.EdgesExamined++
		other, ok := w.eligible(id, l, sender)
		if !ok {
			continue
		}
		weight := w.config.Hebbian.linkWeightAt(l, w.now, w.flat)
		if divisor != 1 {
			weight /= divisor
		}
		links = append(links, spreadLink{other, hitLink{key, l.kind(), weight}})
	}
	return links
}

// eligible: the other endpoint, not behind the sender.
func (w *walk) eligible(id string, l Link, sender uint8) (string, bool) {
	other := l.other(id)
	if level, seen := w.levels[other]; seen && level < sender {
		return other, false
	}
	w.result.NodesExamined++
	return other, w.p.has(other)
}

func strongerEdge(left, right hitLink) bool {
	if left.Weight != right.Weight {
		return left.Weight > right.Weight
	}
	return left.LinkID < right.LinkID
}

func strongerContribution(left, right spreadPath) bool {
	if left.Contribution != right.Contribution {
		return left.Contribution > right.Contribution
	}
	if left.Via != right.Via {
		return numeric(left.Via) < numeric(right.Via)
	}
	return left.Edge.LinkID < right.Edge.LinkID
}

// strongerPulse: the larger outgoing activation, then the numerically smaller via.
func strongerPulse(left, right pulse) bool {
	if left.out != right.out {
		return left.out > right.out
	}
	return numeric(left.via) < numeric(right.via)
}

// byOutgoing sorts a frontier by outgoing activation desc, then numeric memory_id.
func byOutgoing(frontier []pulse) []pulse {
	sort.Slice(frontier, func(i, j int) bool {
		if frontier[i].out != frontier[j].out {
			return frontier[i].out > frontier[j].out
		}
		return numeric(frontier[i].id) < numeric(frontier[j].id)
	})
	return frontier
}

func activatedFirst(left, right activated) bool {
	if left.bridged != right.bridged {
		return !left.bridged
	}
	if left.Total != right.Total {
		return left.Total > right.Total
	}
	if leftDepth, rightDepth := pathDepth(left.Path), pathDepth(right.Path); leftDepth != rightDepth {
		return leftDepth < rightDepth
	}
	return numeric(left.MemoryID) < numeric(right.MemoryID)
}

func pathDepth(p *spreadPath) uint8 {
	if p == nil {
		return 0
	}
	return p.Depth
}
