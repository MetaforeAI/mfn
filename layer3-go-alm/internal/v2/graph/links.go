package graph

import (
	"math"
	"strconv"

	"github.com/mfn/layer3_alm/internal/v2/contracts"
)

// Link kinds: a pair of memories that were active together, and a node's own trace
// (its strength s_i = w_ii, the only self-link). Neither has a direction.
const (
	togetherKind = "together"
	traceKind    = "trace"
)

// Link is everything layer 3 keeps besides node ids. A pair is stored once with From
// numerically below To; a trace has From == To. Sequence is the journal sequence of the
// mutation that last wrote it.
type Link struct {
	From                string  `json:"from"`
	To                  string  `json:"to"`
	Weight              float64 `json:"weight"`
	Potentiations       uint64  `json:"potentiations"`
	LastPotentiatedAtUS uint64  `json:"last_potentiated_at_us"`
	Sequence            uint64  `json:"sequence"`
}

func linkKey(from, to string) string { return from + ":" + to }

func (l Link) key() string { return linkKey(l.From, l.To) }

func (l Link) kind() string {
	if l.From == l.To {
		return traceKind
	}
	return togetherKind
}

// other is the endpoint that is not id.
func (l Link) other(id string) string {
	if l.From == id {
		return l.To
	}
	return l.From
}

// numeric is a valid memory id's value; callers validate ids first.
func numeric(id string) uint64 { value, _ := strconv.ParseUint(id, 10, 64); return value }

// ordered puts a pair in numeric order: a link has no direction.
func ordered(a, b string) (string, string) {
	if numeric(b) < numeric(a) {
		return b, a
	}
	return a, b
}

// validLink: valid ids in numeric order, a weight in (0, 1], potentiated at least once.
func validLink(l Link) bool {
	if !contracts.ID(l.From) || !contracts.ID(l.To) || numeric(l.To) < numeric(l.From) {
		return false
	}
	return !math.IsNaN(l.Weight) && l.Weight > 0 && l.Weight <= 1 && l.Potentiations != 0 && l.Sequence != 0
}
