package graph

import (
	"sort"
	"time"

	"github.com/mfn/layer3_alm/internal/v2/contracts"
	"github.com/mfn/layer3_alm/internal/v2/fault"
	"github.com/mfn/layer3_alm/internal/v2/jsonx"
)

func (s *State) Pool(name string, deadline time.Time) ([]byte, error) {
	tx, err := s.Begin(deadline)
	if err != nil {
		return nil, err
	}
	defer tx.Close()
	p, err := tx.pool(name)
	if err != nil {
		return nil, err
	}
	return jsonx.Encode(p.descriptor, jsonx.MaxBytes)
}

func (s *State) Pools(page contracts.Page, deadline time.Time) ([]byte, error) {
	tx, err := s.Begin(deadline)
	if err != nil {
		return nil, err
	}
	defer tx.Close()
	selected := make([]string, 0, page.TopK+1)
	for name := range s.pools.All() {
		if !time.Now().Before(deadline) {
			return nil, fault.Deadline
		}
		if page.After != nil && name <= *page.After {
			continue
		}
		index := sort.SearchStrings(selected, name)
		if index > int(page.TopK) {
			continue
		}
		selected = append(selected, "")
		copy(selected[index+1:], selected[index:])
		selected[index] = name
		if len(selected) > int(page.TopK)+1 {
			selected = selected[:page.TopK+1]
		}
	}
	var next *string
	if len(selected) > int(page.TopK) {
		selected = selected[:page.TopK]
		value := selected[len(selected)-1]
		next = &value
	}
	return jsonx.Encode(struct {
		Pools     []string `json:"pools"`
		NextAfter *string  `json:"next_cursor"`
	}{selected, next}, jsonx.MaxBytes)
}

// Stats counts pools, nodes and links (traces included) and the charged canonical bytes.
func (s *State) Stats(deadline time.Time) (map[string]uint64, error) {
	tx, err := s.Begin(deadline)
	if err != nil {
		return nil, err
	}
	defer tx.Close()
	result := map[string]uint64{"pools": uint64(s.pools.Len()), "nodes": 0, "associations": 0, "canonical_bytes": s.used, "canonical_limit": s.limit}
	for _, p := range s.pools.All() {
		result["nodes"] += uint64(p.nodes.Len())
		result["associations"] += uint64(p.links.Len())
	}
	return result, nil
}
