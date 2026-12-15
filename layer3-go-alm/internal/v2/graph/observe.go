package graph

import (
	"math"
	"sort"
	"time"

	"github.com/mfn/layer3_alm/internal/v2/contracts"
	"github.com/mfn/layer3_alm/internal/v2/jsonx"
)

type observeSkip struct {
	FromMemoryID string `json:"from_memory_id"`
	ToMemoryID   string `json:"to_memory_id"`
	Reason       string `json:"reason"`
}

type observePair struct {
	From string `json:"from"`
	To   string `json:"to"`
}

// observeResult: applied counts the pair links of the experience; skipped names the ones a
// retried operation no longer finds; sequence is the admitted journal sequence; together
// lists the ordered pair links potentiated (or still present on a retry).
type observeResult struct {
	Applied  uint64        `json:"applied"`
	Skipped  []observeSkip `json:"skipped"`
	Sequence uint64        `json:"sequence,omitempty"`
	Together []observePair `json:"together"`
}

func sortObservePairs(items []observePair) {
	sort.Slice(items, func(i, j int) bool {
		if items[i].From != items[j].From {
			return numeric(items[i].From) < numeric(items[j].From)
		}
		return numeric(items[i].To) < numeric(items[j].To)
	})
}

// observePlan accumulates one experience's potentiations; every pair is distinct, so each
// link is visited once.
type observePlan struct {
	p            *pool
	hebbian      HebbianConfig
	occurredAtUS uint64
	sequence     uint64
	links        []Link
}

// pairs: every two arrived memories, then each arrived memory with each of `with` (the
// previous memories). Previous memories are not linked to each other here.
func pairs(arrived, with []string) [][2]string {
	result := make([][2]string, 0, len(arrived)*(len(arrived)-1)/2+len(arrived)*len(with))
	for i, left := range arrived {
		for _, right := range arrived[i+1:] {
			result = append(result, [2]string{left, right})
		}
	}
	for _, left := range arrived {
		for _, right := range with {
			result = append(result, [2]string{left, right})
		}
	}
	return result
}

func subjectNodes(bindings []contracts.SubjectBinding) []string {
	if len(bindings) == 0 {
		return nil
	}
	seen := map[string]bool{}
	result := []string{}
	for _, binding := range bindings {
		result = appendUnique(result, seen, binding.SubjectIDs)
	}
	return result
}

func appendUnique(result []string, seen map[string]bool, ids []string) []string {
	for _, id := range ids {
		if !seen[id] {
			seen[id] = true
			result = append(result, id)
		}
	}
	return result
}

func observeNodes(arrived, window, subjects []string) []string {
	ids := make([]string, 0, len(arrived)+len(window)+len(subjects))
	ids = append(ids, arrived...)
	ids = append(ids, window...)
	if len(subjects) == 0 {
		return ids
	}
	seen := make(map[string]bool, len(ids))
	for _, id := range ids {
		seen[id] = true
	}
	return appendUnique(ids, seen, subjects)
}

func observePairs(arrived, with []string, bindings []contracts.SubjectBinding) [][2]string {
	result := pairs(arrived, with)
	if len(bindings) == 0 {
		return result
	}
	seen := make(map[string]bool, len(result))
	for _, pair := range result {
		seen[linkKey(ordered(pair[0], pair[1]))] = true
	}
	for _, binding := range bindings {
		result = appendSubjectPairs(result, seen, binding)
	}
	return result
}

func appendSubjectPairs(result [][2]string, seen map[string]bool, binding contracts.SubjectBinding) [][2]string {
	for _, sid := range binding.SubjectIDs {
		key := linkKey(ordered(binding.MemoryID, sid))
		if !seen[key] {
			seen[key] = true
			result = append(result, [2]string{binding.MemoryID, sid})
		}
	}
	return result
}

