package relay_test

import (
	"context"
	"crypto/tls"
	"crypto/x509"
	"errors"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"os"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/coder/websocket"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
)

// wantHandshakes is the number of client handshakes a node may run at once with one relay.
const wantHandshakes = 16

// slowRelay is a relay whose client upgrades wait until the test lets them through, one per value on let; everything
// else (uplinks, tunnels) goes to a real relay at once.
type slowRelay struct {
	*httptest.Server
	real *relaytest.Server
	// waiting is the upgrades held now, most the largest number ever held, and came all that arrived.
	waiting, most, came atomic.Int64
	let                 chan struct{}
}

func newSlowRelay(t *testing.T) *slowRelay {
	t.Helper()
	s := &slowRelay{real: relaytest.NewUnstarted(), let: make(chan struct{})}
	s.real.Relay.EnableV2Tunnel = true
	closed := make(chan struct{})
	s.Server = httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if !strings.HasPrefix(r.URL.Path, "/v1/client/") {
			s.real.Handler().ServeHTTP(w, r)
			return
		}
		s.came.Add(1)
		n := s.waiting.Add(1)
		for old := s.most.Load(); n > old && !s.most.CompareAndSwap(old, n); old = s.most.Load() {
		}
		select {
		case <-s.let:
		case <-r.Context().Done():
		case <-closed:
		}
		s.waiting.Add(-1)
		ws, err := websocket.Accept(w, r, nil)
		if err != nil {
			return
		}
		defer ws.CloseNow()
		_, _, _ = ws.Read(r.Context())
	}))
	t.Cleanup(func() {
		close(closed)
		s.real.Close()
		s.CloseClientConnections()
		s.Close()
	})
	return s
}

// fill starts dials until wantHandshakes of them are held by the relay; stop gives them up and waits for them.
func (s *slowRelay) fill(t *testing.T, ctx context.Context) (stop func()) {
	t.Helper()
	fctx, cancel := context.WithCancel(ctx)
	var wg sync.WaitGroup
	for range wantHandshakes {
		wg.Go(func() {
			if c, err := relay.Dial(fctx, s.URL, "held"); err == nil {
				c.Close(1000)
			}
		})
	}
	eventually(t, "the relay to hold a full set of handshakes", func() bool { return s.waiting.Load() == wantHandshakes })
	return func() { cancel(); wg.Wait() }
}

// A burst of dials to one relay runs at most 16 handshakes at once, and every dial still gets its socket.
func TestABurstOfDialsRunsAtMostSixteenHandshakesPerRelay(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 60*time.Second)
	defer cancel()
	s := newSlowRelay(t)
	const dials = 100
	errs := make(chan error, dials)
	for range dials {
		go func() {
			c, err := relay.Dial(ctx, s.URL, "burst")
			if err == nil {
				defer c.Close(1000)
			}
			errs <- err
		}()
	}
	eventually(t, "the first handshakes", func() bool { return s.waiting.Load() >= wantHandshakes })
	for range dials {
		select {
		case s.let <- struct{}{}:
		case <-ctx.Done():
			t.Fatalf("only %d of %d dials reached the relay", s.came.Load(), dials)
		}
	}
	for range dials {
		if err := <-errs; err != nil {
			t.Fatalf("a dial of the burst failed: %v", err)
		}
	}
	t.Logf("%d dials: at most %d handshakes at once", dials, s.most.Load())
	if n := s.most.Load(); n > wantHandshakes {
		t.Fatalf("%d handshakes ran at once with one relay, want at most %d", n, wantHandshakes)
	}
}

// A relay that answers nothing holds up only its own dials.
func TestARelayThatHangsDoesNotDelayAnother(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	dead := newSlowRelay(t)
	defer dead.fill(t, ctx)()
	healthy := relaytest.New()
	defer healthy.Close()
	id := newID(t)
	u, _, _ := startUplink(t, ctx, healthy, id)
	for range 2 * wantHandshakes {
		session(t, ctx, healthy.URL, id.NodeID(), u)
	}
}

// A dial that gives up while it waits for its turn returns at once and leaves nothing behind: a full set of
// handshakes still fits afterwards.
func TestADialCancelledWhileItWaitsGivesItsPlaceBack(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	s := newSlowRelay(t)
	stop := s.fill(t, ctx)
	came := s.came.Load()
	wctx, giveUp := context.WithTimeout(ctx, 50*time.Millisecond)
	defer giveUp()
	if _, err := relay.Dial(wctx, s.URL+"/", "waiter"); !errors.Is(err, context.DeadlineExceeded) {
		t.Fatalf("a dial past the limit returned %v, want its own deadline", err)
	}
	if n := s.came.Load(); n != came {
		t.Fatalf("a dial past the limit reached the relay (%d arrivals, want %d)", n, came)
	}
	stop()
	eventually(t, "the held handshakes to end", func() bool { return s.waiting.Load() == 0 })
	s.fill(t, ctx)()
	eventually(t, "the relay to be forgotten once nothing dials it", func() bool { return relay.RelaysWithHandshakes() == 0 })
}

