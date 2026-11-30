package penbridge

import (
	"errors"
	"io"
	"sync"
	"time"
)

// Op owns an in-flight open. Cancellation does not wait for Pen's non-context dial.
type Op struct {
	mu       sync.Mutex
	stopped  chan struct{}
	reason   error
	finished bool
	active   io.Closer
}

func NewOp() *Op { return &Op{stopped: make(chan struct{})} }
func (o *Op) stop(err error) {
	o.mu.Lock()
	if o.finished || o.reason != nil {
		o.mu.Unlock()
		return
	}
	o.reason = err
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

type openResult struct {
	value any
	err   error
	close func()
}

func (o *Op) run(timeoutMs int, dial func() openResult) (any, error) {
	if timeoutMs <= 0 {
		timeoutMs = 15000
	}
	result := make(chan openResult)
	go func() {
		r := dial()
		select {
		case result <- r:
		case <-o.stopped:
			if r.close != nil {
				r.close()
			}
		}
	}()
	timer := time.NewTimer(time.Duration(timeoutMs) * time.Millisecond)
	defer timer.Stop()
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
	case <-timer.C:
		o.stop(errors.New("penbridge: open timeout"))
	case <-o.stopped:
	}
	o.mu.Lock()
	err := o.reason
	o.mu.Unlock()
	return nil, err
}
