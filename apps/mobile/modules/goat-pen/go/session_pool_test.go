package penbridge

import (
	"bufio"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/mobile"
)

// chanListener is the fake host's listener: every fake dial pushes the host end of a pipe into it.
type chanListener struct {
	ch   chan net.Conn
	done chan struct{}
	once sync.Once
}

func (l *chanListener) Accept() (net.Conn, error) {
	select {
	case c := <-l.ch:
		return c, nil
	case <-l.done:
		return nil, net.ErrClosed
	}
}
func (l *chanListener) Close() error   { l.once.Do(func() { close(l.done) }); return nil }
func (l *chanListener) Addr() net.Addr { return dummyAddr("fake-host") }

// fakeStream is the phone end of one fake Pen session.
type fakeStream struct {
	net.Conn
	host       net.Conn
	dead       atomic.Bool   // the stream noticed its end (what mobile.Stream.Ended reports)
	closeDelay time.Duration // a close that takes this long (a closing handshake over a slow path)
}

func (f *fakeStream) idleOK() bool { return !f.dead.Load() }

func (f *fakeStream) Close() error {
	time.Sleep(f.closeDelay)
	return f.Conn.Close()
}

// killUnnoticed ends the session from the far side without the phone end knowing yet: the OS killed the socket while
// the app was in background.
func (f *fakeStream) killUnnoticed() { _ = f.host.Close() }

// fakeTunnelHost is an HTTP/1.1 keep-alive server (like the host's phone router) reached through a counting dialer.
type fakeTunnelHost struct {
	t         *testing.T
	ln        *chanListener
	srv       *http.Server
	dials     atomic.Int32
	dialDelay time.Duration
	// closeDelay is how long each session's Close takes.
	closeDelay time.Duration
	errMu      sync.Mutex
	dialErr    error

	mu      sync.Mutex
	streams []*fakeStream
	closed  int
	open    int
	maxOpen int
}

func newFakeTunnelHost(t *testing.T, handler http.HandlerFunc) *fakeTunnelHost {
	t.Helper()
	h := &fakeTunnelHost{t: t, ln: &chanListener{ch: make(chan net.Conn), done: make(chan struct{})}}
	h.srv = &http.Server{Handler: handler, ConnState: func(_ net.Conn, s http.ConnState) {
		h.mu.Lock()
		defer h.mu.Unlock()
		if s == http.StateNew {
			h.open++
			h.maxOpen = max(h.maxOpen, h.open)
		}
		if s == http.StateClosed || s == http.StateHijacked {
			h.closed++
			h.open--
		}
	}}
	go func() { _ = h.srv.Serve(h.ln) }()
	t.Cleanup(func() { _ = h.srv.Close() })
	return h
}

func (h *fakeTunnelHost) dial(_ *mobile.DialAttempt, _ *mobile.Identity, _ *mobile.Node, _ string, _ int) (penStream, error) {
	h.dials.Add(1)
	if h.dialDelay > 0 {
		time.Sleep(h.dialDelay)
	}
	h.errMu.Lock()
	dialErr := h.dialErr
	h.errMu.Unlock()
	if dialErr != nil {
		return nil, dialErr
	}
	phone, host := net.Pipe()
	select {
	case h.ln.ch <- host:
	case <-h.ln.done:
		return nil, net.ErrClosed
	}
	s := &fakeStream{Conn: phone, host: host, closeDelay: h.closeDelay}
	h.mu.Lock()
	h.streams = append(h.streams, s)
	h.mu.Unlock()
	return s, nil
}

func (h *fakeTunnelHost) setDialErr(err error) {
	h.errMu.Lock()
	h.dialErr = err
	h.errMu.Unlock()
}

func (h *fakeTunnelHost) stream(i int) *fakeStream {
	h.mu.Lock()
	defer h.mu.Unlock()
	return h.streams[i]
}

func (h *fakeTunnelHost) closedConns() int {
	h.mu.Lock()
	defer h.mu.Unlock()
	return h.closed
}

// useTestPool swaps the process pool for one dialing h, with the given busy grace and idle timeout.
// useTestPool installs a pool without idle retention: the cases that use it were written for a session that closes
// with its last request (tunnelPoolMaxIdle 0, before Pen contract v1.6); useRetainingTestPool keeps the default.
func useTestPool(t *testing.T, h *fakeTunnelHost, busyGrace, idleTimeout time.Duration) *sessionPool {
	t.Helper()
	p := newSessionPool(h.dial)
	p.busyGrace = busyGrace
	p.idleTimeout = idleTimeout
	p.maxIdle = 0
	old := tunnelPool
	tunnelPool = p
	t.Cleanup(func() {
		p.evict()
		tunnelPool = old
	})
	return p
}

// useRetainingTestPool is useTestPool with the default idle retention (tunnelPoolMaxIdle, one session per node).
func useRetainingTestPool(t *testing.T, h *fakeTunnelHost, busyGrace, idleTimeout time.Duration) *sessionPool {
	t.Helper()
	p := useTestPool(t, h, busyGrace, idleTimeout)
	p.maxIdle = tunnelPoolMaxIdle
	return p
}

