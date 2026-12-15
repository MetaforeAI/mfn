package runtime

import (
	"context"
	"errors"
	"net"
	"sync"
	"sync/atomic"
	"time"

	"github.com/mfn/layer3_alm/internal/v2/fault"
	"github.com/mfn/layer3_alm/internal/v2/owner"
)

type server struct {
	engine      *owner.Engine
	socket      *socket
	mu          sync.Mutex
	connections map[*net.UnixConn]struct{}
	wg          sync.WaitGroup
	stopping    atomic.Bool
}

func Run(ctx context.Context, config Config) error {
	engine, err := owner.Open(config.Data, config.Graph)
	if err != nil {
		return err
	}
	socket, err := openSocket(config.Runtime)
	if err != nil {
		engine.Close(time.Now().Add(30 * time.Second))
		return err
	}
	s := &server{engine: engine, socket: socket, connections: map[*net.UnixConn]struct{}{}}
	serveErr := s.accept(ctx)
	deadline := time.Now().Add(30 * time.Second)
	drainErr := s.drain(deadline)
	socketErr := socket.close()
	ownerErr := engine.Close(deadline)
	return errors.Join(serveErr, drainErr, socketErr, ownerErr)
}

func (s *server) accept(ctx context.Context) error {
	for ctx.Err() == nil {
		if s.engine.Failed() {
			return fault.WriterFailed
		}
		if err := s.socket.listener.SetDeadline(time.Now().Add(50 * time.Millisecond)); err != nil {
			return err
		}
		conn, err := s.socket.listener.AcceptUnix()
		if err != nil {
			if temporary, ok := err.(net.Error); ok && temporary.Timeout() {
				continue
			}
			return err
		}
		if !sameUID(conn) || !s.admit(conn) {
			s.engine.RejectedConnections.Add(1)
			conn.Close()
			continue
		}
		s.wg.Add(1)
		go s.connection(conn)
	}
	return nil
}

func (s *server) admit(conn *net.UnixConn) bool {
	s.mu.Lock()
	defer s.mu.Unlock()
	if len(s.connections) == 16 {
		return false
	}
	s.connections[conn] = struct{}{}
	return true
}

func (s *server) finished(conn *net.UnixConn) {
	conn.Close()
	s.mu.Lock()
	delete(s.connections, conn)
	s.mu.Unlock()
	s.wg.Done()
}

func (s *server) drain(deadline time.Time) error {
	s.stopping.Store(true)
	if err := s.engine.StartShutdown(deadline); err != nil {
		return err
	}
	s.mu.Lock()
	for conn := range s.connections {
		conn.SetReadDeadline(time.Now())
	}
	s.mu.Unlock()
	done := make(chan struct{})
	go func() { s.wg.Wait(); close(done) }()
	timer := time.NewTimer(max(0, time.Until(deadline)))
	defer timer.Stop()
	select {
	case <-done:
		return nil
	case <-timer.C:
		return fault.Deadline
	}
}
