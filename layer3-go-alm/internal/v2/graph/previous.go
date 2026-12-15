package graph

import "slices"

// window is what an experience is linked to besides its own memories: the memories of
// `previous` the pool keeps, each once, in payload order. The coordinator names in it the
// last memory of each of the session's (at most three) experiences before this one; nothing
// here is inferred from times, ids or other links. An arrived memory is never in it (the
// payload is validated so).
func (p *pool) window(previous, arrived []string) []string {
	result := make([]string, 0, len(previous))
	for _, id := range named(previous, arrived) {
		if p.has(id) {
			result = append(result, id)
		}
	}
	return result
}

// named is `previous` without repeats and without arrived memories, in payload order.
func named(previous, arrived []string) []string {
	result := make([]string, 0, len(previous))
	for _, id := range previous {
		if !slices.Contains(arrived, id) && !slices.Contains(result, id) {
			result = append(result, id)
		}
	}
	return result
}