func testPeers(t *testing.T) (*mobile.Identity, *mobile.Node) {
	t.Helper()
	id, err := mobile.NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	nodeKey, err := mobile.NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	node, err := mobile.NewNode(strings.Repeat("a", 26), nodeKey.NoisePub(), "https://relay.invalid")
	if err != nil {
		t.Fatal(err)
	}
	return id, node
}

func fetchText(t *testing.T, id *mobile.Identity, node *mobile.Node, path string) (int, string, error) {
	t.Helper()
	sink := filepath.Join(t.TempDir(), "sink")
	res, err := NewOp().FetchToSink(id, node, "goat2", http.MethodGet, path, "", sink, 0, 10_000)
	if err != nil {
		return 0, "", err
	}
	body, readErr := os.ReadFile(sink)
	if readErr != nil && !errors.Is(readErr, os.ErrNotExist) {
		t.Fatal(readErr)
	}
	return res.Status(), string(body), nil
}

func echoPathHandler(w http.ResponseWriter, r *http.Request) {
	if r.Close {
		http.Error(w, "the tunnel asked to close the connection", http.StatusTeapot)
		return
	}
	_, _ = io.WriteString(w, "body of "+r.URL.Path)
}

func waitFor(t *testing.T, what string, cond func() bool) {
	t.Helper()
	deadline := time.Now().Add(5 * time.Second)
	for !cond() {
		if time.Now().After(deadline) {
			t.Fatalf("timed out waiting for %s", what)
		}
		time.Sleep(5 * time.Millisecond)
	}
}

func TestTunnelPoolParallelRequestsCostOneDial(t *testing.T) {
	h := newFakeTunnelHost(t, echoPathHandler)
	h.dialDelay = 30 * time.Millisecond
	useTestPool(t, h, time.Minute, time.Minute)
	id, node := testPeers(t)

	const n = 8
	var wg sync.WaitGroup
	errs := make(chan error, n)
	for i := range n {
		wg.Add(1)
		go func() {
			defer wg.Done()
			path := fmt.Sprintf("/api/assets/t/img%d.png", i)
			status, body, err := fetchText(t, id, node, path)
			if err != nil {
				errs <- err
				return
			}
			if status != http.StatusOK || body != "body of "+path {
				errs <- fmt.Errorf("%s: status %d body %q", path, status, body)
			}
		}()
	}
	wg.Wait()
	close(errs)
	for err := range errs {
		t.Error(err)
	}
	if got := h.dials.Load(); got != 1 {
		t.Fatalf("%d parallel requests dialed %d sessions, want 1", n, got)
	}
}

func TestTunnelPoolDialFailureAnswersEveryWaiterOnce(t *testing.T) {
	h := newFakeTunnelHost(t, echoPathHandler)
	h.dialDelay = 30 * time.Millisecond
	h.dialErr = errors.New("the node is offline (4404)")
	useTestPool(t, h, time.Minute, time.Minute)
	id, node := testPeers(t)

	const n = 5
	var wg sync.WaitGroup
	var failed atomic.Int32
	for range n {
		wg.Add(1)
		go func() {
			defer wg.Done()
			if _, _, err := fetchText(t, id, node, "/x"); err != nil && strings.Contains(err.Error(), "offline") {
				failed.Add(1)
			}
		}()
	}
	wg.Wait()
	if failed.Load() != n {
		t.Fatalf("%d of %d requests failed with the dial's error", failed.Load(), n)
	}
	if got := h.dials.Load(); got != 1 {
		t.Fatalf("an offline node was dialed %d times for %d parallel requests, want 1", got, n)
	}
}

func TestTunnelPoolSequentialRequestsReuseOneSession(t *testing.T) {
	h := newFakeTunnelHost(t, echoPathHandler)
	useRetainingTestPool(t, h, time.Minute, time.Minute)
	id, node := testPeers(t)
	for i := range 10 {
		path := fmt.Sprintf("/f%d", i)
		status, body, err := fetchText(t, id, node, path)
		if err != nil || status != http.StatusOK || body != "body of "+path {
			t.Fatalf("request %d: status %d body %q err %v", i, status, body, err)
		}
	}
	if got := h.dials.Load(); got != 1 {
		t.Fatalf("10 sequential requests dialed %d sessions, want 1", got)
	}
}

func TestTunnelPoolLongTransferGetsASecondSessionWithinTheCap(t *testing.T) {
	release := make(chan struct{})
	var slowStarted sync.WaitGroup
	slowStarted.Add(2)
	h := newFakeTunnelHost(t, func(w http.ResponseWriter, r *http.Request) {
		if strings.HasPrefix(r.URL.Path, "/slow") {
			slowStarted.Done()
			<-release
		}
		echoPathHandler(w, r)
	})
	useTestPool(t, h, 50*time.Millisecond, time.Minute)
	id, node := testPeers(t)

	slow := make(chan error, 2)
	go func() { _, _, err := fetchText(t, id, node, "/slow1"); slow <- err }()
	waitFor(t, "the first slow request to dial", func() bool { return h.dials.Load() == 1 })
	// The second request waits out the busy grace behind the first, then gets its own session.
	go func() { _, _, err := fetchText(t, id, node, "/slow2"); slow <- err }()
	slowStarted.Wait()
	if got := h.dials.Load(); got != 2 {
		t.Fatalf("dials = %d with two long transfers, want 2", got)
	}
	// Both sessions are busy and the node is at its cap: a third request waits for one instead of dialing.
	third := make(chan error, 1)
	go func() { _, _, err := fetchText(t, id, node, "/fast"); third <- err }()
	time.Sleep(200 * time.Millisecond)
	if got := h.dials.Load(); got != 2 {
		t.Fatalf("dials = %d past the per-node cap of %d", got, tunnelPoolMaxLive)
	}
	close(release)
	for range 2 {
		if err := <-slow; err != nil {
			t.Fatal(err)
		}
	}
	if err := <-third; err != nil {
		t.Fatal(err)
	}
	if got := h.dials.Load(); got != 2 {
		t.Fatalf("dials = %d, want 2", got)
	}
}

