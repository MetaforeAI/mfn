package storage

import (
	"os"
	"sync"
	"time"

	"github.com/mfn/layer3_alm/internal/v2/fault"
	"github.com/mfn/layer3_alm/internal/v2/secure"
	"golang.org/x/sys/unix"
)

// jobWaiter takes the engine-wide snapshot lock for one store, waiting for it rather than
// polling: a blocking flock in a helper goroutine, so a waiting merge gets the lock as soon as
// its holder releases it. At most one such flock is in flight for the store however many
// callers wait or have given up: a caller whose deadline passes (fault.Locked) or whose owner
// closes (fault.Closed) leaves, and the one attempt goes on. When its flock returns, the first
// caller still waiting takes the lock; with none left, the lock is released at once.
type jobWaiter struct {
	mu      sync.Mutex
	pending *lockAttempt
}

// lockAttempt is one blocking flock on a descriptor of its own. done is closed when the flock
// returns; every other field is guarded by the waiter's mutex.
type lockAttempt struct {
	file     *os.File
	done     chan struct{}
	err      error
	waiters  int
	finished bool
	claimed  bool
}

// wait takes snapshot.lock under root, within the budget.
func (w *jobWaiter) wait(root *secure.Dir, budget Budget) (*os.File, error) {
	var expired <-chan time.Time
	if !budget.Deadline.IsZero() {
		timer := time.NewTimer(time.Until(budget.Deadline))
		defer timer.Stop()
		expired = timer.C
	}
	for {
		attempt, file, err := w.join(root)
		if attempt == nil {
			return file, err
		}
		select {
		case <-attempt.done:
			if taken, file, err := w.claim(attempt); taken {
				return file, err
			}
		case <-budget.Cancel:
			w.leave(attempt)
			return nil, fault.Closed
		case <-expired:
			w.leave(attempt)
			return nil, fault.Locked
		}
	}
}

// join answers the lock at once when it is free, or else the attempt in flight to wait on,
// starting one when there is none.
func (w *jobWaiter) join(root *secure.Dir) (*lockAttempt, *os.File, error) {
	w.mu.Lock()
	defer w.mu.Unlock()
	if w.pending == nil {
		file, err := root.LockFile("snapshot.lock")
		if err != nil {
			return nil, nil, err
		}
		if unix.Flock(int(file.Fd()), unix.LOCK_EX|unix.LOCK_NB) == nil {
			return nil, file, nil
		}
		w.pending = &lockAttempt{file: file, done: make(chan struct{})}
		go w.block(w.pending)
	}
	w.pending.waiters++
	return w.pending, nil, nil
}

// block runs the attempt's flock. A lock obtained when no caller is left to take it is
// released at once.
func (w *jobWaiter) block(attempt *lockAttempt) {
	err := blockingFlock(attempt.file)
	w.mu.Lock()
	defer w.mu.Unlock()
	attempt.err, attempt.finished = err, true
	if w.pending == attempt {
		w.pending = nil
	}
	if attempt.waiters == 0 {
		attempt.release()
	}
	close(attempt.done)
}

// claim hands a finished attempt's outcome to the first caller that reaches it; a later caller
// is told to wait again.
func (w *jobWaiter) claim(attempt *lockAttempt) (bool, *os.File, error) {
	w.mu.Lock()
	defer w.mu.Unlock()
	attempt.waiters--
	if attempt.claimed {
		return false, nil, nil
	}
	attempt.claimed = true
	if attempt.err != nil {
		attempt.file.Close()
		return true, nil, attempt.err
	}
	return true, attempt.file, nil
}

// leave records that a caller stopped waiting. Once the attempt has finished and no caller is
// left to take its lock, the lock is released.
func (w *jobWaiter) leave(attempt *lockAttempt) {
	w.mu.Lock()
	defer w.mu.Unlock()
	attempt.waiters--
	if attempt.finished && !attempt.claimed && attempt.waiters == 0 {
		attempt.release()
	}
}

// release closes the attempt's descriptor, releasing the lock if it was obtained.
func (a *lockAttempt) release() {
	a.claimed = true
	a.file.Close()
}

func blockingFlock(file *os.File) error {
	for {
		err := unix.Flock(int(file.Fd()), unix.LOCK_EX)
		if err != unix.EINTR {
			return err
		}
	}
}
