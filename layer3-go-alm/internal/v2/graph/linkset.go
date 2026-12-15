package graph

import (
	"sort"
	"time"

	"github.com/mfn/layer3_alm/internal/v2/contracts"
	"github.com/mfn/layer3_alm/internal/v2/jsonx"
)

// setLink is one together link between two memories of a links read, from < to
// numerically, its weight decayed at read time.
type setLink struct {
	From   string  `json:"from"`
	To     string  `json:"to"`
	Weight float64 `json:"weight"`
}

type linkSetResult struct {
	Links []setLink `json:"links"`
}

// Links answers every together link whose two ends are both in the set, each looked up by
// its key (at most 496 pairs; no adjacency is scanned). An id not kept simply has no links.
// It writes and potentiates nothing; weights decay at now exactly as the spread reads them.
func (s *State) Links(name string, q contracts.Links, now uint64, deadline time.Time) ([]byte, error) {
	tx, err := s.Begin(deadline)
	if err != nil {
		return nil, err
	}
	defer tx.Close()
	p, err := tx.pool(name)
	if err != nil {
		return nil, err
	}
	flat := contracts.FlatDecay(q.Decay)
	result := linkSetResult{Links: []setLink{}}
	for index, id := range q.MemoryIDs {
		result.Links = s.linksFrom(p, id, q.MemoryIDs[index+1:], now, flat, result.Links)
	}
	sort.Slice(result.Links, func(i, j int) bool { return setLinkFirst(result.Links[i], result.Links[j]) })
	return jsonx.Encode(result, jsonx.MaxBytes)
}

// linksFrom appends the links between id and each of others that the pool keeps. Ids are
// distinct, so no pair is a trace.
func (s *State) linksFrom(p *pool, id string, others []string, now uint64, flat bool, links []setLink) []setLink {
	for _, other := range others {
		from, to := ordered(id, other)
		if l, ok := p.links.Get(linkKey(from, to)); ok {
			links = append(links, setLink{from, to, s.config.Hebbian.linkWeightAt(l, now, flat)})
		}
	}
	return links
}

func setLinkFirst(left, right setLink) bool {
	if left.From != right.From {
		return numeric(left.From) < numeric(right.From)
	}
	return numeric(left.To) < numeric(right.To)
}