func TestTunnelPoolIdleExpiryClosesTheSession(t *testing.T) {
	h := newFakeTunnelHost(t, echoPathHandler)
	p := useRetainingTestPool(t, h, time.Minute, 100*time.Millisecond)
	id, node := testPeers(t)
	if _, _, err := fetchText(t, id, node, "/a"); err != nil {
		t.Fatal(err)
	}
	waitFor(t, "the idle session to close at the host", func() bool { return h.closedConns() == 1 })
	p.mu.Lock()
	left := len(p.nodes)
	p.mu.Unlock()
	if left != 0 {
		t.Fatalf("the pool still tracks %d nodes after its only session expired", left)
	}
	if _, _, err := fetchText(t, id, node, "/b"); err != nil {
		t.Fatal(err)
	}
	if got := h.dials.Load(); got != 2 {
		t.Fatalf("dials = %d, want a fresh dial after expiry (2)", got)
	}
}

func TestTunnelPoolDeadSessionIsReplacedWithoutFailingTheRequest(t *testing.T) {
	cases := map[string]func(s *fakeStream){
		// The OS killed the socket in background and the stream has not noticed: the request fails on it first.
		"unnoticed": func(s *fakeStream) { s.killUnnoticed() },
		// The stream noticed its end: the health check drops it before use.
		"noticed": func(s *fakeStream) { s.killUnnoticed(); s.dead.Store(true) },
	}
	for name, kill := range cases {
		t.Run(name, func(t *testing.T) {
			h := newFakeTunnelHost(t, echoPathHandler)
			useRetainingTestPool(t, h, time.Minute, time.Minute)
			id, node := testPeers(t)
			if _, _, err := fetchText(t, id, node, "/before"); err != nil {
				t.Fatal(err)
			}
			kill(h.stream(0))
			status, body, err := fetchText(t, id, node, "/after-resume")
			if err != nil || status != http.StatusOK || body != "body of /after-resume" {
				t.Fatalf("first request after the session died: status %d body %q err %v", status, body, err)
			}
			if got := h.dials.Load(); got != 2 {
				t.Fatalf("dials = %d, want 2 (the dead session replaced once)", got)
			}
		})
	}
}

func TestTunnelPoolHostThatAnswersAndDiesIsRetriedForGet(t *testing.T) {
	// The reused session takes the request and dies before a byte of the answer: a GET is safe to send again.
	var served atomic.Int32
	h := newFakeTunnelHost(t, func(w http.ResponseWriter, r *http.Request) {
		if served.Add(1) == 2 {
			conn, _, err := w.(http.Hijacker).Hijack()
			if err == nil {
				_ = conn.Close()
			}
			return
		}
		echoPathHandler(w, r)
	})
	useRetainingTestPool(t, h, time.Minute, time.Minute)
	id, node := testPeers(t)
	if _, _, err := fetchText(t, id, node, "/one"); err != nil {
		t.Fatal(err)
	}
	status, body, err := fetchText(t, id, node, "/two")
	if err != nil || status != http.StatusOK || body != "body of /two" {
		t.Fatalf("status %d body %q err %v", status, body, err)
	}
	if got := h.dials.Load(); got != 2 {
		t.Fatalf("dials = %d, want 2", got)
	}
}

func TestTunnelPoolUploadIsNeverSentTwice(t *testing.T) {
	// The reused session takes the whole upload and dies before answering: the host may have stored it, so the upload
	// fails instead of being repeated.
	var uploads atomic.Int32
	h := newFakeTunnelHost(t, func(w http.ResponseWriter, r *http.Request) {
		if r.Method == http.MethodPost {
			_, _ = io.Copy(io.Discard, r.Body)
			uploads.Add(1)
			conn, _, err := w.(http.Hijacker).Hijack()
			if err == nil {
				_ = conn.Close()
			}
			return
		}
		echoPathHandler(w, r)
	})
	useRetainingTestPool(t, h, time.Minute, time.Minute)
	id, node := testPeers(t)
	if _, _, err := fetchText(t, id, node, "/warm"); err != nil {
		t.Fatal(err)
	}
	_, err := NewOp().UploadBytes(id, node, "goat2", http.MethodPost, "/api/attachments/upload/t", "", []byte("payload"), 10_000)
	if err == nil {
		t.Fatal("an upload whose answer was lost reported success")
	}
	if got := uploads.Load(); got != 1 {
		t.Fatalf("the host received the upload %d times, want 1", got)
	}
}