// Uplinks and tunnels keep a node reachable and carry many sessions each: neither waits for client handshakes.
func TestUplinksAndTunnelsConnectWhileEveryHandshakePlaceIsTaken(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	s := newSlowRelay(t)
	defer s.fill(t, ctx)()
	id := newID(t)
	u := relay.NewUplink(s.URL, id)
	uctx, stop := context.WithCancel(ctx)
	done := make(chan error, 1)
	go func() { done <- u.Run(uctx) }()
	defer func() { stop(); <-done }()
	octx, ocancel := context.WithTimeout(ctx, 10*time.Second)
	defer ocancel()
	if err := s.real.WaitOnline(octx, id.NodeID()); err != nil {
		t.Fatalf("the uplink did not come up while client handshakes held every place: %v", err)
	}
	tunnels := relay.NewTunnels()
	dctx, giveUp := context.WithCancel(relay.WithTunnels(ctx, tunnels))
	go func() { _, _ = relay.Dial(dctx, s.URL, id.NodeID()) }()
	defer giveUp()
	eventually(t, "the tunnel probe to pass", func() bool { return tunnels.Supported(s.URL) })
}

// tlsStall accepts TCP and never answers a TLS hello; conns gets each connection once its hello arrived.
func tlsStall(t *testing.T) (url string, conns chan net.Conn) {
	t.Helper()
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { ln.Close() })
	conns = make(chan net.Conn, 64)
	go func() {
		for {
			c, err := ln.Accept()
			if err != nil {
				return
			}
			go func() {
				if _, err := io.ReadFull(c, make([]byte, 1)); err == nil {
					conns <- c
				}
			}()
		}
	}()
	return "https://" + ln.Addr().String(), conns
}

// Dials stuck in the TLS handshake (the machine changed networks) that are given up end their connections, and so give
// their places back, at once: Go's transport by itself would finish those handshakes first.
func TestDialsCancelledInTheTLSHandshakeFreeTheirPlacesAtOnce(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	url, conns := tlsStall(t)
	fctx, giveUp := context.WithCancel(ctx)
	var wg sync.WaitGroup
	for range wantHandshakes {
		wg.Go(func() { _, _ = relay.Dial(fctx, url, "held") })
	}
	var held []net.Conn
	for range wantHandshakes {
		held = append(held, <-conns)
	}
	defer func() {
		for _, c := range held {
			c.Close()
		}
	}()
	giveUp()
	wg.Wait()
	next, stop := context.WithCancel(ctx)
	wg.Go(func() { _, _ = relay.Dial(next, url, "next") })
	defer func() { stop(); wg.Wait() }()
	select {
	case c := <-conns:
		c.Close()
	case <-time.After(3 * time.Second):
		t.Fatalf("%d cancelled dials still hold every place", wantHandshakes)
	}
	for i, c := range held {
		c.SetReadDeadline(time.Now().Add(3 * time.Second))
		if _, err := io.Copy(io.Discard, c); err != nil && errors.Is(err, os.ErrDeadlineExceeded) {
			t.Fatalf("cancelled dial %d left its connection open", i+1)
		}
	}
}

// A certificate check holds a system thread and cannot be interrupted. A dial that is given up during one keeps its
// place until the check has really ended: that is what the limit is for.
func TestACertificateCheckThatOutlivesItsDialKeepsItsPlace(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	srv := httptest.NewTLSServer(http.NotFoundHandler())
	defer srv.Close()
	roots := x509.NewCertPool()
	roots.AddCert(srv.Certificate())
	checking, finish := make(chan struct{}, 64), make(chan struct{})
	relay.TLSConfig = &tls.Config{RootCAs: roots, VerifyPeerCertificate: func([][]byte, [][]*x509.Certificate) error {
		checking <- struct{}{}
		<-finish
		return nil
	}}
	fctx, giveUp := context.WithCancel(ctx)
	var wg sync.WaitGroup
	defer func() {
		giveUp()
		cancel()
		close(finish)
		wg.Wait()
		eventually(t, "the checks to end", func() bool { return relay.RelaysWithHandshakes() == 0 })
		relay.TLSConfig = nil
	}()
	for range wantHandshakes {
		wg.Go(func() { _, _ = relay.Dial(fctx, srv.URL, "held") })
	}
	for range wantHandshakes {
		<-checking
	}
	giveUp()
	wg.Go(func() { _, _ = relay.Dial(ctx, srv.URL, "next") })
	select {
	case <-checking:
		t.Fatalf("a dial started while %d given-up certificate checks were still running", wantHandshakes)
	case <-time.After(200 * time.Millisecond):
	}
	finish <- struct{}{}
	select {
	case <-checking:
	case <-time.After(5 * time.Second):
		t.Fatal("the ended check did not give its place to the waiting dial")
	}
}