// prepareObserve links the experience's memories to each other, to the previous memories
// the pool keeps (previous.go), and to any bound subject hubs, all with product 1.
func (tx *Tx) prepareObserve(name string, value contracts.Observe, identity contracts.ReceiptIdentity, now uint64) (Prepared, error) {
	if err := value.ValidateAt(now); err != nil {
		return Prepared{}, err
	}
	p, err := tx.pool(name)
	if err != nil {
		return Prepared{}, err
	}
	plan := observePlan{p: p, hebbian: tx.state.config.Hebbian, occurredAtUS: value.OccurredAtUS, sequence: identity.Sequence}
	window := p.window(value.Previous, value.Arrived)
	for _, id := range value.Arrived {
		plan.visit(id, id, 1)
	}
	subjects := subjectNodes(value.Subjects)
	for _, id := range subjects {
		plan.visit(id, id, 1)
	}
	together := observePairs(value.Arrived, window, value.Subjects)
	formed := make([]observePair, 0, len(together))
	for _, pair := range together {
		plan.visit(pair[0], pair[1], 1)
		from, to := ordered(pair[0], pair[1])
		formed = append(formed, observePair{From: from, To: to})
	}
	sortObservePairs(formed)
	ids := observeNodes(value.Arrived, window, subjects)
	prepared, err := tx.prepareEffect(observed(name, ids, plan.links))
	if err != nil {
		return Prepared{}, err
	}
	prepared.Result, err = jsonx.Encode(observeResult{
		Applied:  uint64(len(together)),
		Skipped:  []observeSkip{},
		Sequence: identity.Sequence,
		Together: formed,
	}, jsonx.MaxBytes)
	return prepared, err
}

// visit potentiates the link a–b (a trace when a == b) with product: decayed to the
// experience's time, then w += η·product·(1 − w).
func (r *observePlan) visit(a, b string, product float64) {
	from, to := ordered(a, b)
	key := linkKey(from, to)
	record, exists := r.p.links.Get(key)
	if !exists {
		record = r.fresh(from, to)
	}
	current := r.hebbian.decay(record.Weight, record.LastPotentiatedAtUS, r.occurredAtUS)
	record.Weight = r.hebbian.potentiate(current, product)
	if record.Potentiations < math.MaxUint64 {
		record.Potentiations++
	}
	record.LastPotentiatedAtUS = max(record.LastPotentiatedAtUS, r.occurredAtUS)
	record.Sequence = r.sequence
	r.links = append(r.links, record)
}

// fresh is a never-potentiated link: a pair starts at the floor, a trace at 1, both at the
// experience's time.
func (r *observePlan) fresh(from, to string) Link {
	weight := r.hebbian.Floor
	if from == to {
		weight = 1
	}
	return Link{From: from, To: to, Weight: weight, LastPotentiatedAtUS: r.occurredAtUS}
}

// ObserveResult answers a retried operation_id from current state, for the pairs the request
// names (every two arrived memories, each arrived memory with each distinct previous one):
// each whose link exists now is applied; each other is skipped, `missing_endpoint` when an
// end is not kept now (deleted since, or never kept), `deleted` when both are.
func (s *State) ObserveResult(name string, value contracts.Observe, deadline time.Time) ([]byte, error) {
	return s.ObserveResultAt(name, value, 0, deadline)
}

// ObserveResultAt answers a retried operation_id with its admitted journal sequence.
func (s *State) ObserveResultAt(name string, value contracts.Observe, sequence uint64, deadline time.Time) ([]byte, error) {
	tx, err := s.Begin(deadline)
	if err != nil {
		return nil, err
	}
	defer tx.Close()
	p, err := tx.pool(name)
	if err != nil {
		return nil, err
	}
	result := observeResult{Skipped: []observeSkip{}, Sequence: sequence, Together: []observePair{}}
	for _, pair := range observePairs(value.Arrived, named(value.Previous, value.Arrived), value.Subjects) {
		from, to := ordered(pair[0], pair[1])
		if _, ok := p.links.Get(linkKey(from, to)); ok {
			result.Applied++
			result.Together = append(result.Together, observePair{From: from, To: to})
			continue
		}
		reason := "deleted"
		if !p.has(from) || !p.has(to) {
			reason = "missing_endpoint"
		}
		result.Skipped = append(result.Skipped, observeSkip{from, to, reason})
	}
	sortObservePairs(result.Together)
	return jsonx.Encode(result, jsonx.MaxBytes)
}