// The session died while idle: its idle watch saw the end, so the upload never touched it and goes to a fresh one.
func TestTunnelPoolUploadMovesToAFreshSessionWhenItCouldNotBeSent(t *testing.T) {
	var uploads atomic.Int32
	h := newFakeTunnelHost(t, func(w http.ResponseWriter, r *http.Request) {
		if r.Method == http.MethodPost {
			data, _ := io.ReadAll(r.Body)
			uploads.Add(1)
			_, _ = io.WriteString(w, "stored "+string(data))
			return
		}
		echoPathHandler(w, r)
	})
	useRetainingTestPool(t, h, time.Minute, time.Minute)
	id, node := testPeers(t)
	if _, _, err := fetchText(t, id, node, "/warm"); err != nil {
		t.Fatal(err)
	}
	h.stream(0).killUnnoticed()
	waitFor(t, "the idle watch to see the session end", func() bool {
		p := tunnelPool
		p.mu.Lock()
		defer p.mu.Unlock()
		np := p.nodes[tunnelPoolKey(id, node, "goat2")]
		return np != nil && len(np.idle) == 1 && np.idle[0].spoiled.Load()
	})
	res, err := NewOp().UploadBytes(id, node, "goat2", http.MethodPost, "/api/attachments/upload/t", "", []byte("payload"), 10_000)
	if err != nil {
		t.Fatal(err)
	}
	if res.Status() != http.StatusOK || res.Body() != "stored payload" || uploads.Load() != 1 {
		t.Fatalf("status %d body %q uploads %d", res.Status(), res.Body(), uploads.Load())
	}
	if got := h.dials.Load(); got != 2 {
		t.Fatalf("dials = %d, want 2", got)
	}
}

func TestEvictTunnelSessionsMakesTheNextRequestDialFresh(t *testing.T) {
	h := newFakeTunnelHost(t, echoPathHandler)
	useRetainingTestPool(t, h, time.Minute, time.Minute)
	id, node := testPeers(t)
	if _, _, err := fetchText(t, id, node, "/a"); err != nil {
		t.Fatal(err)
	}
	if got := EvictTunnelSessions(); got != 1 {
		t.Fatalf("EvictTunnelSessions closed %d sessions, want 1", got)
	}
	waitFor(t, "the evicted session to close at the host", func() bool { return h.closedConns() == 1 })
	if _, _, err := fetchText(t, id, node, "/b"); err != nil {
		t.Fatal(err)
	}
	if got := h.dials.Load(); got != 2 {
		t.Fatalf("dials = %d, want 2", got)
	}
}

func TestEvictTunnelSessionsKeepsBusySessionsOutOfThePool(t *testing.T) {
	release := make(chan struct{})
	started := make(chan struct{})
	h := newFakeTunnelHost(t, func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path == "/busy" {
			close(started)
			<-release
		}
		echoPathHandler(w, r)
	})
	useRetainingTestPool(t, h, time.Minute, time.Minute)
	id, node := testPeers(t)
	done := make(chan error, 1)
	go func() { _, _, err := fetchText(t, id, node, "/busy"); done <- err }()
	<-started
	EvictTunnelSessions()
	close(release)
	if err := <-done; err != nil {
		t.Fatal(err)
	}
	waitFor(t, "the session that was busy during the eviction to close", func() bool { return h.closedConns() == 1 })
	if _, _, err := fetchText(t, id, node, "/next"); err != nil {
		t.Fatal(err)
	}
	if got := h.dials.Load(); got != 2 {
		t.Fatalf("dials = %d, want 2", got)
	}
}

func TestTunnelPoolDropsASessionTheHostCloses(t *testing.T) {
	h := newFakeTunnelHost(t, func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("Connection", "close")
		echoPathHandler(w, r)
	})
	useRetainingTestPool(t, h, time.Minute, time.Minute)
	id, node := testPeers(t)
	for _, path := range []string{"/a", "/b"} {
		if status, _, err := fetchText(t, id, node, path); err != nil || status != http.StatusOK {
			t.Fatalf("%s: status %d err %v", path, status, err)
		}
	}
	if got := h.dials.Load(); got != 2 {
		t.Fatalf("dials = %d, want one per request when the host closes each connection", got)
	}
}

func TestTunnelPoolCancelWhileWaitingLeavesTheSessionForOthers(t *testing.T) {
	h := newFakeTunnelHost(t, echoPathHandler)
	h.dialDelay = 100 * time.Millisecond
	p := useRetainingTestPool(t, h, time.Minute, time.Minute)
	id, node := testPeers(t)
	op := NewOp()
	done := make(chan error, 1)
	go func() {
		_, err := op.FetchToSink(id, node, "goat2", http.MethodGet, "/x", "", filepath.Join(t.TempDir(), "s"), 0, 10_000)
		done <- err
	}()
	waitFor(t, "the dial to start", func() bool { return h.dials.Load() == 1 })
	op.Cancel()
	if err := <-done; err == nil {
		t.Fatal("a cancelled request succeeded")
	}
	waitFor(t, "the dialed session to become idle", func() bool {
		p.mu.Lock()
		defer p.mu.Unlock()
		np := p.nodes[tunnelPoolKey(id, node, "goat2")]
		return np != nil && len(np.idle) == 1
	})
	if _, _, err := fetchText(t, id, node, "/y"); err != nil {
		t.Fatal(err)
	}
	if got := h.dials.Load(); got != 1 {
		t.Fatalf("dials = %d, want 1", got)
	}
}

