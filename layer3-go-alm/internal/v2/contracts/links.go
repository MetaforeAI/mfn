package contracts

// Links is the internal.graph.links payload: the few memories whose links are asked for.
type Links struct {
	MemoryIDs []string `json:"memory_ids"`
	NowUS     *uint64  `json:"now_us,omitempty"`
	Decay     *string  `json:"decay,omitempty"`
}

// A links read names 2..=32 distinct memories, so at most 496 pairs are looked up.
const (
	MinLinkSet = 2
	MaxLinkSet = 32
)

func (l Links) Validate() error {
	if len(l.MemoryIDs) < MinLinkSet || len(l.MemoryIDs) > MaxLinkSet {
		return ErrRecord
	}
	if l.NowUS != nil && *l.NowUS == 0 || !validDecay(l.Decay) {
		return ErrRecord
	}
	seen := map[string]bool{}
	for _, id := range l.MemoryIDs {
		if !ID(id) || seen[id] {
			return ErrRecord
		}
		seen[id] = true
	}
	return nil
}
