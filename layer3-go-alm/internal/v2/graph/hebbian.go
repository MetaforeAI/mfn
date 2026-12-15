package graph

import "math"

// Hebbian state. Every link weight, a node's trace included, decays lazily with time
// since its last potentiation, x·2^(−Δt/τ), down to the floor and never below its stored
// value when that is already at or under the floor. Nothing is written by decay;
// potentiation is the only write.

// usPerSecond converts the configured half-life to microseconds.
const usPerSecond = 1e6

func (h HebbianConfig) decay(value float64, since, now uint64) float64 {
	if now <= since || value <= h.Floor {
		return value
	}
	elapsed := float64(now-since) / (float64(h.HalfLifeSeconds) * usPerSecond)
	return math.Max(h.Floor, value*math.Exp2(-elapsed))
}

// potentiate applies w += η·product·(1 − w); product is in (0, 1].
func (h HebbianConfig) potentiate(weight, product float64) float64 {
	return math.Min(1, weight+h.Eta*product*(1-weight))
}

// linkWeight is a link's decayed weight at now.
func (h HebbianConfig) linkWeight(l Link, now uint64) float64 {
	return h.decay(l.Weight, l.LastPotentiatedAtUS, now)
}

// linkWeightAt returns l.Weight directly when flat is true, skipping time decay.
func (h HebbianConfig) linkWeightAt(l Link, now uint64, flat bool) float64 {
	if flat {
		return l.Weight
	}
	return h.linkWeight(l, now)
}

// strength is a node's trace s_i at now, returned unattenuated when flat is true. Every
// kept node has a trace: the observation that first names an id writes it.
func (h HebbianConfig) strength(p *pool, id string, now uint64, flat bool) float64 {
	if trace, ok := p.links.Get(linkKey(id, id)); ok {
		return h.linkWeightAt(trace, now, flat)
	}
	return h.Floor
}
