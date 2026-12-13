package penbridge

import (
	"errors"
	"io"
	"sync"
	"time"
)

// Op owns an in-flight open. Cancellation never waits for network I/O.
type Op struct {
	mu         sync.Mutex
	cancelDial func()
	stopped    chan struct{}
	reason     error
	finished   bool
	active     io.Closer
}

func NewOp() *Op { return &Op{stopped: make(chan struct{})} }
func (o *Op) stop(err error) {
	o.mu.Lock()
	if o.finished || o.reason != nil {
		o.mu.Unlock()
		return
	}
	o.reason = err
	if o.cancelDial != nil {
		o.cancelDial() // context cancellation only, before publishing stopped
	}
	close(o.stopped)
	active := o.active
	o.mu.Unlock()
	if active != nil {
		go active.Close()
	}
}
func (o *Op) Cancel() { o.stop(errors.New("cancelled")) }
func (o *Op) attach(c io.Closer) bool {
	o.mu.Lock()
	if o.reason != nil {
		o.mu.Unlock()
		c.Close()
		return false
	}
	o.active = c
	o.mu.Unlock()
	return true
}

// detach stops o's cancellation from closing c (it goes back to a pool). False when o was already stopped: its close of
// c may be running, so c must not be reused.
func (o *Op) detach(c io.Closer) bool {
	o.mu.Lock()
	defer o.mu.Unlock()
	if o.reason != nil {
		return false
	}
	if o.active == c {
		o.active = nil
	}
	return true
}

func (o *Op) isStopped() bool {
	o.mu.Lock()
	defer o.mu.Unlock()
	return o.reason != nil
}

type openResult struct {
	value any
	err   error
	close func()
}

func (o *Op) run(timeoutMs int, dial func() openResult) (any, error) {
	if timeoutMs <= 0 {
		timeoutMs = 15000
	}
	return o.runWithIdleTimeout(timeoutMs, timeoutMs, func(func()) openResult {
		return dial()
	})
}

func (o *Op) runWithIdleTimeout(idleTimeoutMs int, maxTotalMs int, dial func(touch func()) openResult) (any, error) {
	if idleTimeoutMs <= 0 {
		idleTimeoutMs = 15000
	}
	if maxTotalMs < idleTimeoutMs {
		maxTotalMs = idleTimeoutMs
	}
	result := make(chan openResult)
	activity := make(chan struct{}, 1)
	touch := func() {
		select {
		case activity <- struct{}{}:
		default:
		}
	}
	go func() {
		r := dial(touch)
		select {
		case result <- r:
		case <-o.stopped:
			if r.close != nil {
				r.close()
			}
		}
	}()
	idleDur := time.Duration(idleTimeoutMs) * time.Millisecond
	idleTimer := time.NewTimer(idleDur)
	defer idleTimer.Stop()
	maxTimer := time.NewTimer(time.Duration(maxTotalMs) * time.Millisecond)
	defer maxTimer.Stop()
	for {
		select {
		case r := <-result:
			o.mu.Lock()
			if o.reason != nil {
				err := o.reason
				o.mu.Unlock()
				if r.close != nil {
					r.close()
				}
				return nil, err
			}
			o.finished = true
			o.active = nil
			o.mu.Unlock()
			return r.value, r.err
		case <-activity:
			if !idleTimer.Stop() {
				select {
				case <-idleTimer.C:
				default:
				}
			}
			idleTimer.Reset(idleDur)
		case <-idleTimer.C:
			o.stop(errors.New("penbridge: open idle timeout"))
			o.mu.Lock()
			err := o.reason
			o.mu.Unlock()
			return nil, err
		case <-maxTimer.C:
			o.stop(errors.New("penbridge: open timeout"))
			o.mu.Lock()
			err := o.reason
			o.mu.Unlock()
			return nil, err
		case <-o.stopped:
			o.mu.Lock()
			err := o.reason
			o.mu.Unlock()
			return nil, err
		}
	}
}
