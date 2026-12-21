package stream_test

import (
	"bytes"
	"context"
	"encoding/binary"
	"io"
	"sync"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/stream"
)

type fakeTimer struct {
	ch      chan struct{}
	d       time.Duration
	mu      sync.Mutex
	stopped bool
	fired   bool
	onStop  func()
}

func (f *fakeTimer) C() <-chan struct{} { return f.ch }

func (f *fakeTimer) Stop() bool {
	f.mu.Lock()
	defer f.mu.Unlock()
	if f.stopped || f.fired {
		return false
	}
	f.stopped = true
	if f.onStop != nil {
		f.onStop()
	}
	return true
}

func (f *fakeTimer) fire() bool {
	f.mu.Lock()
	if f.stopped || f.fired {
		f.mu.Unlock()
		return false
	}
	f.fired = true
	f.mu.Unlock()
	close(f.ch)
	return true
}

type fakeTimerFactory struct {
	mu      sync.Mutex
	created []*fakeTimer
	active  int
	armed   chan *fakeTimer
	stopped chan struct{}
}

func newFakeTimerFactory() *fakeTimerFactory {
	return &fakeTimerFactory{
		armed:   make(chan *fakeTimer, 16),
		stopped: make(chan struct{}, 16),
	}
}

func (f *fakeTimerFactory) NewTimer(d time.Duration) stream.Timer {
	f.mu.Lock()
	f.active++
	ft := &fakeTimer{
		ch: make(chan struct{}),
		d:  d,
		onStop: func() {
			f.mu.Lock()
			f.active--
			f.mu.Unlock()
			select {
			case f.stopped <- struct{}{}:
			default:
			}
		},
	}
	f.created = append(f.created, ft)
	f.mu.Unlock()
	f.armed <- ft
	return ft
}

func (f *fakeTimerFactory) activeCount() int {
	f.mu.Lock()
	defer f.mu.Unlock()
	return f.active
}

func TestIdleCreditFlushAt1sBelowCoalescingThreshold(t *testing.T) {
	if stream.CreditIdleFlush != time.Second {
		t.Fatalf("CreditIdleFlush = %v, want 1s", stream.CreditIdleFlush)
	}
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	a, b := relay.Pipe()
	pr, pw := io.Pipe()
	defer pw.Close()
	timers := newFakeTimerFactory()
	var got bytes.Buffer
	written := make(chan struct{}, 1)
	w := notifyWriter{dst: &got, onWrite: func() {
		select {
		case written <- struct{}{}:
		default:
		}
	}}

	errc := make(chan error, 1)
	go func() {
		errc <- stream.SpliceWithOptions(ctx, b, pr, w, nil, stream.SpliceOptions{
			NewTimer: timers.NewTimer,
		})
	}()

	// Send 10 KiB (< CreditEvery = 64 KiB) and go idle.
	payload := bytes.Repeat([]byte("a"), 10<<10)
	if err := a.Send(append([]byte{stream.TypeData}, payload...)); err != nil {
		t.Fatal(err)
	}
	<-written

	// Wait for the 1s idle timer to be armed.
	var ft *fakeTimer
	select {
	case ft = <-timers.armed:
	case <-ctx.Done():
		t.Fatal("idle credit timer was not armed")
	}
	if ft.d != time.Second {
		t.Fatalf("idle timer duration = %v, want 1s", ft.d)
	}

	// A 0-byte DATA record must neither flush credit early nor leak/reset the active timer.
	if err := a.Send([]byte{stream.TypeData}); err != nil {
		t.Fatal(err)
	}
	if timers.activeCount() != 1 {
		t.Fatalf("active timers after 0-byte DATA = %d, want 1", timers.activeCount())
	}

	// Fire the deterministic 1s idle timer -> peer must receive CREDIT(10 KiB) immediately.
	if !ft.fire() {
		t.Fatal("failed to fire idle timer")
	}
	rec, err := a.Recv(ctx)
	if err != nil {
		t.Fatalf("recv credit: %v", err)
	}
	if len(rec) != 5 || rec[0] != stream.TypeCredit {
		t.Fatalf("got record %x, want TypeCredit", rec)
	}
	credited := int(binary.LittleEndian.Uint32(rec[1:]))
	if credited != len(payload) {
		t.Fatalf("credited = %d, want %d", credited, len(payload))
	}

	// Cleanly finish both directions.
	_ = pw.Close()
	if err := a.Send([]byte{stream.TypeFin}); err != nil {
		t.Fatal(err)
	}
	fin, err := a.Recv(ctx)
	if err != nil || len(fin) != 1 || fin[0] != stream.TypeFin {
		t.Fatalf("expected TypeFin, got (%x, %v)", fin, err)
	}
	if err := <-errc; err != nil {
		t.Fatalf("splice err: %v", err)
	}
}

type notifyWriter struct {
	dst     io.Writer
	onWrite func()
}

func (n notifyWriter) Write(p []byte) (int, error) {
	k, err := n.dst.Write(p)
	if err == nil && n.onWrite != nil {
		n.onWrite()
	}
	return k, err
}

// backpressuredLink pauses the first DATA Send until released while recording exact send order.
type backpressuredLink struct {
	relay.Conn
	mu          sync.Mutex
	sentTypes   []byte
	sentCredits []int
	firstData   chan struct{}
	release     chan struct{}
	once        sync.Once
}