// TestMeasureTunnelSequentialMedia is a measurement, not a check: GOAT_PEN_MEASURE_RTT_MS=<ms> runs 10 sequential media
// requests on loopback with a dial that costs 3 round trips (relay WebSocket, Noise handshake, key confirmation) and a
// request that costs 1, and prints the time and the dials.
func TestMeasureTunnelSequentialMedia(t *testing.T) {
	raw := os.Getenv("GOAT_PEN_MEASURE_RTT_MS")
	if raw == "" {
		t.Skip("set GOAT_PEN_MEASURE_RTT_MS to measure")
	}
	var rttMs int
	if _, err := fmt.Sscan(raw, &rttMs); err != nil || rttMs <= 0 {
		t.Fatalf("bad GOAT_PEN_MEASURE_RTT_MS %q", raw)
	}
	rtt := time.Duration(rttMs) * time.Millisecond
	payload := strings.Repeat("x", 64*1024)
	h := newFakeTunnelHost(t, func(w http.ResponseWriter, r *http.Request) {
		time.Sleep(rtt)
		_, _ = io.WriteString(w, payload)
	})
	h.dialDelay = 3 * rtt
	useTestPool(t, h, tunnelPoolBusyGrace, tunnelPoolIdleTimeout)
	id, node := testPeers(t)
	start := time.Now()
	for i := range 10 {
		sink := filepath.Join(t.TempDir(), "sink")
		res, err := NewOp().FetchToSink(id, node, "goat2", http.MethodGet, fmt.Sprintf("/api/assets/t/%d.jpg", i), "", sink, 0, 10_000)
		if err != nil || res.BytesWritten() != int64(len(payload)) {
			t.Fatalf("request %d: %v", i, err)
		}
	}
	t.Logf("rtt %v: 10 sequential media requests took %v with %d dials", rtt, time.Since(start).Round(time.Millisecond), h.dials.Load())
}

func TestTunnelPoolUploadTheHostStartedIsNotRepeated(t *testing.T) {
	// The reused session dies while the upload's body is being written, after the host read its head and part of the
	// body: the host may already act on it, so the upload fails instead of starting again.
	var started atomic.Int32
	h := newFakeTunnelHost(t, func(w http.ResponseWriter, r *http.Request) {
		if r.Method == http.MethodPost {
			started.Add(1)
			_, _ = io.ReadFull(r.Body, make([]byte, 1024))
			conn, _, err := w.(http.Hijacker).Hijack()
			if err == nil {
				_ = conn.Close()
			}
			return
		}
		echoPathHandler(w, r)
	})
	useRetainingTestPool(t, h, time.Minute, time.Minute)
	id, node := testPeers(t)
	if _, _, err := fetchText(t, id, node, "/warm"); err != nil {
		t.Fatal(err)
	}
	payload := make([]byte, 1<<20)
	if _, err := NewOp().UploadBytes(id, node, "goat2", http.MethodPost, "/api/attachments/upload/t", "", payload, 10_000); err == nil {
		t.Fatal("an upload cut while it was being sent reported success")
	}
	if got := started.Load(); got != 1 {
		t.Fatalf("the host started the upload %d times, want 1", got)
	}
}

// rawTunnelHost answers each fake session with a script: for request i on a session it writes responses[i] and then,
// when extra[i] is set, writes those bytes after a pause (a host that sent more than the response it promised).
func rawTunnelDial(t *testing.T, dials *atomic.Int32, script func(session int, path string) (resp, extra string)) tunnelDialFunc {
	return func(_ *mobile.DialAttempt, _ *mobile.Identity, _ *mobile.Node, _ string, _ int) (penStream, error) {
		n := int(dials.Add(1))
		phone, host := net.Pipe()
		go func() {
			defer host.Close()
			br := bufio.NewReader(host)
			for {
				req, err := http.ReadRequest(br)
				if err != nil {
					return
				}
				_, _ = io.Copy(io.Discard, req.Body)
				resp, extra := script(n, req.URL.Path)
				if _, err := io.WriteString(host, resp); err != nil {
					return
				}
				if extra != "" {
					time.Sleep(30 * time.Millisecond)
					if _, err := io.WriteString(host, extra); err != nil {
						return
					}
				}
			}
		}()
		return &fakeStream{Conn: phone, host: host}, nil
	}
}

func okResponse(body string) string {
	return fmt.Sprintf("HTTP/1.1 200 OK\r\nContent-Length: %d\r\n\r\n%s", len(body), body)
}

func TestTunnelPoolNeverReadsStrayBytesAsTheNextResponse(t *testing.T) {
	var dials atomic.Int32
	p := newSessionPool(rawTunnelDial(t, &dials, func(session int, path string) (string, string) {
		if path == "/first" {
			// A host bug: a second response nobody asked for, after the first.
			return okResponse("first"), okResponse("STALE")
		}
		return okResponse(fmt.Sprintf("fresh from session %d", session)), ""
	}))
	p.busyGrace, p.idleTimeout, p.maxIdle = time.Minute, time.Minute, 1
	old := tunnelPool
	tunnelPool = p
	t.Cleanup(func() { p.evict(); tunnelPool = old })
	id, node := testPeers(t)
	if _, body, err := fetchText(t, id, node, "/first"); err != nil || body != "first" {
		t.Fatalf("first: %q %v", body, err)
	}
	time.Sleep(100 * time.Millisecond) // the stray response arrives while the session is idle
	_, body, err := fetchText(t, id, node, "/second")
	if err != nil || body != "fresh from session 2" {
		t.Fatalf("second request got %q (%v), want the answer of a fresh session", body, err)
	}
}

