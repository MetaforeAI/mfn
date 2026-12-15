package owner

import (
	"time"

	"github.com/mfn/layer3_alm/internal/v2/fault"
	"github.com/mfn/layer3_alm/internal/v2/secure"
)

func (e *Engine) stopAdmission(deadline time.Time) error {
	if err := secure.Until(&e.life, deadline); err != nil {
		return err
	}
	e.closing = true
	e.life.Unlock()
	e.stopOnce.Do(func() { close(e.stop) })
	return nil
}

func (e *Engine) StartShutdown(deadline time.Time) error { return e.stopAdmission(deadline) }

func (e *Engine) waitIdle(deadline time.Time) error {
	for {
		if err := secure.Until(&e.life, deadline); err != nil {
			return err
		}
		active := e.active
		e.life.Unlock()
		if active == 0 {
			break
		}
		time.Sleep(min(time.Millisecond, time.Until(deadline)))
	}
	timer := time.NewTimer(max(0, time.Until(deadline)))
	defer timer.Stop()
	select {
	case <-e.done:
		return nil
	case <-timer.C:
		return fault.Deadline
	}
}

func (e *Engine) Close(deadline time.Time) error {
	if err := e.stopAdmission(deadline); err != nil {
		return err
	}
	if err := e.waitIdle(deadline); err != nil {
		return err
	}
	if err := secure.Until(&e.barriers, deadline); err != nil {
		return err
	}
	defer e.barriers.Unlock()
	if e.closed {
		return nil
	}
	if err := e.journal.Close(deadline); err != nil {
		return err
	}
	e.life.Lock()
	e.closed = true
	e.life.Unlock()
	return nil
}
