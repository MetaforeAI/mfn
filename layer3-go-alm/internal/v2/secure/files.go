package secure

import (
	"crypto/sha256"
	"fmt"
	"io"
	"os"

	"github.com/google/uuid"
	"github.com/mfn/layer3_alm/internal/v2/fault"
	"golang.org/x/sys/unix"
)

func Regular(file *os.File) error {
	var info unix.Stat_t
	if err := unix.Fstat(int(file.Fd()), &info); err != nil {
		return err
	}
	if !plain(&info) {
		return fault.Unsafe
	}
	return nil
}

// plain: a regular file of this user, private, with one link; the only kind of file the
// service writes.
func plain(info *unix.Stat_t) bool {
	return info.Mode&unix.S_IFMT == unix.S_IFREG && info.Mode&0077 == 0 && info.Uid == uint32(os.Geteuid()) && info.Nlink == 1
}

// Plain answers whether name is a plain file, reading the entry without following or opening
// it; an absent name is not.
func (d *Dir) Plain(name string) (bool, error) {
	if !Name(name) {
		return false, fault.Unsafe
	}
	var info unix.Stat_t
	err := unix.Fstatat(d.FD(), name, &info, unix.AT_SYMLINK_NOFOLLOW)
	if err == unix.ENOENT {
		return false, nil
	}
	if err != nil {
		return false, err
	}
	return plain(&info), nil
}

func (d *Dir) File(name string, create bool) (*os.File, error) {
	if !Name(name) {
		return nil, fault.Unsafe
	}
	flags := unix.O_RDWR | unix.O_NONBLOCK | unix.O_CLOEXEC | unix.O_NOFOLLOW
	if create {
		flags |= unix.O_CREAT | unix.O_EXCL
	}
	fd, err := unix.Openat(d.FD(), name, flags, 0600)
	if err != nil {
		return nil, err
	}
	file := os.NewFile(uintptr(fd), name)
	if err := Regular(file); err != nil {
		file.Close()
		return nil, err
	}
	return file, nil
}

func (d *Dir) Read(name string, maximum int64) ([]byte, error) {
	file, err := d.ReadOnly(name)
	if err != nil {
		return nil, err
	}
	defer file.Close()
	info, err := file.Stat()
	if err != nil || info.Size() < 0 || info.Size() > maximum {
		return nil, fault.Corrupt
	}
	data, err := io.ReadAll(io.LimitReader(file, maximum+1))
	if err != nil || int64(len(data)) != info.Size() {
		return nil, fault.Corrupt
	}
	return data, nil
}

func (d *Dir) Atomic(name string, body []byte) error {
	if !Name(name) {
		return fault.Unsafe
	}
	pending := "pending-" + uuid.NewString()
	file, err := d.File(pending, true)
	if err != nil {
		return err
	}
	defer file.Close()
	defer unix.Unlinkat(d.FD(), pending, 0)
	if _, err := file.Write(body); err != nil {
		return err
	}
	if err := file.Sync(); err != nil {
		return err
	}
	if err := unix.Renameat(d.FD(), pending, d.FD(), name); err != nil {
		return err
	}
	return d.Sync()
}

func (d *Dir) Digest(name string) (uint64, [32]byte, error) {
	file, err := d.ReadOnly(name)
	if err != nil {
		return 0, [32]byte{}, err
	}
	defer file.Close()
	hash := sha256.New()
	size, err := io.Copy(hash, file)
	var result [32]byte
	copy(result[:], hash.Sum(nil))
	return uint64(size), result, err
}

func (d *Dir) Names() ([]string, error) {
	fd, err := unix.Openat(d.FD(), ".", unix.O_RDONLY|unix.O_DIRECTORY|unix.O_CLOEXEC, 0)
	if err != nil {
		return nil, err
	}
	file := os.NewFile(uintptr(fd), "directory listing")
	defer file.Close()
	return file.Readdirnames(-1)
}

func (d *Dir) ProcPath(name string) string { return fmt.Sprintf("/proc/self/fd/%d/%s", d.FD(), name) }

func (d *Dir) Remove(name string) error {
	file, err := d.ReadOnly(name)
	if err == unix.ENOENT {
		return nil
	}
	if err != nil {
		return err
	}
	defer file.Close()
	return unix.Unlinkat(d.FD(), name, 0)
}

// Secrets and immutable verification sources may be mounted read-only. Validating
// them must not require write access or alter their bytes/permissions.
func (d *Dir) ReadOnly(name string) (*os.File, error) {
	if !Name(name) {
		return nil, fault.Unsafe
	}
	fd, err := unix.Openat(d.FD(), name, unix.O_RDONLY|unix.O_NONBLOCK|unix.O_CLOEXEC|unix.O_NOFOLLOW, 0)
	if err != nil {
		return nil, err
	}
	file := os.NewFile(uintptr(fd), name)
	if err := Regular(file); err != nil {
		file.Close()
		return nil, err
	}
	return file, nil
}
