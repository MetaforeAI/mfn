package runtime

import (
	"errors"
	"net"
	"os"
	"path/filepath"

	"github.com/mfn/layer3_alm/internal/v2/fault"
	"github.com/mfn/layer3_alm/internal/v2/secure"
	"golang.org/x/sys/unix"
)

type socket struct {
	dir      *secure.Dir
	lock     *os.File
	listener *net.UnixListener
	inode    uint64
}

func openSocket(path string) (*socket, error) {
	dir, err := secure.Open(path)
	if err != nil {
		return nil, err
	}
	s := &socket{dir: dir}
	failed := true
	defer func() {
		if failed {
			s.close()
		}
	}()
	if s.lock, err = dir.Lock("layer3.sock.lock"); err != nil {
		return nil, err
	}
	address := filepath.Join(path, "layer3.sock")
	if len(address) >= 108 {
		return nil, fault.Unsafe
	}
	if err := s.reclaim(address); err != nil {
		return nil, err
	}
	fd, err := unix.Socket(unix.AF_UNIX, unix.SOCK_STREAM|unix.SOCK_CLOEXEC|unix.SOCK_NONBLOCK, 0)
	if err != nil {
		return nil, err
	}
	file := os.NewFile(uintptr(fd), "ALM socket")
	defer file.Close()
	if err := unix.Bind(fd, &unix.SockaddrUnix{Name: address}); err != nil {
		return nil, err
	}
	if s.inode, err = s.socketInode(); err != nil {
		return nil, err
	}
	if err := unix.Fchmodat(dir.FD(), "layer3.sock", 0600, 0); err != nil {
		return nil, err
	}
	if err := unix.Listen(fd, 16); err != nil {
		return nil, err
	}
	listener, err := net.FileListener(file)
	if err != nil {
		return nil, err
	}
	s.listener = listener.(*net.UnixListener)
	s.listener.SetUnlinkOnClose(false)
	failed = false
	return s, nil
}

func (s *socket) socketInode() (uint64, error) {
	var info unix.Stat_t
	if err := unix.Fstatat(s.dir.FD(), "layer3.sock", &info, unix.AT_SYMLINK_NOFOLLOW); err != nil {
		return 0, err
	}
	if info.Mode&unix.S_IFMT != unix.S_IFSOCK || info.Uid != uint32(os.Geteuid()) {
		return 0, fault.Unsafe
	}
	return info.Ino, nil
}

func (s *socket) reclaim(path string) error {
	inode, err := s.socketInode()
	if errors.Is(err, unix.ENOENT) {
		return nil
	}
	if err != nil {
		return err
	}
	fd, err := unix.Socket(unix.AF_UNIX, unix.SOCK_STREAM|unix.SOCK_NONBLOCK|unix.SOCK_CLOEXEC, 0)
	if err != nil {
		return err
	}
	defer unix.Close(fd)
	if err := unix.Connect(fd, &unix.SockaddrUnix{Name: path}); err != unix.ECONNREFUSED {
		return fault.Locked
	}
	return s.unlink(inode)
}

func (s *socket) unlink(expected uint64) error {
	actual, err := s.socketInode()
	if errors.Is(err, unix.ENOENT) {
		return nil
	}
	if err != nil {
		return err
	}
	if actual != expected {
		return fault.Unsafe
	}
	return unix.Unlinkat(s.dir.FD(), "layer3.sock", 0)
}

func (s *socket) close() error {
	if s.listener != nil {
		s.listener.Close()
	}
	var err error
	if s.inode != 0 {
		err = s.unlink(s.inode)
	}
	if s.lock != nil {
		s.lock.Close()
	}
	if s.dir != nil {
		s.dir.Close()
	}
	return err
}
