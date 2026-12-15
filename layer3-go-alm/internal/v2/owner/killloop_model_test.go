package owner

// The kill loop's workload and model (independent QA, branch qa/l13): a deterministic script of
// observes and deletes over 18 ids, and the potentiation it must leave.

import (
	"math"
	"math/rand"
	"slices"
	"strconv"
	"testing"

	"github.com/mfn/layer3_alm/internal/v2/contracts"
)

const qaUniverse = 18

func qaID(i int) string { return strconv.Itoa(100 + i) }

type qaOp struct {
	del      int // >= 0: delete this id
	arrived  []int
	previous []int // the experience's previous memories, oldest first
}

// qaScript is operation n of the workload: deterministic, so the parent can replay it.
func qaScript(n int) qaOp {
	r := rand.New(rand.NewSource(int64(n)*7919 + 13))
	if r.Intn(100) < 22 {
		return qaOp{del: r.Intn(qaUniverse)}
	}
	perm := r.Perm(qaUniverse)
	arrived := perm[:1+r.Intn(4)]
	previous := perm[len(arrived) : len(arrived)+r.Intn(4)]
	return qaOp{del: -1, arrived: arrived, previous: previous}
}

type qaModel struct {
	nodes map[int]bool
	links map[[2]int]float64
}

func newQAModel() *qaModel { return &qaModel{nodes: map[int]bool{}, links: map[[2]int]float64{}} }

func (m *qaModel) clone() *qaModel {
	c := newQAModel()
	for k, v := range m.nodes {
		c.nodes[k] = v
	}
	for k, v := range m.links {
		c.links[k] = v
	}
	return c
}

func (m *qaModel) potentiate(a, b int, product float64) {
	if a > b {
		a, b = b, a
	}
	w, ok := m.links[[2]int{a, b}]
	if !ok {
		w = 0.1
		if a == b {
			w = 1
		}
	}
	m.links[[2]int{a, b}] = math.Min(1, w+0.2*product*(1-w))
}

func (m *qaModel) apply(op qaOp) {
	if op.del >= 0 {
		delete(m.nodes, op.del)
		for k := range m.links {
			if k[0] == op.del || k[1] == op.del {
				delete(m.links, k)
			}
		}
		return
	}
	window := m.window(op)
	for _, id := range op.arrived {
		m.nodes[id] = true
		m.potentiate(id, id, 1)
	}
	for i, a := range op.arrived {
		for _, b := range op.arrived[i+1:] {
			m.potentiate(a, b, 1)
		}
	}
	for _, a := range op.arrived {
		for _, b := range window {
			m.potentiate(a, b, 1)
		}
	}
}

// window is layer 3's: the previous memories it keeps, each once.
func (m *qaModel) window(op qaOp) []int {
	kept := []int{}
	for _, id := range op.previous {
		if m.nodes[id] && !slices.Contains(kept, id) {
			kept = append(kept, id)
		}
	}
	return kept
}

func qaRequest(t *testing.T, op qaOp, t0 uint64) (string, string, any) {
	if op.del >= 0 {
		return "memory.delete", "a", contracts.MemoryRef{MemoryID: qaID(op.del)}
	}
	value := contracts.Observe{OccurredAtUS: t0, Session: contracts.Session{Kind: "chat", ID: "s1"}, Previous: []string{}, Fired: []contracts.Fired{}}
	for _, id := range op.arrived {
		value.Arrived = append(value.Arrived, qaID(id))
	}
	for _, id := range op.previous {
		value.Previous = append(value.Previous, qaID(id))
	}
	return "internal.experience.observe", "a", value
}
