package penbridge

import (
	"context"
	"errors"
	"fmt"
	"net/http"
	"net/http/httptest"
	"path/filepath"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/coder/websocket"
	"github.com/goat-si/goat/apps/pen/mobile"
)

// A network reset cancels the old GET, then retires the old path. The GET can
// return while its pooled dial is still waiting for Noise message 2. Hold the
// peer's close acknowledgement until the next batch is queued behind that dial.
func TestTunnelPoolEvictedHandshake(t *testing.T) {
	started, readClose := make(chan struct{}), make(chan struct{})
	closed := make(chan websocket.StatusCode, 1)
	ctx, cancel := context.WithTimeout(t.Context(), 20*time.Second)
	defer cancel()
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if !strings.HasPrefix(r.URL.Path, "/v1/client/") {
			http.NotFound(w, r)
			return
		}
		ws, err := websocket.Accept(w, r, nil)
		if err != nil {
			t.Error(err)
			return
		}
		defer ws.CloseNow()
		if typ, _, err := ws.Read(ctx); err != nil || typ != websocket.MessageBinary {
			t.Errorf("first handshake frame: %v, %v", typ, err)
			return
		}
		close(started)
		select {
		case <-readClose:
		case <-ctx.Done():
			return
		}
		_, _, err = ws.Read(ctx)
		closed <- websocket.CloseStatus(err)
	}))
	defer srv.Close()
	id, peer := testPeers(t)
	node, err := mobile.NewNode(peer.NodeID(), peer.NoisePub(), srv.URL)
	if err != nil {
		t.Fatal(err)
	}
	h := newFakeTunnelHost(t, echoPathHandler)
	p := useRetainingTestPool(t, h, time.Minute, time.Minute)
	var first atomic.Bool
	p.dialFn = func(attempt *mobile.DialAttempt, id *mobile.Identity, node *mobile.Node, service string, timeout int) (penStream, error) {
		if !first.Swap(true) {
			return defaultTunnelDial(attempt, id, node, service, 3000)
		}
		return h.dial(attempt, id, node, service, timeout)
	}
	op := NewOp()
	defer op.Cancel()
	done := make(chan error, 1)
	sink := filepath.Join(t.TempDir(), "old")
	go func() {
		_, err := op.FetchToSink(id, node, "goat2", http.MethodGet, "/old", "", sink, 0, 10000)
		done <- err
	}()
	select {
	case <-started:
	case err := <-done:
		t.Fatalf("fetch ended before handshake: %v", err)
	case <-ctx.Done():
		t.Fatal("no handshake")
	}
	op.Cancel()
	if err := <-done; err == nil || err.Error() != "cancelled" {
		t.Fatalf("old fetch: %v", err)
	}
	key := tunnelPoolKey(id, node, "goat2")
	waiters := func(n int) bool {
		p.mu.Lock()
		defer p.mu.Unlock()
		np := p.nodes[key]
		return np != nil && len(np.waiters) == n
	}
	waitFor(t, "old waiter to leave", func() bool { return waiters(0) })
	at := time.Now()
	EvictTunnelSessions()
	const batch = 12
	results := make(chan error, batch)
	for i := range batch {
		go func() {
			path := fmt.Sprintf("/next/%d", i)
			status, body, err := fetchText(t, id, node, path)
			if err == nil && (status != http.StatusOK || body != "body of "+path) {
				err = errors.New("wrong response")
			}
			results <- err
		}()
	}
	waitFor(t, "new requests behind the closing handshake", func() bool { return waiters(batch) })
	close(readClose)
	select {
	case code := <-closed:
		if code != 4408 {
			t.Errorf("handshake close = %d", code)
		}
	case <-ctx.Done():
		t.Fatal("peer did not see a close")
	}
	elapsed := time.Since(at)
	failed := 0
	for range batch {
		if <-results != nil {
			failed++
		}
	}
	t.Logf("peer close after %v, interrupted fetches %d/%d, new path dials %d", elapsed, failed, batch, h.dials.Load())
	if elapsed >= 2*time.Second || failed != 0 || h.dials.Load() != 1 {
		t.Error("wanted prompt setup cancellation and one shared replacement")
	}
}

