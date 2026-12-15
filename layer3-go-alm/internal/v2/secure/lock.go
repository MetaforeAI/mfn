package secure

import (
	"os"
	"sync"
	"time"

	"github.com/mfn/layer3_alm/internal/v2/fault"
	"golang.org/x/sys/unix"
)

type Locker interface {
	TryLock() bool
	Unlock()
}

func Until(m Locker, deadline time.Time) error {
	for time.Now().Before(deadline) {
		if m.TryLock() {
			return nil
		}
		time.Sleep(min(250*time.Microsecond, time.Until(deadline)))
	}
	return fault.Deadline
}

// LockFile opens (creating it if absent) the lock file name without locking it.
func (d *Dir) LockFile(name string) (*os.File, error) {
	file, err := d.File(name, true)
	if err == unix.EEXIST {
		file, err = d.File(name, false)
	}
	return file, err
}

func (d *Dir) Lock(name string) (*os.File, error) {
	file, err := d.LockFile(name)
	if err != nil {
		return nil, err
	}
	if err := unix.Flock(int(file.Fd()), unix.LOCK_EX|unix.LOCK_NB); err != nil {
		file.Close()
		return nil, fault.Locked
	}
	return file, nil
}

var _ Locker = (*sync.Mutex)(nil)
