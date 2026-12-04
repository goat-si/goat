package relay

import (
	"context"
	"fmt"
	"net/http"
	"sync"
	"testing"
	"time"

	"github.com/coder/websocket"
)

// fakeNow is a settable clock for the handshake buckets.
type fakeNow struct {
	mu sync.Mutex
	t  time.Time
}

func (f *fakeNow) now() time.Time { f.mu.Lock(); defer f.mu.Unlock(); return f.t }
func (f *fakeNow) add(d time.Duration) {
	f.mu.Lock()
	defer f.mu.Unlock()
	f.t = f.t.Add(d)
}

func rateStand(t *testing.T, ctx context.Context) (*DirectServer, string, chan Conn, *fakeNow) {
	t.Helper()
	ds, url, accept := directStand(t, ctx)
	clock := &fakeNow{t: time.Unix(1_000_000, 0)}
	ds.Now = clock.now
	return ds, url, accept, clock
}

// dialStatus upgrades once and closes at once; it returns the HTTP status of a refused upgrade, or 101.
func dialStatus(t *testing.T, ctx context.Context, ds *DirectServer, url string) int {
	t.Helper()
	ws, res, err := websocket.Dial(ctx, url, nil)
	if err != nil {
		if res == nil {
			t.Fatal(err)
		}
		return res.StatusCode
	}
	ws.CloseNow()
	waitCounts(t, ds, 0, 0)
	return http.StatusSwitchingProtocols
}

// Upgrades the node never answers take a token each from the address's bucket: after DirectHandshakeBurst of them
// the next is refused 429, before any Noise work, and DirectHandshakeRate more come back each second.
func TestDirectRateLimitsUnansweredHandshakesPerAddress(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	ds, url, _, clock := rateStand(t, ctx)
	for i := range DirectHandshakeBurst {
		if got := dialStatus(t, ctx, ds, url); got != http.StatusSwitchingProtocols {
			t.Fatalf("handshake %d answered %d, want an upgrade", i+1, got)
		}
	}
	if got := dialStatus(t, ctx, ds, url); got != http.StatusTooManyRequests {
		t.Fatalf("handshake %d answered %d, want 429", DirectHandshakeBurst+1, got)
	}
	clock.add(time.Second)
	for i := range DirectHandshakeRate {
		if got := dialStatus(t, ctx, ds, url); got != http.StatusSwitchingProtocols {
			t.Fatalf("after a second, handshake %d answered %d, want an upgrade", i+1, got)
		}
	}
	if got := dialStatus(t, ctx, ds, url); got != http.StatusTooManyRequests {
		t.Fatalf("after a second, handshake %d answered %d, want 429", DirectHandshakeRate+1, got)
	}
}

// A session the node authenticates gives its token back, so a paired client opening many sessions is never refused;
// a session the node only answered (an account handshake any key may make) keeps its token spent.
func TestDirectAuthenticatedSessionsGiveTheirHandshakeTokenBack(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	ds, url, accept, _ := rateStand(t, ctx)
	session := func(i int, authenticated bool) {
		t.Helper()
		ws, c := open(t, ctx, url, accept)
		if err := c.Send([]byte("m2")); err != nil {
			t.Fatalf("session %d: answer: %v", i+1, err)
		}
		if _, _, err := ws.Read(ctx); err != nil {
			t.Fatalf("session %d: read the answer: %v", i+1, err)
		}
		if authenticated {
			c.(interface{ Authenticated() }).Authenticated()
			c.(interface{ Authenticated() }).Authenticated() // once only
		}
		ws.CloseNow()
		c.Close(1000)
		waitCounts(t, ds, 0, 0)
	}
	for i := range 3 * DirectHandshakeBurst {
		session(i, true)
	}
	for i := range DirectHandshakeBurst {
		session(i, false)
	}
	if got := dialStatus(t, ctx, ds, url); got != http.StatusTooManyRequests {
		t.Fatalf("after %d answered but unauthenticated sessions, an upgrade answered %d, want 429", DirectHandshakeBurst, got)
	}
}

// The listener's own bucket bounds handshakes from many addresses together, and the per-address buckets stay bounded.
func TestDirectGlobalHandshakeBucketAndBucketBound(t *testing.T) {
	clock := &fakeNow{t: time.Unix(1_000_000, 0)}
	ds := &DirectServer{NodeID: directTestNode, Now: clock.now}
	for i := range DirectGlobalHandshakeBurst {
		if !ds.takeHandshake(fmt.Sprintf("10.0.0.%d", i)) {
			t.Fatalf("address %d refused inside the listener's burst", i)
		}
	}
	if ds.takeHandshake("10.0.1.1") {
		t.Fatal("a new address was admitted with the listener's bucket empty")
	}
	clock.add(time.Second)
	for i := range DirectGlobalHandshakeRate {
		if !ds.takeHandshake(fmt.Sprintf("10.0.2.%d", i)) {
			t.Fatalf("address %d refused after the listener's bucket refilled", i)
		}
	}
	for i := range 3 * directMaxBuckets {
		clock.add(time.Second)
		ds.takeHandshake(fmt.Sprintf("10.1.%d.%d", i/256, i%256))
	}
	ds.mu.Lock()
	n := len(ds.buckets)
	ds.mu.Unlock()
	if n > directMaxBuckets {
		t.Fatalf("%d address buckets, want at most %d", n, directMaxBuckets)
	}
}

// One address holds at most DirectMaxPendingPerAddr pending sockets, and all addresses DirectMaxPending.
func TestDirectPendingSlotsPerAddressAndInAll(t *testing.T) {
	ds := &DirectServer{NodeID: directTestNode}
	for range DirectMaxPendingPerAddr {
		if !ds.reserve("a") {
			t.Fatal("address a refused inside its share")
		}
	}
	if ds.reserve("a") {
		t.Fatal("address a got more than its share of pending slots")
	}
	for range DirectMaxPending - DirectMaxPendingPerAddr {
		if !ds.reserve("b") {
			t.Fatal("address b refused while slots were free")
		}
	}
	if ds.reserve("c") {
		t.Fatal("a pending slot was given past DirectMaxPending")
	}
	ds.mu.Lock()
	ds.unpendLocked("a")
	ds.mu.Unlock()
	if !ds.reserve("c") {
		t.Fatal("a freed slot was not given to another address")
	}
}
