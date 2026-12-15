// Package secure owns descriptor-relative private Linux service resources.
package secure

import (
	"os"
	"path/filepath"
	"strings"

	"github.com/mfn/layer3_alm/internal/v2/fault"
	"golang.org/x/sys/unix"
)

type Dir struct{ file *os.File }

func Open(path string) (*Dir, error) {
	if !filepath.IsAbs(path) || len(path) > 4096 || strings.ContainsRune(path, 0) {
		return nil, fault.Unsafe
	}
	fd, err := unix.Open("/", unix.O_RDONLY|unix.O_DIRECTORY|unix.O_CLOEXEC, 0)
	if err != nil {
		return nil, err
	}
	defer func() {
		if fd >= 0 {
			unix.Close(fd)
		}
	}()
	for _, part := range strings.Split(path, "/") {
		if part == "" {
			continue
		}
		next, err := descend(fd, part)
		if err != nil {
			return nil, err
		}
		unix.Close(fd)
		fd = next
	}
	if err := privateDirectory(fd); err != nil {
		return nil, err
	}
	result := &Dir{os.NewFile(uintptr(fd), path)}
	fd = -1
	return result, nil
}

func descend(parent int, name string) (int, error) {
	if name == "." || name == ".." || len(name) > 255 {
		return -1, fault.Unsafe
	}
	fd, err := unix.Openat(parent, name, unix.O_RDONLY|unix.O_DIRECTORY|unix.O_CLOEXEC|unix.O_NOFOLLOW, 0)
	if err == unix.ENOENT {
		if err = unix.Mkdirat(parent, name, 0700); err != nil {
			return -1, err
		}
		if err = unix.Fsync(parent); err != nil {
			return -1, err
		}
		fd, err = unix.Openat(parent, name, unix.O_RDONLY|unix.O_DIRECTORY|unix.O_CLOEXEC|unix.O_NOFOLLOW, 0)
	}
	if err != nil {
		return -1, err
	}
	if err = trustedDirectory(fd); err != nil {
		unix.Close(fd)
		return -1, err
	}
	return fd, nil
}

func trustedDirectory(fd int) error {
	var info unix.Stat_t
	if err := unix.Fstat(fd, &info); err != nil {
		return err
	}
	if info.Uid != 0 && info.Uid != uint32(os.Geteuid()) {
		return fault.Unsafe
	}
	if info.Mode&0022 != 0 && !(info.Uid == 0 && info.Mode&unix.S_ISVTX != 0) {
		return fault.Unsafe
	}
	return nil
}

func privateDirectory(fd int) error {
	var info unix.Stat_t
	if err := unix.Fstat(fd, &info); err != nil {
		return err
	}
	if info.Uid != uint32(os.Geteuid()) || info.Mode&0077 != 0 {
		return fault.Unsafe
	}
	return nil
}

func (d *Dir) Child(name string) (*Dir, error) {
	if !Name(name) {
		return nil, fault.Unsafe
	}
	fd, err := descend(int(d.file.Fd()), name)
	if err != nil {
		return nil, err
	}
	if err := privateDirectory(fd); err != nil {
		unix.Close(fd)
		return nil, err
	}
	return &Dir{os.NewFile(uintptr(fd), name)}, nil
}

func (d *Dir) FD() int      { return int(d.file.Fd()) }
func (d *Dir) Close() error { return d.file.Close() }
func (d *Dir) Sync() error  { return d.file.Sync() }

func Name(name string) bool {
	if len(name) == 0 || len(name) > 128 || strings.Contains(name, "..") {
		return false
	}
	for _, part := range []byte(name) {
		if part >= 'a' && part <= 'z' || part >= 'A' && part <= 'Z' || part >= '0' && part <= '9' || strings.ContainsRune("-._", rune(part)) {
			continue
		}
		return false
	}
	return true
}