func TestTunnelPoolStoppedExchange(t *testing.T) {
	h := newFakeTunnelHost(t, echoPathHandler)
	p := useRetainingTestPool(t, h, time.Minute, time.Minute)
	id, node := testPeers(t)
	for i := range 12 {
		o := NewOp()
		o.Cancel()
		if r := p.exchange(o, id, node, fmt.Sprintf("service%d", i), 10000, nil, nil, nil); r.err == nil {
			t.Fatal("stopped request succeeded")
		}
	}
	if n := p.dials.Load(); n != 0 {
		t.Fatalf("already stopped exchanges started %d dials", n)
	}
}

// Only a cancellation of an evicted dial can release waiters for a new
// attempt. A real refusal or capacity signal must survive a concurrent reset.
func TestTunnelPoolEvictionErrors(t *testing.T) {
	for _, cause := range []error{
		context.Canceled, context.DeadlineExceeded, fakeCloseErr{4408, "timeout"},
		fakeCloseErr{4400, "crypto"}, classifyOpen(mobile.ErrNotListed),
		fakeCloseErr{4404, "offline"}, fakeCloseErr{4429, "busy"}, classifyOpen(mobile.ErrRelayOverCap),
	} {
		for _, evict := range []bool{false, true} {
			t.Run(fmt.Sprintf("%v/evict=%t", cause, evict), func(t *testing.T) {
				id, node := testPeers(t)
				h := newFakeTunnelHost(t, echoPathHandler)
				p := useRetainingTestPool(t, h, time.Minute, time.Minute)
				offline := fakeCloseErr{4404, "replacement offline"}
				p.dialFn = func(_ *mobile.DialAttempt, _ *mobile.Identity, _ *mobile.Node, _ string, _ int) (penStream, error) {
					if p.dials.Load() > 1 {
						return nil, offline
					}
					if evict {
						EvictTunnelSessions()
					}
					return nil, cause
				}
				want, count := cause, int64(1)
				if evict && (cause == context.Canceled || CloseCodeOf(cause) == 4408) {
					want, count = offline, 2
				}
				_, _, err := fetchText(t, id, node, "/error")
				if !errors.Is(err, want) || p.dials.Load() != count {
					t.Fatalf("got %v after %d dials, want %v after %d", err, p.dials.Load(), want, count)
				}
			})
		}
	}
}

func TestTunnelPoolRepeatedSwitches(t *testing.T) {
	id, node := testPeers(t)
	h := newFakeTunnelHost(t, echoPathHandler)
	p := useRetainingTestPool(t, h, time.Minute, time.Minute)
	var active atomic.Int32
	p.dialFn = func(attempt *mobile.DialAttempt, id *mobile.Identity, node *mobile.Node, service string, timeout int) (penStream, error) {
		if active.Add(1) != 1 {
			t.Error("overlapping setup")
		}
		defer active.Add(-1)
		if p.dials.Load() <= 2 {
			EvictTunnelSessions()
			EvictTunnelSessions()
			return nil, context.Canceled
		}
		return h.dial(attempt, id, node, service, timeout)
	}
	_, body, err := fetchText(t, id, node, "/switch")
	if err != nil || body != "body of /switch" || p.dials.Load() != 3 {
		t.Fatalf("after two switches: %q, %v, %d dials", body, err, p.dials.Load())
	}
	for range 12 {
		EvictTunnelSessions()
	}
	if p.dials.Load() != 3 {
		t.Fatal("eviction without demand started setup")
	}
}

// The opener may see stop before acquire has removed its waiter. It must
// not launch a replacement for that waiter, even after several evictions.
func TestTunnelPoolEvictedWithoutDemand(t *testing.T) {
	id, node := testPeers(t)
	h := newFakeTunnelHost(t, echoPathHandler)
	p := useRetainingTestPool(t, h, time.Minute, time.Minute)
	op := NewOp()
	p.dialFn = func(_ *mobile.DialAttempt, _ *mobile.Identity, _ *mobile.Node, _ string, _ int) (penStream, error) {
		op.Cancel()
		EvictTunnelSessions()
		EvictTunnelSessions()
		return nil, context.Canceled
	}
	_, err := op.FetchToSink(id, node, "goat2", http.MethodGet, "/old", "", filepath.Join(t.TempDir(), "old"), 0, 10000)
	if err == nil || err.Error() != "cancelled" {
		t.Fatalf("fetch: %v", err)
	}
	waitFor(t, "evicted setup to drain", func() bool {
		p.mu.Lock()
		defer p.mu.Unlock()
		return len(p.nodes) == 0
	})
	if n := p.dials.Load(); n != 1 {
		t.Fatalf("canceled fetch started %d dials, want only the original", n)
	}
}
