// Package owner composes layer 3's graph (ids and links) and its local durable owner.
package owner

import (
	"path/filepath"
	"sync"
	"sync/atomic"
	"time"

	"github.com/mfn/layer3_alm/internal/v2/fault"
	"github.com/mfn/layer3_alm/internal/v2/graph"
	"github.com/mfn/layer3_alm/internal/v2/secure"
	"github.com/mfn/layer3_alm/internal/v2/storage"
)

type Engine struct {
	state                                               *graph.State
	journal                                             *storage.Journal
	policy                                              checkpointPolicy
	mutation, barriers, life                            sync.Mutex
	active                                              uint64
	closing, closed                                     bool
	stop, done                                          chan struct{}
	stopOnce                                            sync.Once
	schedulerFailed                                     atomic.Bool
	snapshotFailed                                      atomic.Bool
	dueSince                                            atomic.Int64 // unix ns a merge became due; 0 when none is
	cpu                                                 atomic.Int64
	snapshotSuccesses, snapshotFailures                 atomic.Uint64
	PeerFailures, InternalFailures, RejectedConnections atomic.Uint64
}

func Open(root string, graphConfig graph.Config) (*Engine, error) {
	config := storage.Defaults(filepath.Join(root, "layer3"), root)
	return open(config, graph.CanonicalBytes, graphConfig)
}

func open(config storage.Config, limit uint64, graphConfig graph.Config) (*Engine, error) {
	e, err := assemble(config, limit, graphConfig)
	if err != nil {
		return nil, err
	}
	go e.schedule()
	return e, nil
}

// assemble recovers the store and composes the owner; open then starts its scheduler.
func assemble(config storage.Config, limit uint64, graphConfig graph.Config) (*Engine, error) {
	state := graph.New(limit, graphConfig)
	journal, err := storage.Open(config, state)
	if err != nil {
		return nil, err
	}
	return &Engine{state: state, journal: journal, policy: defaultPolicy(), stop: make(chan struct{}), done: make(chan struct{})}, nil
}

func (e *Engine) enter(deadline time.Time) error {
	if err := secure.Until(&e.life, deadline); err != nil {
		return err
	}
	defer e.life.Unlock()
	if e.closing || e.closed {
		return fault.Closed
	}
	e.active++
	return nil
}

func (e *Engine) leave() { e.life.Lock(); e.active--; e.life.Unlock() }

func (e *Engine) checkOpen(deadline time.Time) error {
	if err := secure.Until(&e.life, deadline); err != nil {
		return err
	}
	defer e.life.Unlock()
	if e.closing || e.closed {
		return fault.Closed
	}
	return nil
}