func TestTunnelPoolEndsTheSessionAfterAResponseWithoutADelimiter(t *testing.T) {
	h := newFakeTunnelHost(t, echoPathHandler)
	useRetainingTestPool(t, h, time.Minute, time.Minute)
	id, node := testPeers(t)
	sink := filepath.Join(t.TempDir(), "sink")
	if _, err := NewOp().FetchToSink(id, node, "goat2", http.MethodHead, "/h", "", sink, 0, 10_000); err != nil {
		t.Fatal(err)
	}
	if _, _, err := fetchText(t, id, node, "/after-head"); err != nil {
		t.Fatal(err)
	}
	if got := h.dials.Load(); got != 2 {
		t.Fatalf("dials = %d, want a fresh session after HEAD (2)", got)
	}
}

func TestTunnelPoolFreesItsIdleSlotBeforeAnotherDialToTheNode(t *testing.T) {
	h := newFakeTunnelHost(t, echoPathHandler)
	p := useRetainingTestPool(t, h, time.Minute, time.Minute)
	id, node := testPeers(t)
	if _, _, err := fetchText(t, id, node, "/a"); err != nil {
		t.Fatal(err)
	}
	p.closeIdleForNode(id, node)
	// Closed by the time it returns: the dial that follows never shares the node's phone slots with it.
	if _, err := h.stream(0).Write([]byte("x")); err == nil {
		t.Fatal("the idle session is still open after closeIdleForNode returned")
	}
	if _, _, err := fetchText(t, id, node, "/b"); err != nil {
		t.Fatal(err)
	}
	if got := h.dials.Load(); got != 2 {
		t.Fatalf("dials = %d, want 2", got)
	}
}

func TestTunnelPoolSecondDialFailureAnswersTheRequestThatAskedForIt(t *testing.T) {
	release := make(chan struct{})
	started := make(chan struct{})
	h := newFakeTunnelHost(t, func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path == "/busy" {
			close(started)
			<-release
		}
		echoPathHandler(w, r)
	})
	useTestPool(t, h, 50*time.Millisecond, time.Minute)
	id, node := testPeers(t)
	busy := make(chan error, 1)
	go func() { _, _, err := fetchText(t, id, node, "/busy"); busy <- err }()
	<-started
	h.setDialErr(errors.New("the node is offline (4404)"))
	second := make(chan error, 1)
	go func() { _, _, err := fetchText(t, id, node, "/second"); second <- err }()
	select {
	case err := <-second:
		if err == nil || !strings.Contains(err.Error(), "offline") {
			t.Fatalf("second request: %v, want the failed dial's error", err)
		}
	case <-time.After(5 * time.Second):
		t.Fatal("the request whose dial failed still waits behind the busy session")
	}
	close(release)
	if err := <-busy; err != nil {
		t.Fatal(err)
	}
}

func TestTunnelPoolDropsASessionDialedBeforeAnEviction(t *testing.T) {
	h := newFakeTunnelHost(t, echoPathHandler)
	h.dialDelay = 150 * time.Millisecond
	useTestPool(t, h, time.Minute, time.Minute)
	id, node := testPeers(t)
	done := make(chan error, 1)
	go func() { _, _, err := fetchText(t, id, node, "/x"); done <- err }()
	waitFor(t, "the dial to start", func() bool { return h.dials.Load() == 1 })
	EvictTunnelSessions() // the network path changed while the dial was on its way
	if err := <-done; err != nil {
		t.Fatal(err)
	}
	if got := h.dials.Load(); got != 2 {
		t.Fatalf("dials = %d, want 2 (the pre-eviction session dropped, a fresh one dialed)", got)
	}
	waitFor(t, "the pre-eviction session to close", func() bool { return h.closedConns() >= 1 })
}

func (h *fakeTunnelHost) openStats() (open, maxOpen int) {
	h.mu.Lock()
	defer h.mu.Unlock()
	return h.open, h.maxOpen
}

