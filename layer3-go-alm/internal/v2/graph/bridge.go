package graph

import (
	"math"
	"sort"
	"strings"
	"time"

	"github.com/mfn/layer3_alm/internal/v2/contracts"
)

// MaxChainedSubjectHubDegree bounds the degree of unseeded subject hubs that may
// bridge transitively past MaxDepth.
const MaxChainedSubjectHubDegree = 8

// Transitive subject-hub bridging bounds: up to 3 extra low-degree entity bridges past
// MaxDepth (supporting 3-hop and 4-hop chains) with strict frontier and hub caps.
const (
	maxTransitiveBridgeRounds = 3
	maxBridgeFrontier         = 32
	maxBridgeHubs             = 128
	bridgeBaseRetention       = 0.92
	bridgeReinforceGain       = 0.04
	bridgeDegreePenalty       = 0.04
)

type bridgedTarget struct {
	link      spreadLink
	rawWeight float64
}

// bridgeFactor computes the contractive per-bridge transmission in (0, 1) for a
// transitive low-degree subject-hub step M_from -> H (deg <= 8) -> M_to.
// It uses the geometric mean of the two bipartite half-edges relative to the
// single-observation Hebbian baseline, damped by ln(deg).
func (h HebbianConfig) bridgeFactor(wIn, wOut float64, deg int) float64 {
	if wIn <= 0 || wOut <= 0 || deg < 2 {
		return 0
	}
	wGeo := min(math.Sqrt(wIn*wOut), 1)
	wRef := h.potentiate(h.Floor, 1)
	edge := bridgeEdgeFactor(wGeo, wRef)
	return edge / (1 + bridgeDegreePenalty*math.Log(float64(deg)))
}

func bridgeEdgeFactor(wGeo, wRef float64) float64 {
	if wRef <= 0 {
		return 0
	}
	if wGeo <= wRef || wRef >= 1 {
		return bridgeBaseRetention * (wGeo / wRef)
	}
	return bridgeBaseRetention + bridgeReinforceGain*(wGeo-wRef)/(1-wRef)
}

func (w *walk) markBridgedHub(id string) {
	if w.bridgedHubs == nil {
		w.bridgedHubs = map[string]bool{}
	}
	w.bridgedHubs[id] = true
}

func (w *walk) recordExpandedHub(id string) {
	if contracts.IsSubjectID(numeric(id)) {
		w.markBridgedHub(id)
	}
}

// bridgeSubjects continues spreading past MaxDepth strictly across unseeded low-degree
// subject hubs (2 <= deg <= MaxChainedSubjectHubDegree), preserving all depth <= MaxDepth
// activations unchanged and keeping wire path.Depth within [1, maxSpreadDepth].
func (w *walk) bridgeSubjects(d1, finalFrontier []pulse) {
	memories, hubs := w.initialBridgeInputs(d1, finalFrontier)
	baseStep := uint8(w.config.Hebbian.MaxDepth)
	for round := uint8(1); round <= maxTransitiveBridgeRounds && !w.expired; round++ {
		if len(memories) == 0 && len(hubs) == 0 {
			break
		}
		if uint64(w.reached) >= w.q.MaxNodes && w.result.Truncated {
			break
		}
		memories = w.bridgeRound(memories, hubs, baseStep+round)
		hubs = nil
	}
}

func (w *walk) initialBridgeInputs(d1, finalFrontier []pulse) ([]pulse, []pulse) {
	memories := []pulse{}
	hubs := []pulse{}
	if w.config.Hebbian.MaxDepth == 2 {
		memories = w.seededSubjectDepth1Memories(d1, memories)
	}
	for _, p := range finalFrontier {
		if !w.canReachThreshold(p.out) {
			continue
		}
		if contracts.IsSubjectID(numeric(p.id)) {
			hubs = w.appendChainableHub(hubs, p)
			continue
		}
		if w.eligibleBridgeMemory(p.id) {
			memories = append(memories, p)
		}
	}
	return capFrontier(byOutgoing(memories)), capFrontier(byOutgoing(hubs))
}

func (w *walk) seededSubjectDepth1Memories(d1, out []pulse) []pulse {
	for _, p := range d1 {
		if !contracts.IsSubjectID(numeric(p.id)) && w.reachedViaSeededSubject(p.id) && w.canReachThreshold(p.out) {
			out = append(out, p)
		}
	}
	return out
}

func (w *walk) appendChainableHub(hubs []pulse, p pulse) []pulse {
	if !w.bridgedHubs[p.id] && w.isChainableSubjectHub(p.id) {
		return append(hubs, p)
	}
	return hubs
}

