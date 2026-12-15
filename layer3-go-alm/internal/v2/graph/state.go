// Package graph keeps layer 3's mapping: memory ids (nodes) and the weighted links between
// them. It never holds a memory's content, embedding, tags, metadata or retention.
package graph

import (
	"sync"
	"time"

	"github.com/mfn/layer3_alm/internal/v2/contracts"
	"github.com/mfn/layer3_alm/internal/v2/fault"
	"github.com/mfn/layer3_alm/internal/v2/index"
	"github.com/mfn/layer3_alm/internal/v2/secure"
)

// CanonicalBytes bounds the charged size of every pool, node and link together.
const CanonicalBytes = 1024 * 1024 * 1024

// Charges per kept item; they bound growth and are not claims of measured RSS.
const (
	stateBytes = 1024
	poolBytes  = 4096
	nodeBase   = 64
	linkBase   = 128
)

type pool struct {
	descriptor contracts.Descriptor
	nodes      *index.Table[bool]
	links      *index.Table[Link]
	adjacency  *index.Table[*index.Table[bool]] // node id -> keys of the links touching it
	bytes      uint64
}

type State struct {
	mu          sync.Mutex
	pools       *index.Table[*pool]
	used, limit uint64
	config      Config
}

func New(limit uint64, config Config) *State {
	return &State{pools: index.New[*pool](), limit: limit, used: stateBytes, config: config}
}

type Tx struct {
	state    *State
	deadline time.Time
}

func (s *State) Begin(deadline time.Time) (*Tx, error) {
	if err := secure.Until(&s.mu, deadline); err != nil {
		return nil, err
	}
	return &Tx{state: s, deadline: deadline}, nil
}
func (tx *Tx) Close() { tx.state.mu.Unlock() }

type Prepared struct {
	Apply   func()
	Payload []byte
	Result  []byte // operation-specific response; nil keeps the stable target
}

func (tx *Tx) pool(name string) (*pool, error) {
	p, ok := tx.state.pools.Get(name)
	if !ok {
		return nil, fault.NotFound
	}
	return p, nil
}

func (tx *Tx) replacement(old, next uint64) (uint64, error) {
	if old > tx.state.used {
		return 0, fault.Corrupt
	}
	used := tx.state.used - old
	if used > tx.state.limit || next > tx.state.limit-used {
		return 0, fault.Capacity
	}
	return used + next, nil
}

func newPool(d contracts.Descriptor) *pool {
	return &pool{descriptor: d, nodes: index.New[bool](), links: index.New[Link](), adjacency: index.New[*index.Table[bool]](), bytes: poolBytes}
}

func (p *pool) has(id string) bool { return p.nodes.Value(id) }

func nodeBytes(id string) uint64 { return nodeBase + uint64(len(id)) }

func linkBytes(l Link) uint64 { return linkBase + uint64(len(l.From)+len(l.To)) }
