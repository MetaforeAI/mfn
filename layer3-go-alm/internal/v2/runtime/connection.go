package runtime

import (
	"encoding/binary"
	"io"
	"net"
	"os"
	"time"

	"golang.org/x/sys/unix"
)

func sameUID(conn *net.UnixConn) bool {
	raw, err := conn.SyscallConn()
	if err != nil {
		return false
	}
	allowed := false
	if raw.Control(func(fd uintptr) {
		peer, err := unix.GetsockoptUcred(int(fd), unix.SOL_SOCKET, unix.SO_PEERCRED)
		allowed = err == nil && peer.Uid == uint32(os.Geteuid())
	}) != nil {
		return false
	}
	return allowed
}

func (s *server) connection(conn *net.UnixConn) {
	defer s.finished(conn)
	defer func() {
		if recover() != nil {
			s.engine.RuntimeFailure()
		}
	}()
	if err := s.converse(conn); err != nil && err != io.EOF && !s.stopping.Load() {
		s.engine.PeerFailures.Add(1)
	}
}

func (s *server) converse(conn *net.UnixConn) error {
	var decoder decoder
	idle := time.Now().Add(5 * time.Second)
	buffer := make([]byte, 64*1024)
	for !s.stopping.Load() {
		deadline := idle
		if !decoder.first.IsZero() {
			deadline = decoder.first.Add(5 * time.Second)
		}
		if err := conn.SetReadDeadline(deadline); err != nil {
			return err
		}
		count, err := conn.Read(buffer)
		if err != nil {
			return err
		}
		received := time.Now()
		for offset := 0; offset < count && !s.stopping.Load(); {
			body, first, consumed, err := decoder.push(buffer[offset:count], received, time.Now())
			if err != nil {
				return err
			}
			offset += consumed
			if body == nil {
				continue
			}
			if err := s.handle(conn, body, first); err != nil {
				return err
			}
			idle = time.Now().Add(5 * time.Second)
		}
	}
	return nil
}

func (s *server) handle(conn *net.UnixConn, body []byte, first time.Time) error {
	reply, deadline, err := s.engine.Exchange(body, first)
	if err != nil {
		return err
	}
	if err := conn.SetWriteDeadline(deadline); err != nil {
		return err
	}
	var header [4]byte
	binary.LittleEndian.PutUint32(header[:], uint32(len(reply)))
	if err := writeAll(conn, header[:]); err != nil {
		return err
	}
	return writeAll(conn, reply)
}

func writeAll(conn *net.UnixConn, bytes []byte) error {
	for len(bytes) != 0 {
		n, err := conn.Write(bytes)
		if err != nil {
			return err
		}
		if n == 0 {
			return io.ErrShortWrite
		}
		bytes = bytes[n:]
	}
	return nil
}