func (w *walk) bridgeRound(memories, hubs []pulse, step uint8) []pulse {
	next := map[string]*pulse{}
	usedHubs := map[string]bool{}
	for _, from := range memories {
		w.bridgeFromMemory(from, step, usedHubs, next)
		if w.expired || w.bridgeHubCount >= maxBridgeHubs {
			break
		}
	}
	for _, hub := range hubs {
		if w.expired || (!usedHubs[hub.id] && w.bridgeHubCount >= maxBridgeHubs) {
			break
		}
		if w.bridgedHubs[hub.id] {
			continue
		}
		w.bridgeThroughHub(hub, hub.id, -1, step, usedHubs, next)
	}
	for id := range usedHubs {
		w.markBridgedHub(id)
	}
	return w.collectBridgeNext(next)
}

func (w *walk) bridgeFromMemory(from pulse, step uint8, usedHubs map[string]bool, next map[string]*pulse) {
	for _, hlink := range w.chainableHubLinks(from.id) {
		if w.expired || (!usedHubs[hlink.id] && w.bridgeHubCount >= maxBridgeHubs) {
			break
		}
		w.bridgeThroughHub(from, hlink.id, hlink.edge.Weight, step, usedHubs, next)
	}
}

func (w *walk) bridgeThroughHub(from pulse, hubID string, wIn float64, step uint8, usedHubs map[string]bool, next map[string]*pulse) {
	deg := w.nonSelfDegree(hubID)
	if deg < 2 || deg > MaxChainedSubjectHubDegree {
		return
	}
	if !usedHubs[hubID] {
		usedHubs[hubID] = true
		w.bridgeHubCount++
	}
	for _, target := range w.hubMemoryLinks(hubID, deg, step) {
		inW := wIn
		if inW < 0 {
			inW = target.rawWeight
		}
		contribution := from.out * w.config.Hebbian.bridgeFactor(inW, target.rawWeight, deg)
		w.deliverBridged(from.via, target.link, contribution, step, next)
	}
}

func (w *walk) chainableHubLinks(id string) []spreadLink {
	links := []spreadLink{}
	scanned := uint64(0)
	limit := min(w.config.Neighborhood.MaxEdgesPerNode, maxDirectCandidates)
	for key := range w.p.adjacency.Value(id).All() {
		if !time.Now().Before(w.deadline) {
			w.expired, w.result.Truncated = true, true
			break
		}
		l := w.p.links.Value(key)
		if l.From == l.To {
			continue
		}
		if scanned == limit {
			w.result.Truncated = true
			break
		}
		scanned++
		other := l.other(id)
		if !w.isChainableSubjectHub(other) || w.bridgedHubs[other] {
			continue
		}
		w.result.EdgesExamined++
		w.result.NodesExamined++
		weight := w.config.Hebbian.linkWeightAt(l, w.now, w.flat)
		links = append(links, spreadLink{other, hitLink{key, l.kind(), weight}})
	}
	return topFanout(links, int(w.config.Hebbian.Fanout))
}

func (w *walk) hubMemoryLinks(hubID string, deg int, step uint8) []bridgedTarget {
	divisor := math.Sqrt(1 + math.Log(1+float64(deg)))
	targets := make([]bridgedTarget, 0, deg)
	for key := range w.p.adjacency.Value(hubID).All() {
		if !time.Now().Before(w.deadline) {
			w.expired, w.result.Truncated = true, true
			break
		}
		l := w.p.links.Value(key)
		if l.From == l.To {
			continue
		}
		w.result.EdgesExamined++
		other := l.other(hubID)
		if contracts.IsSubjectID(numeric(other)) || !w.bridgeTargetEligible(other, step) {
			continue
		}
		raw := w.config.Hebbian.linkWeightAt(l, w.now, w.flat)
		edge := hitLink{key, l.kind(), raw / divisor}
		targets = append(targets, bridgedTarget{spreadLink{other, edge}, raw})
	}
	sort.Slice(targets, func(i, j int) bool { return strongerEdge(targets[i].link.edge, targets[j].link.edge) })
	return targets[:min(len(targets), int(w.config.Hebbian.Fanout))]
}

func (w *walk) deliverBridged(via string, link spreadLink, contribution float64, step uint8, next map[string]*pulse) {
	if contribution <= 0 || contribution < w.config.Hebbian.Threshold {
		return
	}
	node := w.admitBridged(link.id, step)
	if node == nil {
		return
	}
	node.Spread = max(node.Spread, contribution)
	wireDepth := uint8(min(uint64(step), maxSpreadDepth))
	path := spreadPath{via, wireDepth, link.edge, contribution}
	if node.Path == nil || strongerContribution(path, *node.Path) {
		node.Path = &path
	}
	if w.expanded[link.id] {
		return
	}
	carried := pulse{link.id, via, contribution}
	if next[link.id] == nil || strongerPulse(carried, *next[link.id]) {
		next[link.id] = &carried
	}
}