// With idle retention off (the default before Pen contract v1.6), a session closes as soon as its last
// request ends: no phone slot stays taken between requests.
func TestTunnelPoolReturnsEverySessionWhenTheLastRequestEnds(t *testing.T) {
	// The burst shares one session only if every request reaches the pool while the first is still at the host: hold
	// the host until the other three are proven to wait in the pool (milestone), so a late goroutine never finds the
	// session already closed and dials again.
	gate, entered := make(chan struct{}), make(chan struct{}, 4)
	h := newFakeTunnelHost(t, func(w http.ResponseWriter, r *http.Request) {
		if strings.HasPrefix(r.URL.Path, "/burst") {
			entered <- struct{}{}
			<-gate
		}
		echoPathHandler(w, r)
	})
	p := useTestPool(t, h, time.Minute, time.Minute)
	id, node := testPeers(t)
	var wg sync.WaitGroup
	for i := range 4 {
		wg.Add(1)
		go func() {
			defer wg.Done()
			if _, _, err := fetchText(t, id, node, fmt.Sprintf("/burst%d", i)); err != nil {
				t.Error(err)
			}
		}()
	}
	select {
	case <-entered:
	case <-time.After(10 * time.Second):
		t.Fatal("no burst request reached the host")
	}
	waitFor(t, "the other three requests to wait in the pool", func() bool {
		p.mu.Lock()
		defer p.mu.Unlock()
		waiting := 0
		for _, np := range p.nodes {
			waiting += len(np.waiters)
		}
		return waiting == 3
	})
	close(gate)
	wg.Wait()
	waitFor(t, "every session to close", func() bool { open, _ := h.openStats(); return open == 0 })
	p.mu.Lock()
	left := len(p.nodes)
	p.mu.Unlock()
	if left != 0 {
		t.Fatalf("the pool still tracks %d nodes after the last request ended", left)
	}
	if _, _, err := fetchText(t, id, node, "/later"); err != nil {
		t.Fatal(err)
	}
	waitFor(t, "the later session to close", func() bool { open, _ := h.openStats(); return open == 0 })
	if got := h.dials.Load(); got != 2 {
		t.Fatalf("dials = %d, want 2 (one shared by the burst, one later)", got)
	}
}

// A burst never holds more sessions than the tunnel's two concurrent requests did before the pool: the pool caps a
// node at tunnelPoolMaxLive whatever the number of requests.
func TestTunnelPoolBurstNeverHoldsMoreThanTwoSessions(t *testing.T) {
	h := newFakeTunnelHost(t, func(w http.ResponseWriter, r *http.Request) {
		time.Sleep(100 * time.Millisecond)
		echoPathHandler(w, r)
	})
	useTestPool(t, h, tunnelPoolBusyGrace, tunnelPoolIdleTimeout)
	id, node := testPeers(t)
	var wg sync.WaitGroup
	for i := range 8 {
		wg.Add(1)
		go func() {
			defer wg.Done()
			if _, _, err := fetchText(t, id, node, fmt.Sprintf("/slow%d", i)); err != nil {
				t.Error(err)
			}
		}()
	}
	wg.Wait()
	waitFor(t, "every session to close", func() bool { open, _ := h.openStats(); return open == 0 })
	if _, maxOpen := h.openStats(); maxOpen > tunnelPoolMaxLive {
		t.Fatalf("a burst of 8 held %d sessions at once, want at most %d", maxOpen, tunnelPoolMaxLive)
	}
	if got := h.dials.Load(); got > tunnelPoolMaxLive {
		t.Fatalf("a burst of 8 dialed %d sessions, want at most %d", got, tunnelPoolMaxLive)
	}
}

// TestMeasureTunnelBurst is a measurement, not a check: GOAT_PEN_MEASURE_RTT_MS=<ms> runs 8 media requests at once on
// loopback (dial 3 round trips, request 1) and prints the time, the dials and the most sessions open at once.
// GOAT_PEN_MEASURE_CAP=<n> lets at most n of them run at a time, as the app's JS tunnel queue does (2).
func TestMeasureTunnelBurst(t *testing.T) {
	raw := os.Getenv("GOAT_PEN_MEASURE_RTT_MS")
	if raw == "" {
		t.Skip("set GOAT_PEN_MEASURE_RTT_MS to measure")
	}
	var rttMs int
	if _, err := fmt.Sscan(raw, &rttMs); err != nil || rttMs <= 0 {
		t.Fatalf("bad GOAT_PEN_MEASURE_RTT_MS %q", raw)
	}
	rtt := time.Duration(rttMs) * time.Millisecond
	capacity := 8
	if raw := os.Getenv("GOAT_PEN_MEASURE_CAP"); raw != "" {
		if _, err := fmt.Sscan(raw, &capacity); err != nil || capacity <= 0 {
			t.Fatalf("bad GOAT_PEN_MEASURE_CAP %q", raw)
		}
	}
	slots := make(chan struct{}, capacity)
	payload := strings.Repeat("x", 64*1024)
	h := newFakeTunnelHost(t, func(w http.ResponseWriter, r *http.Request) {
		time.Sleep(rtt)
		_, _ = io.WriteString(w, payload)
	})
	h.dialDelay = 3 * rtt
	useTestPool(t, h, tunnelPoolBusyGrace, tunnelPoolIdleTimeout)
	id, node := testPeers(t)
	start := time.Now()
	var wg sync.WaitGroup
	for i := range 8 {
		wg.Add(1)
		go func() {
			defer wg.Done()
			slots <- struct{}{}
			defer func() { <-slots }()
			sink := filepath.Join(t.TempDir(), "sink")
			if _, err := NewOp().FetchToSink(id, node, "goat2", http.MethodGet, fmt.Sprintf("/api/assets/t/%d.jpg", i), "", sink, 0, 10_000); err != nil {
				t.Error(err)
			}
		}()
	}
	wg.Wait()
	_, maxOpen := h.openStats()
	t.Logf("rtt %v, at most %d at a time: 8 media requests took %v with %d dials, at most %d sessions open", rtt, capacity, time.Since(start).Round(time.Millisecond), h.dials.Load(), maxOpen)
}