func (l *backpressuredLink) Send(p []byte) error {
	if len(p) > 0 && p[0] == stream.TypeData {
		blocked := false
		l.once.Do(func() {
			blocked = true
			close(l.firstData)
		})
		if blocked {
			<-l.release
		}
	}
	l.mu.Lock()
	if len(p) > 0 {
		l.sentTypes = append(l.sentTypes, p[0])
		if p[0] == stream.TypeCredit && len(p) == 5 {
			l.sentCredits = append(l.sentCredits, int(binary.LittleEndian.Uint32(p[1:])))
		}
	}
	l.mu.Unlock()
	return l.Conn.Send(p)
}

func TestCreditDeliveredAheadOfBackpressuredOutboundDataQueue(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	a, b := relay.Pipe()
	link := &backpressuredLink{
		Conn:      b,
		firstData: make(chan struct{}),
		release:   make(chan struct{}),
	}
	timers := newFakeTimerFactory()

	// Saturated outbound reader feeding chunks through synchronous io.Pipe:
	// chunk 0 blocks inside link.Send(firstData), chunks 1..4 fill all 4 slots of dataCh.
	pr, pw := io.Pipe()
	defer pw.Close()
	outData := bytes.Repeat([]byte("x"), 16<<10)
	queueFilled := make(chan struct{})
	go func() {
		for i := range 12 {
			if _, err := pw.Write(outData); err != nil {
				return
			}
			if i == 4 {
				close(queueFilled)
			}
		}
		_ = pw.Close()
	}()

	var got bytes.Buffer
	written := make(chan struct{}, 4)
	w := notifyWriter{dst: &got, onWrite: func() {
		written <- struct{}{}
	}}

	errc := make(chan error, 1)
	go func() {
		errc <- stream.SpliceWithOptions(ctx, link, pr, w, nil, stream.SpliceOptions{
			NewTimer: timers.NewTimer,
		})
	}()

	// Wait until DATA #0 is stalled inside link.Send AND DATA #1..#4 have filled dataCh.
	<-link.firstData
	<-queueFilled

	// Meanwhile, peer sends sub-threshold DATA (8 KiB) and idles for 1s.
	inPayload := bytes.Repeat([]byte("r"), 8<<10)
	if err := a.Send(append([]byte{stream.TypeData}, inPayload...)); err != nil {
		t.Fatal(err)
	}
	<-written
	ft := <-timers.armed
	if !ft.fire() {
		t.Fatal("failed to fire idle timer")
	}
	// Send a 1-byte marker and wait for writer to write it: since writer is a single goroutine,
	// receiving <-written proves writer already finished <-idleCh and called enqueueCredit(8 KiB)
	// before we release DATA #0.
	if err := a.Send([]byte{stream.TypeData, '!'}); err != nil {
		t.Fatal(err)
	}
	<-written

	// Release the stalled first DATA send; CREDIT MUST be the very next frame sent ahead of queued DATA!
	close(link.release)

	// Read frames at `a`: frame 0 is the released first DATA; frame 1 MUST be TypeCredit!
	f0, err := a.Recv(ctx)
	if err != nil || len(f0) == 0 || f0[0] != stream.TypeData {
		t.Fatalf("frame 0 = (%x, %v), want TypeData", f0, err)
	}
	f1, err := a.Recv(ctx)
	if err != nil || len(f1) != 5 || f1[0] != stream.TypeCredit {
		t.Fatalf("frame 1 = (%x, %v), want priority TypeCredit ahead of backpressured DATA queue", f1, err)
	}
	if gotCredit := int(binary.LittleEndian.Uint32(f1[1:])); gotCredit != len(inPayload) {
		t.Fatalf("priority credit = %d, want %d", gotCredit, len(inPayload))
	}

	// Drain remaining DATA and FIN from `b`, then finish `a`'s direction.
	if err := a.Send([]byte{stream.TypeFin}); err != nil {
		t.Fatal(err)
	}
	for {
		rec, err := a.Recv(ctx)
		if err != nil {
			t.Fatalf("drain: %v", err)
		}
		if len(rec) == 1 && rec[0] == stream.TypeFin {
			break
		}
	}
	if err := <-errc; err != nil {
		t.Fatalf("splice err: %v", err)
	}
}

func TestIdleCreditTimerCleanedUpOnStreamClose(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	a, b := relay.Pipe()
	pr, pw := io.Pipe()
	defer pw.Close()
	timers := newFakeTimerFactory()
	var got bytes.Buffer
	written := make(chan struct{}, 1)
	w := notifyWriter{dst: &got, onWrite: func() {
		select {
		case written <- struct{}{}:
		default:
		}
	}}

	errc := make(chan error, 1)
	go func() {
		errc <- stream.SpliceWithOptions(ctx, b, pr, w, nil, stream.SpliceOptions{
			NewTimer: timers.NewTimer,
		})
	}()

	// Trigger armed 1s idle timer with sub-threshold DATA.
	if err := a.Send(append([]byte{stream.TypeData}, []byte("hello")...)); err != nil {
		t.Fatal(err)
	}
	<-written
	<-timers.armed
	if timers.activeCount() != 1 {
		t.Fatalf("active timers = %d, want 1", timers.activeCount())
	}

	// Close the link before the 1s timer fires -> splice exits and stops the timer cleanly.
	a.Close(4404)
	if err := <-errc; relay.CodeOf(err) != 4404 {
		t.Fatalf("err = %v, want 4404", err)
	}
	select {
	case <-timers.stopped:
	case <-ctx.Done():
		t.Fatal("idle timer was not stopped on stream close")
	}
	if timers.activeCount() != 0 {
		t.Fatalf("leaked active timers = %d, want 0", timers.activeCount())
	}
}
