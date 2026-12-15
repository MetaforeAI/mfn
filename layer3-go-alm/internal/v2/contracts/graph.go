package contracts

// Seed is one cue: a memory and its cue activation in (0, 1].
type Seed struct {
	MemoryID string  `json:"memory_id"`
	Cue      float64 `json:"cue"`
}

// Decay modes accepted on internal.graph.neighborhood and internal.graph.links.
const (
	DecayDefault = "default"
	DecayFlat    = "flat"
)

// FlatDecay reports whether an optional decay mode selects unattenuated ("flat") reads.
func FlatDecay(mode *string) bool {
	return mode != nil && *mode == DecayFlat
}

func validDecay(mode *string) bool {
	return mode == nil || member(*mode, DecayDefault, DecayFlat)
}

// Neighborhood is the internal.graph.neighborhood (spreading activation) payload after
// defaults. Depth, fanout, decay and the threshold are ALM configuration (hebbian).
type Neighborhood struct {
	Seeds    []Seed  `json:"seeds"`
	MaxNodes uint64  `json:"max_nodes"`
	NowUS    *uint64 `json:"now_us,omitempty"`
	Decay    *string `json:"decay,omitempty"`
}

// MaxSeeds bounds the cue set of one spread.
const MaxSeeds = 64

func DefaultNeighborhood() Neighborhood {
	return Neighborhood{Seeds: []Seed{}, MaxNodes: 256}
}

func (n Neighborhood) Validate() error {
	if len(n.Seeds) == 0 || len(n.Seeds) > MaxSeeds || n.MaxNodes == 0 || n.MaxNodes > 256 {
		return ErrRecord
	}
	if n.NowUS != nil && *n.NowUS == 0 || !validDecay(n.Decay) {
		return ErrRecord
	}
	seen := map[string]bool{}
	for _, seed := range n.Seeds {
		if !ID(seed.MemoryID) || seen[seed.MemoryID] || !unitInterval(seed.Cue) {
			return ErrRecord
		}
		seen[seed.MemoryID] = true
	}
	return nil
}

// Session is the experience's session, as in turn.ingest.
type Session struct {
	Kind string `json:"kind"`
	ID   string `json:"id"`
}

// Fired is a memory layer 1 already held that fired with the experience.
type Fired struct {
	MemoryID   string  `json:"memory_id"`
	Activation float64 `json:"activation"`
}

// SubjectIDBase starts the reserved subject-hub ID range [2^62, 2^64).
const SubjectIDBase uint64 = 1 << 62

// IsSubjectID reports whether id lies in the reserved subject-hub range [2^62, 2^64).
func IsSubjectID(id uint64) bool { return id >= SubjectIDBase }

// SubjectID is a canonical positive decimal u64 string in [SubjectIDBase, 2^64).
func SubjectID(text string) bool {
	value, ok := positive(text)
	return ok && IsSubjectID(value)
}

// SubjectBinding links one arrived memory to subject hub IDs in [SubjectIDBase, 2^64).
type SubjectBinding struct {
	MemoryID   string   `json:"memory_id"`
	SubjectIDs []string `json:"subject_ids"`
}

// Observe is the internal.experience.observe payload: memory ids only, never a memory.
type Observe struct {
	OccurredAtUS uint64           `json:"occurred_at_us"`
	Session      Session          `json:"session"`
	Arrived      []string         `json:"arrived"`
	Previous     []string         `json:"previous"`
	Fired        []Fired          `json:"fired"`
	Subjects     []SubjectBinding `json:"subjects,omitempty"`
}

// Observe bounds: arrived 1..4, previous 0..3, fired 0..32, subjects 0..12 per arrived memory.
const (
	MaxArrived           = 4
	MaxPrevious          = 3
	MaxFired             = 32
	MaxSubjectsPerMemory = 12
)

// MaxObserveLeadUS bounds how far occurred_at_us may lead the owner's clock.
const MaxObserveLeadUS = 300_000_000

// ValidateAt refuses an experience more than MaxObserveLeadUS ahead of nowUS: potentiation
// keeps max(last, occurred) and decay is idle until then, so it would freeze decay.
func (o Observe) ValidateAt(nowUS uint64) error {
	if o.OccurredAtUS > nowUS && o.OccurredAtUS-nowUS > MaxObserveLeadUS {
		return ErrRecord
	}
	return nil
}

func (o Observe) Validate() error {
	if !member(o.Session.Kind, "chat", "room", "scene", "feed") || !Identifier(o.Session.ID) {
		return ErrRecord
	}
	if len(o.Arrived) == 0 || len(o.Arrived) > MaxArrived || len(o.Previous) > MaxPrevious || len(o.Fired) > MaxFired {
		return ErrRecord
	}
	arrived := map[string]bool{}
	for _, id := range o.Arrived {
		if !ID(id) || arrived[id] {
			return ErrRecord
		}
		arrived[id] = true
	}
	for _, id := range o.Previous {
		if !ID(id) || arrived[id] {
			return ErrRecord
		}
	}
	if err := validFired(o.Fired, arrived); err != nil {
		return err
	}
	return validSubjects(o.Subjects, arrived)
}

// validFired: distinct valid ids, none arrived, each activation in (0, 1].
func validFired(items []Fired, arrived map[string]bool) error {
	seen := map[string]bool{}
	for _, item := range items {
		if !ID(item.MemoryID) || arrived[item.MemoryID] || seen[item.MemoryID] || !unitInterval(item.Activation) {
			return ErrRecord
		}
		seen[item.MemoryID] = true
	}
	return nil
}

// validSubjects: at most len(arrived) distinct arrived memory_ids, each bound to <= 12 unique subject IDs >= SubjectIDBase.
func validSubjects(bindings []SubjectBinding, arrived map[string]bool) error {
	if len(bindings) > len(arrived) {
		return ErrRecord
	}
	seen := map[string]bool{}
	for _, binding := range bindings {
		if !arrived[binding.MemoryID] || seen[binding.MemoryID] {
			return ErrRecord
		}
		seen[binding.MemoryID] = true
		if err := validSubjectIDs(binding.SubjectIDs, arrived); err != nil {
			return err
		}
	}
	return nil
}

func validSubjectIDs(ids []string, arrived map[string]bool) error {
	if len(ids) > MaxSubjectsPerMemory {
		return ErrRecord
	}
	seen := map[string]bool{}
	for _, id := range ids {
		if !SubjectID(id) || seen[id] || arrived[id] {
			return ErrRecord
		}
		seen[id] = true
	}
	return nil
}