// A session that is still closing counts against the node's cap: requests one after another never hold more than two
// sessions at once, however slow each close is.
func TestTunnelPoolCountsClosingSessionsAgainstTheCap(t *testing.T) {
	h := newFakeTunnelHost(t, echoPathHandler)
	h.closeDelay = 150 * time.Millisecond
	useTestPool(t, h, tunnelPoolBusyGrace, tunnelPoolIdleTimeout)
	id, node := testPeers(t)
	for i := range 4 {
		if _, _, err := fetchText(t, id, node, fmt.Sprintf("/next%d", i)); err != nil {
			t.Fatal(err)
		}
	}
	waitFor(t, "every session to close", func() bool { open, _ := h.openStats(); return open == 0 })
	if _, maxOpen := h.openStats(); maxOpen > tunnelPoolMaxLive {
		t.Fatalf("4 requests in a row held %d sessions at once while earlier ones were closing, want at most %d", maxOpen, tunnelPoolMaxLive)
	}
}

// From Pen contract v1.6 a node answers phone-slot pressure with 4429 (busy), which the phone retries, never 4401, so
// the default pool keeps one idle session per node again (coordinator 2026-12-04: flip after the first published
// Nightly carrying the v1.6 node, 4d44f3cefb4): requests one after another share one dial.
func TestTheDefaultPoolKeepsOneIdleSessionPerNode(t *testing.T) {
	h := newFakeTunnelHost(t, echoPathHandler)
	p := newSessionPool(h.dial)
	if p.maxIdle != 1 {
		t.Errorf("default maxIdle = %d, want 1", p.maxIdle)
	}
	old := tunnelPool
	tunnelPool = p
	t.Cleanup(func() {
		p.evict()
		tunnelPool = old
	})
	id, node := testPeers(t)
	for i := range 3 {
		if _, _, err := fetchText(t, id, node, fmt.Sprintf("/seq%d", i)); err != nil {
			t.Fatal(err)
		}
	}
	if got := h.dials.Load(); got != 1 {
		t.Fatalf("dials = %d for three requests one after another, want 1 (the idle session reused)", got)
	}
}

// stuckStream is an idle session whose Close does not return until released (a relay socket's close handshake on a
// path that died while the app was in the background); its reads end when it is released.
type stuckStream struct {
	release chan struct{}
	closing chan struct{}
	once    sync.Once
}

func (s *stuckStream) Read([]byte) (int, error)    { <-s.release; return 0, io.EOF }
func (s *stuckStream) Write(p []byte) (int, error) { return len(p), nil }
func (s *stuckStream) Close() error {
	s.once.Do(func() { close(s.closing) })
	<-s.release
	return nil
}

// A Rust socket's dial frees its key's idle Go HTTP sessions at the node through the export (mobile Pen L2-E); another
// key's idle session at the same node stays.
func TestCloseIdleTunnelSessionsForNodeClosesOnlyThatKeysSessions(t *testing.T) {
	h := newFakeTunnelHost(t, echoPathHandler)
	useRetainingTestPool(t, h, tunnelPoolBusyGrace, tunnelPoolIdleTimeout)
	idA, node := testPeers(t)
	idB, err := mobile.NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	for _, id := range []*mobile.Identity{idA, idB} {
		if _, _, err := fetchText(t, id, node, "/k"); err != nil {
			t.Fatal(err)
		}
	}
	if open, _ := h.openStats(); open != 2 {
		t.Fatalf("open sessions = %d, want one idle per key", open)
	}
	CloseIdleTunnelSessionsForNode(idA.NoisePub(), node.NodeID())
	waitFor(t, "key A's idle session to close at the host", func() bool { return h.closedConns() >= 1 })
	if got := h.closedConns(); got != 1 {
		t.Fatalf("closed = %d, want only key A's idle session", got)
	}
	if open, _ := h.openStats(); open != 1 {
		t.Fatalf("open sessions = %d, want key B's", open)
	}
}

// A WebSocket, pairing or media dial frees the node's idle HTTP sessions first; one whose close never answers must not
// hold that dial (the phone reconnecting after a background stay) for the close handshake's timeouts.
func TestCloseIdleForNodeDoesNotWaitForAStuckClose(t *testing.T) {
	p := newSessionPool(nil)
	id, node := testPeers(t)
	stuck := &stuckStream{release: make(chan struct{}), closing: make(chan struct{})}
	key := tunnelPoolKey(id, node, "goat2")
	c := newTunnelConn(stuck)
	np := &nodePool{key: key, live: 1, idle: []*tunnelConn{c}}
	c.np = np
	p.mu.Lock()
	p.nodes[key] = np
	p.mu.Unlock()

	returned := make(chan struct{})
	go func() { p.closeIdleForNode(id, node); close(returned) }()
	select {
	case <-returned:
	case <-time.After(2 * time.Second):
		close(stuck.release)
		<-returned
		t.Fatal("closeIdleForNode waited for an idle session's close that never answers")
	}
	select {
	case <-stuck.closing:
	case <-time.After(10 * time.Second):
		t.Fatal("the idle session was never closed")
	}
	close(stuck.release)
	waitFor(t, "the stuck session to be uncounted after its close returned", func() bool {
		p.mu.Lock()
		defer p.mu.Unlock()
		_, held := p.nodes[key]
		return !held
	})
}
