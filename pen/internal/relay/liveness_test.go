package relay

import (
	"bufio"
	"context"
	"crypto/sha1"
	"encoding/base64"
	"errors"
	"io"
	"net"
	"net/http"
	"sync"
	"syscall"
	"testing"
	"time"

	"github.com/coder/websocket"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

type fakeLivenessTimer struct {
	at      time.Duration
	ch      chan struct{}
	stopped bool
	fired   bool
}

type fakeLivenessClock struct {
	mu      sync.Mutex
	mono    time.Duration
	wall    time.Time
	timers  []*fakeLivenessTimer
	changed chan struct{}
}

func newFakeLivenessClock() *fakeLivenessClock {
	return &fakeLivenessClock{
		wall:    time.Date(2026, 12, 20, 0, 0, 0, 0, time.UTC),
		changed: make(chan struct{}, 1),
	}
}

func (f *fakeLivenessClock) notifyLocked() {
	select {
	case f.changed <- struct{}{}:
	default:
	}
}

func (f *fakeLivenessClock) Now() (time.Duration, time.Time) {
	f.mu.Lock()
	defer f.mu.Unlock()
	return f.mono, f.wall
}

func (f *fakeLivenessClock) After(d time.Duration) (<-chan struct{}, func()) {
	f.mu.Lock()
	defer f.mu.Unlock()
	tm := &fakeLivenessTimer{
		at: f.mono + d,
		ch: make(chan struct{}, 1),
	}
	if d <= 0 {
		tm.fired = true
		tm.ch <- struct{}{}
	} else {
		f.timers = append(f.timers, tm)
	}
	f.notifyLocked()
	stop := func() {
		f.mu.Lock()
		tm.stopped = true
		f.notifyLocked()
		f.mu.Unlock()
	}
	return tm.ch, stop
}

func (f *fakeLivenessClock) activeNextLocked() (time.Duration, bool) {
	var minAt time.Duration
	found := false
	for _, tm := range f.timers {
		if tm.stopped || tm.fired {
			continue
		}
		if !found || tm.at < minAt {
			minAt = tm.at
			found = true
		}
	}
	if !found {
		return 0, false
	}
	rem := minAt - f.mono
	if rem < 0 {
		rem = 0
	}
	return rem, true
}

func (f *fakeLivenessClock) waitNext(t *testing.T, want time.Duration) {
	t.Helper()
	deadline := time.NewTimer(5 * time.Second)
	defer deadline.Stop()
	for {
		f.mu.Lock()
		got, ok := f.activeNextLocked()
		f.mu.Unlock()
		if ok && got == want {
			return
		}
		select {
		case <-f.changed:
		case <-deadline.C:
			t.Fatalf("virtual clock next timer = (%v, %v), want (%v, true)", got, ok, want)
		}
	}
}

func (f *fakeLivenessClock) advance(monoDelta, wallDelta time.Duration) {
	f.mu.Lock()
	f.mono += monoDelta
	f.wall = f.wall.Add(wallDelta)
	var due []*fakeLivenessTimer
	kept := f.timers[:0]
	for _, tm := range f.timers {
		if tm.stopped || tm.fired {
			continue
		}
		if tm.at <= f.mono {
			tm.fired = true
			due = append(due, tm)
		} else {
			kept = append(kept, tm)
		}
	}
	f.timers = kept
	f.notifyLocked()
	f.mu.Unlock()
	for _, tm := range due {
		select {
		case tm.ch <- struct{}{}:
		default:
		}
	}
}

func TestLivenessClockNormalLatencyAndFirstUnansweredProbeAnchor(t *testing.T) {
	wall := time.Date(2026, 12, 20, 12, 0, 0, 0, time.UTC)
	lc := NewLivenessClock(DirectPongTimeout, DirectLivenessStallThreshold)

	// Idle ticks before any probe are never dead.
	if dead, stalled := lc.Tick(500*time.Millisecond, wall.Add(500*time.Millisecond)); dead || stalled {
		t.Fatalf("idle tick = (%v, %v), want (false, false)", dead, stalled)
	}

	// Anchor on first unanswered probe at t=1s; normal pong at t=1.2s clears anchor.
	lc.OnProbeSent(1*time.Second, wall.Add(1*time.Second))
	if !lc.Anchored() {
		t.Fatal("expected clock to be anchored after OnProbeSent")
	}
	lc.OnPong(1200*time.Millisecond, wall.Add(1200*time.Millisecond))
	if lc.Anchored() || lc.Unanswered() != 0 {
		t.Fatalf("after pong: anchored=%v unanswered=%v, want false, 0", lc.Anchored(), lc.Unanswered())
	}

	// Next probe at t=2s; repeated OnProbeSent while anchored must NOT reset elapsed time.
	lc.OnProbeSent(2*time.Second, wall.Add(2*time.Second))
	if dead, stalled := lc.Tick(2500*time.Millisecond, wall.Add(2500*time.Millisecond)); dead || stalled {
		t.Fatalf("500ms tick = (%v, %v), want (false, false)", dead, stalled)
	}
	lc.OnProbeSent(2500*time.Millisecond, wall.Add(2500*time.Millisecond))
	if lc.Unanswered() != 500*time.Millisecond {
		t.Fatalf("repeated OnProbeSent reset unanswered to %v, want 500ms", lc.Unanswered())
	}
	// Normal high-latency pong at 2.5s after probe still clears cleanly.
	for i := 0; i < 4; i++ {
		mono := time.Duration(3000+i*500) * time.Millisecond
		dead, stalled := lc.Tick(mono, wall.Add(mono))
		if dead || stalled {
			t.Fatalf("tick %d at %v = (%v, %v), want alive", i, mono, dead, stalled)
		}
	}
	if lc.Unanswered() != 2500*time.Millisecond {
		t.Fatalf("unanswered = %v, want 2.5s", lc.Unanswered())
	}
	lc.OnPong(4600*time.Millisecond, wall.Add(4600*time.Millisecond))
	if lc.Anchored() || lc.Unanswered() != 0 {
		t.Fatalf("pong before cutoff did not clear clock: anchored=%v unanswered=%v", lc.Anchored(), lc.Unanswered())
	}
}

func TestLivenessClockLocalStallExemptionAndDeadCutoff(t *testing.T) {
	wall := time.Date(2026, 12, 20, 12, 0, 0, 0, time.UTC)
	lc := NewLivenessClock(3*time.Second, 1*time.Second)

	mono := 1 * time.Second
	curWall := wall.Add(mono)
	lc.OnProbeSent(mono, curWall)

	// 1) 500ms normal tick -> elapsed = 500ms.
	mono += 500 * time.Millisecond
	curWall = curWall.Add(500 * time.Millisecond)
	if dead, stalled := lc.Tick(mono, curWall); dead || stalled {
		t.Fatalf("500ms tick = (%v, %v), want (false, false)", dead, stalled)
	}

	// 2) Exact 1s monotonic jump (GC / VM pause boundary) -> exempted!
	mono += 1 * time.Second
	curWall = curWall.Add(1 * time.Second)
	if dead, stalled := lc.Tick(mono, curWall); dead || !stalled {
		t.Fatalf("1s monotonic stall = (%v, %v), want (false, true)", dead, stalled)
	}
	if lc.Unanswered() != 500*time.Millisecond {
		t.Fatalf("unanswered after 1s monotonic stall = %v, want 500ms", lc.Unanswered())
	}

	// 3) 10s macOS sleep: monotonic advances only 500ms, wall jumps 10s -> exempted!
	mono += 500 * time.Millisecond
	curWall = curWall.Add(10 * time.Second)
	if dead, stalled := lc.Tick(mono, curWall); dead || !stalled {
		t.Fatalf("macOS sleep wall jump = (%v, %v), want (false, true)", dead, stalled)
	}
	if lc.Unanswered() != 500*time.Millisecond {
		t.Fatalf("unanswered after wall jump = %v, want 500ms", lc.Unanswered())
	}

	// 4) Backward wall clock step (NTP) with 500ms monotonic tick -> NOT a stall, counts normally!
	mono += 500 * time.Millisecond
	curWall = curWall.Add(-5 * time.Second)
	if dead, stalled := lc.Tick(mono, curWall); dead || stalled {
		t.Fatalf("backward wall step = (%v, %v), want (false, false)", dead, stalled)
	}
	if lc.Unanswered() != 1*time.Second {
		t.Fatalf("unanswered after backward wall step = %v, want 1s", lc.Unanswered())
	}

	// 5) 999ms monotonic jump (< 1s threshold) -> NOT exempted, counts!
	mono += 999 * time.Millisecond
	curWall = curWall.Add(999 * time.Millisecond)
	if dead, stalled := lc.Tick(mono, curWall); dead || stalled {
		t.Fatalf("999ms tick = (%v, %v), want (false, false)", dead, stalled)
	}
	if lc.Unanswered() != 1999*time.Millisecond {
		t.Fatalf("unanswered = %v, want 1999ms", lc.Unanswered())
	}

	// 6) Two more 500ms ticks reach 2999ms (still alive) then 3499ms (>= 3s -> confirmed dead!).
	mono += 500 * time.Millisecond
	curWall = curWall.Add(500 * time.Millisecond)
	if dead, _ := lc.Tick(mono, curWall); dead {
		t.Fatalf("should still be alive at 2499ms, unanswered=%v", lc.Unanswered())
	}
	mono += 500 * time.Millisecond
	curWall = curWall.Add(500 * time.Millisecond)
	if dead, _ := lc.Tick(mono, curWall); dead {
		t.Fatalf("should still be alive at 2999ms, unanswered=%v", lc.Unanswered())
	}
	mono += 1 * time.Millisecond
	curWall = curWall.Add(1 * time.Millisecond)
	if dead, stalled := lc.Tick(mono, curWall); !dead || stalled {
		t.Fatalf("at 3000ms cutoff = (%v, %v), want (true, false)", dead, stalled)
	}
}

func TestLivenessClockZeroArgsFallBackToDefaults(t *testing.T) {
	lc := NewLivenessClock(0, 0)
	if lc.Timeout() != DirectPongTimeout || lc.StallThreshold() != DirectLivenessStallThreshold {
		t.Fatalf("defaults = (%v, %v), want (%v, %v)", lc.Timeout(), lc.StallThreshold(), DirectPongTimeout, DirectLivenessStallThreshold)
	}
}

// rawWSUpgrade performs a minimal RFC 6455 client upgrade over a raw TCP connection so tests can
// inspect the exact kernel TCP teardown (RST vs FIN) without a WebSocket library masking the error.
func rawWSUpgrade(t *testing.T, addr, path string) (net.Conn, *bufio.Reader) {
	t.Helper()
	conn, err := net.DialTimeout("tcp", addr, 5*time.Second)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = conn.Close() })
	key := base64.StdEncoding.EncodeToString([]byte("0123456789abcdef"))
	req := "GET " + path + " HTTP/1.1\r\n" +
		"Host: " + addr + "\r\n" +
		"Upgrade: websocket\r\n" +
		"Connection: Upgrade\r\n" +
		"Sec-WebSocket-Key: " + key + "\r\n" +
		"Sec-WebSocket-Version: 13\r\n\r\n"
	if _, err := conn.Write([]byte(req)); err != nil {
		t.Fatal(err)
	}
	br := bufio.NewReader(conn)
	resp, err := http.ReadResponse(br, &http.Request{Method: http.MethodGet})
	if err != nil {
		t.Fatal(err)
	}
	if resp.StatusCode != http.StatusSwitchingProtocols {
		t.Fatalf("upgrade status = %d, want 101", resp.StatusCode)
	}
	sum := sha1.Sum([]byte(key + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"))
	if got, want := resp.Header.Get("Sec-WebSocket-Accept"), base64.StdEncoding.EncodeToString(sum[:]); got != want {
		t.Fatalf("accept key = %q, want %q", got, want)
	}
	return conn, br
}

// writeMaskedBinaryFrame sends a small masked client-to-server RFC 6455 binary frame.
func writeMaskedBinaryFrame(t *testing.T, w io.Writer, payload []byte) {
	t.Helper()
	if len(payload) >= 126 {
		t.Fatal("payload too large for helper")
	}
	mask := [4]byte{0x12, 0x34, 0x56, 0x78}
	frame := make([]byte, 2+4+len(payload))
	frame[0] = 0x82 // FIN | binary
	frame[1] = 0x80 | byte(len(payload))
	copy(frame[2:6], mask[:])
	for i, b := range payload {
		frame[6+i] = b ^ mask[i%4]
	}
	if _, err := w.Write(frame); err != nil {
		t.Fatal(err)
	}
}

func TestDirectLivenessVirtualClockStallExemptionAndTCPRSTTeardown(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()

	clk := newFakeLivenessClock()
	accept := make(chan Conn, 8)
	ds := &DirectServer{
		NodeID:       directTestNode,
		Accept:       accept,
		Ctx:          ctx,
		Logf:         t.Logf,
		livenessTime: clk,
	}
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	srv := ds.Server()
	go srv.Serve(ds.Listen(ln))
	t.Cleanup(func() { srv.Close() })

	rawConn, br := rawWSUpgrade(t, ln.Addr().String(), "/v1/client/"+directTestNode)
	writeMaskedBinaryFrame(t, rawConn, []byte("m1"))

	var session Conn
	select {
	case session = <-accept:
	case <-time.After(5 * time.Second):
		t.Fatal("timed out waiting for direct session")
	}
	rctx, rcancel := context.WithTimeout(ctx, 5*time.Second)
	defer rcancel()
	if p, err := session.Recv(rctx); err != nil || string(p) != "m1" {
		t.Fatalf("first message = (%q, %v), want (m1, nil)", p, err)
	}
	if err := session.Send([]byte("m2")); err != nil {
		t.Fatal(err)
	}
	// Drain server's "m2" binary frame from rawConn so only the keepalive ping and subsequent RST arrive.
	header := make([]byte, 4)
	if _, err := io.ReadFull(br, header); err != nil {
		t.Fatalf("read m2 frame: %v", err)
	}

	// Wait for the 1s DirectPingInterval timer, then advance 1s to fire the first probe.
	clk.waitNext(t, DirectPingInterval)
	clk.advance(DirectPingInterval, DirectPingInterval)

	// Wait for the 500ms LivenessClock tick timer.
	clk.waitNext(t, DirectLivenessTick)

	// Simulate a 5s local GC/VM pause and a 15s macOS sleep — neither must disconnect the session!
	clk.advance(5*time.Second, 5*time.Second)
	clk.waitNext(t, DirectLivenessTick)
	clk.advance(DirectLivenessTick, 15*time.Second)
	clk.waitNext(t, DirectLivenessTick)
	if p, a := ds.Counts(); p != 0 || a != 1 {
		t.Fatalf("session dropped during exempted local stalls: counts=(%d,%d), want (0,1)", p, a)
	}

	// Now advance 5 normal 500ms ticks (2.5s elapsed): still alive.
	for i := 0; i < 5; i++ {
		clk.advance(DirectLivenessTick, DirectLivenessTick)
		clk.waitNext(t, DirectLivenessTick)
	}
	if p, a := ds.Counts(); p != 0 || a != 1 {
		t.Fatalf("session dropped early at 2.5s: counts=(%d,%d), want (0,1)", p, a)
	}

	// 6th 500ms tick hits 3.0s cutoff -> confirmed dead link -> 4408 + TCP RST!
	clk.advance(DirectLivenessTick, DirectLivenessTick)

	if _, err := session.Recv(rctx); CodeOf(err) != wire.CodeTimeout {
		t.Fatalf("dead session ended with %v, want 4408", err)
	}

	// Read from rawConn until teardown: after any already-buffered Ping frame, the socket MUST
	// end with TCP RST (ECONNRESET), NOT graceful FIN (io.EOF).
	_ = rawConn.SetReadDeadline(time.Now().Add(5 * time.Second))
	buf := make([]byte, 256)
	var readErr error
	for {
		_, readErr = br.Read(buf)
		if readErr != nil {
			break
		}
	}
	if !errors.Is(readErr, syscall.ECONNRESET) {
		t.Fatalf("peer read after dead-link teardown = %v, want TCP RST (ECONNRESET)", readErr)
	}

	// Slot is released and DirectServer.Wait returns cleanly with zero leaked goroutines.
	cancel()
	waitDone := make(chan struct{})
	go func() {
		ds.Wait()
		close(waitDone)
	}()
	select {
	case <-waitDone:
	case <-time.After(5 * time.Second):
		t.Fatal("DirectServer.Wait hung after RST teardown")
	}
	if p, a := ds.Counts(); p != 0 || a != 0 {
		t.Fatalf("counts after teardown = (%d,%d), want (0,0)", p, a)
	}
}

func TestDirectLivenessPeerGracefulCloseDuringInFlightPingPreservesDataAndCode(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()

	clk := newFakeLivenessClock()
	accept := make(chan Conn, 8)
	ds := &DirectServer{
		NodeID:       directTestNode,
		Accept:       accept,
		Ctx:          ctx,
		Logf:         t.Logf,
		livenessTime: clk,
	}
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	srv := ds.Server()
	go srv.Serve(ds.Listen(ln))
	t.Cleanup(func() { srv.Close() })

	wsURL := "ws://" + ln.Addr().String() + "/v1/client/" + directTestNode
	ws, _, err := websocket.Dial(ctx, wsURL, nil)
	if err != nil {
		t.Fatal(err)
	}
	defer ws.CloseNow()
	if err := ws.Write(ctx, websocket.MessageBinary, []byte("m1")); err != nil {
		t.Fatal(err)
	}
	var session Conn
	select {
	case session = <-accept:
	case <-time.After(5 * time.Second):
		t.Fatal("timed out waiting for direct session")
	}
	rctx, rcancel := context.WithTimeout(ctx, 5*time.Second)
	defer rcancel()
	if p, err := session.Recv(rctx); err != nil || string(p) != "m1" {
		t.Fatalf("first message = (%q, %v), want m1", p, err)
	}
	if err := session.Send([]byte("m2")); err != nil {
		t.Fatal(err)
	}

	// Arm and fire an in-flight keepalive Ping while the client is NOT reading pongs.
	clk.waitNext(t, DirectPingInterval)
	clk.advance(DirectPingInterval, DirectPingInterval)
	clk.waitNext(t, DirectLivenessTick)

	// While the Ping is still in flight, the peer sends a final data frame and a graceful Close(1000).
	if err := ws.Write(ctx, websocket.MessageBinary, []byte("final-msg")); err != nil {
		t.Fatal(err)
	}
	_ = ws.Close(websocket.StatusNormalClosure, "bye")

	// The unread final message MUST be preserved and followed by the peer's true 1000 close code (never 4408).
	if p, err := session.Recv(rctx); err != nil || string(p) != "final-msg" {
		t.Fatalf("unread final message = (%q, %v), want final-msg", p, err)
	}
	if _, err := session.Recv(rctx); CodeOf(err) != 1000 {
		t.Fatalf("graceful close during in-flight ping ended with %v, want 1000", err)
	}

	cancel()
	waitDone := make(chan struct{})
	go func() {
		ds.Wait()
		close(waitDone)
	}()
	select {
	case <-waitDone:
	case <-time.After(5 * time.Second):
		t.Fatal("DirectServer.Wait hung after graceful close during ping")
	}
}