func (w *walk) collectBridgeNext(next map[string]*pulse) []pulse {
	result := make([]pulse, 0, len(next))
	for id, item := range next {
		w.expanded[id] = true
		if w.canReachThreshold(item.out) {
			result = append(result, *item)
		}
	}
	return capFrontier(byOutgoing(result))
}

func (w *walk) isChainableSubjectHub(id string) bool {
	if !contracts.IsSubjectID(numeric(id)) || w.isSeed(id) || !w.p.has(id) {
		return false
	}
	deg := w.nonSelfDegree(id)
	return deg >= 2 && deg <= MaxChainedSubjectHubDegree
}

func (w *walk) eligibleBridgeMemory(id string) bool {
	node := w.nodes[id]
	if node == nil || node.Path == nil {
		return false
	}
	hub, ok := edgeSubjectEndpoint(node.Path.Edge.LinkID)
	if !ok || w.isSeed(hub) {
		return true
	}
	return w.isChainableSubjectHub(hub)
}

func (w *walk) reachedViaSeededSubject(id string) bool {
	node := w.nodes[id]
	if node == nil || node.Path == nil {
		return false
	}
	hub, ok := edgeSubjectEndpoint(node.Path.Edge.LinkID)
	return ok && w.isSeed(hub)
}

func (w *walk) bridgeTargetEligible(other string, step uint8) bool {
	if level, seen := w.levels[other]; seen && level < step {
		return false
	}
	w.result.NodesExamined++
	return w.p.has(other)
}

func (w *walk) canReachThreshold(out float64) bool {
	if out <= 0 {
		return false
	}
	return out*w.config.Hebbian.bridgeFactor(1, 1, 2) >= w.config.Hebbian.Threshold
}

func edgeSubjectEndpoint(linkID string) (string, bool) {
	from, to, ok := strings.Cut(linkID, ":")
	if !ok {
		return "", false
	}
	if contracts.IsSubjectID(numeric(to)) {
		return to, true
	}
	if contracts.IsSubjectID(numeric(from)) {
		return from, true
	}
	return "", false
}

func capFrontier(frontier []pulse) []pulse {
	return frontier[:min(len(frontier), maxBridgeFrontier)]
}

func (w *walk) admitBridged(id string, step uint8) *activated {
	if node := w.nodes[id]; node != nil {
		return node
	}
	node := w.admit(id, step)
	if node != nil {
		node.bridged = true
	}
	return node
}

// capBridgedBelowNonBridged ensures transitive-bridged nodes strictly trail every
// non-bridged surfaceable Layer 3 hit even when downstream callers re-sort by score.
func (w *walk) capBridgedBelowNonBridged() {
	ceiling, hasCeiling, maxBridged := w.bridgedScoreBounds()
	if !hasCeiling || maxBridged <= 0 || maxBridged < ceiling {
		return
	}
	w.compressBridged(ceiling, maxBridged)
}

func (w *walk) bridgedScoreBounds() (float64, bool, float64) {
	threshold := w.config.Hebbian.Threshold
	ceiling, hasCeiling, maxBridged := 0.0, false, 0.0
	for _, node := range w.nodes {
		if node.Total < threshold {
			continue
		}
		if node.bridged {
			maxBridged = max(maxBridged, node.Spread)
			continue
		}
		score, ok := surfaceableScore(node, threshold)
		if ok && (!hasCeiling || score < ceiling) {
			ceiling, hasCeiling = score, true
		}
	}
	return ceiling, hasCeiling, maxBridged
}

func surfaceableScore(node *activated, threshold float64) (float64, bool) {
	if contracts.IsSubjectID(numeric(node.MemoryID)) || node.Path == nil {
		return 0, false
	}
	if node.Support > 0 {
		if node.Cue > 0 && node.Support <= threshold {
			return 0, false
		}
		return node.Support, true
	}
	if node.Cue == 0 && node.Spread > 0 {
		if _, ok := edgeSubjectEndpoint(node.Path.Edge.LinkID); ok {
			return node.Spread, true
		}
	}
	return 0, false
}

func (w *walk) compressBridged(ceiling, maxBridged float64) {
	threshold := w.config.Hebbian.Threshold
	lo, hi, ok := bridgedBand(threshold, ceiling)
	for _, node := range w.nodes {
		if !node.bridged || node.Total < threshold {
			continue
		}
		scaled := math.Nextafter(ceiling, 0)
		if ok {
			scaled = lo + (hi-lo)*(node.Spread/maxBridged)
		}
		node.Spread = scaled
		node.Total = scaled * node.Strength
		if node.Path != nil {
			node.Path.Contribution = scaled
		}
	}
}

func bridgedBand(threshold, ceiling float64) (float64, float64, bool) {
	if ceiling <= threshold {
		return 0, 0, false
	}
	span := ceiling - threshold
	return threshold + 0.01*span, ceiling - 0.01*span, true
}
