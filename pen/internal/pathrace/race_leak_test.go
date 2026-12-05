package pathrace

import (
	"context"
	"crypto/rand"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"runtime"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
	"github.com/goat-si/goat/apps/pen/internal/session"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

func startDirectResponder(t *testing.T, ctx context.Context, node *ident.Identity) string {
	t.Helper()
	accept := make(chan relay.Conn, 16)
	ds := &relay.DirectServer{NodeID: node.NodeID(), Accept: accept, Ctx: ctx}
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	srv := ds.Server()
	go srv.Serve(ds.Listen(ln))
	t.Cleanup(func() {
		srv.Close()
		ln.Close()
	})
	go func() {
		for {
			select {
			case <-ctx.Done():
				return
			case conn := <-accept:
				go func(c relay.Conn) {
					sec, err := session.Respond(ctx, c, node, node.NodeID(), func(byte, []byte, session.Payload) ([]byte, error) {
						return nil, nil
					})
					if err != nil {
						return
					}
					defer sec.Close(wire.CodeNormal)
					for {
						msg, err := sec.Recv(ctx)
						if err != nil {
							return
						}
						if err := sec.Send(msg); err != nil {
							return
						}
					}
				}(conn)
			}
		}
	}()
	return "ws://" + ln.Addr().String()
}

func startRelayResponder(t *testing.T, ctx context.Context, rs *relaytest.Server, node *ident.Identity) {
	t.Helper()
	up := relay.NewUplink(rs.URL, node)
	go up.Run(ctx)
	if err := rs.WaitOnline(ctx, node.NodeID()); err != nil {
		t.Fatal(err)
	}
	go func() {
		for {
			conn, err := up.Accept(ctx)
			if err != nil {
				return
			}
			go func(c relay.Conn) {
				sec, err := session.Respond(ctx, c, node, node.NodeID(), func(byte, []byte, session.Payload) ([]byte, error) {
					return nil, nil
				})
				if err != nil {
					return
				}
				defer sec.Close(wire.CodeNormal)
				for {
					msg, err := sec.Recv(ctx)
					if err != nil {
						return
					}
					if err := sec.Send(msg); err != nil {
						return
					}
				}
			}(conn)
		}
	}()
}

// When a direct path wins within a long head-start, waiting relay goroutines exit immediately
// instead of lingering until the head-start timer expires.
func TestOpenPathsWakesWaitingRelaysImmediatelyOnDirectWin(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	node, err := ident.Generate(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	client, err := ident.Generate(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	directURL := startDirectResponder(t, ctx, node)

	var relayDials atomic.Int32
	fakeRelay := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		relayDials.Add(1)
		http.Error(w, "should not be dialed", http.StatusInternalServerError)
	}))
	defer fakeRelay.Close()

	// Huge head-start: if waiting relay goroutines did not wake on decidedCh, they would linger 10s.
	defer SetDirectHeadStart(10 * time.Second)()

	runtime.GC()
	time.Sleep(20 * time.Millisecond)
	base := runtime.NumGoroutine()

	const rounds = 5
	for range rounds {
		sec, used, err := OpenPaths(ctx, []string{directURL}, []string{fakeRelay.URL}, node.NodeID(),
			func(ctx context.Context, conn relay.Conn) (*session.Pending, error) {
				return session.InitiateHandshake(ctx, conn, session.KindSession, node.NodeID(), node.NoisePub, client, nil,
					session.Payload{V: 1, Stream: "service", Name: "goat2"})
			})
		if err != nil {
			t.Fatal(err)
		}
		if used != relay.DirectLabel {
			sec.Close(wire.CodeNormal)
			t.Fatalf("used = %q, want %q", used, relay.DirectLabel)
		}
		sec.Close(wire.CodeNormal)
	}

	if n := relayDials.Load(); n != 0 {
		t.Fatalf("relay was dialed %d times, want 0", n)
	}

	// Waiting relay goroutines must drain well before the 10s head-start.
	deadline := time.Now().Add(2 * time.Second)
	for time.Now().Before(deadline) {
		runtime.GC()
		if runtime.NumGoroutine() <= base+1 {
			return
		}
		time.Sleep(20 * time.Millisecond)
	}
	t.Fatalf("goroutines lingered after direct wins: got %d, baseline %d", runtime.NumGoroutine(), base)
}

// When a direct candidate is blackholed (accepts TCP, never answers HTTP upgrade) and the relay
// wins after the head-start, the losing direct dial is cancelled immediately with zero goroutine leaks.
//
// Deadlines are armed only after a proven milestone (AGENTS.md "Tests with a fake child and a short deadline"): each
// round waits (bounded) for the race's own trace to show the relay winner and the direct dial ending, then requires
// that the direct dial ended as cancelled within directCancelBound of the winner. The regression this guards against
// lets the dial run to DialRaceTimeout (15 s), so both bounds stay well below it while leaving a loaded machine room
// for relay sockets and close handshakes, which the old fixed 2 s goroutine count did not.
func TestOpenPathsCancelsBlackholedDirectDialImmediatelyOnRelayWin(t *testing.T) {
	const (
		directCancelBound = 5 * time.Second
		goroutineBound    = 10 * time.Second
		milestoneBound    = 10 * time.Second
	)
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	node, err := ident.Generate(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	client, err := ident.Generate(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	startRelayResponder(t, ctx, rs, node)

	silent, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer silent.Close()
	var accepted atomic.Int32
	go func() {
		for {
			c, err := silent.Accept()
			if err != nil {
				return
			}
			accepted.Add(1)
			// Read until peer closes so helper exits as soon as directCancel aborts the dial.
			go func(conn net.Conn) {
				defer conn.Close()
				_, _ = io.Copy(io.Discard, conn)
			}(c)
		}
	}()
	directURL := "ws://" + silent.Addr().String()

	// The race's trace: when each round's winner was named and when its direct dial ended, and how.
	var mu sync.Mutex
	var winners, directEnds []time.Time
	var directHow []string
	traced := relay.WithTrace(ctx, func(event, url string, _ time.Duration) {
		now := time.Now()
		mu.Lock()
		defer mu.Unlock()
		switch {
		case event == "winner":
			winners = append(winners, now)
		case url == directURL && (event == "cancelled" || event == "failed"):
			directEnds = append(directEnds, now)
			directHow = append(directHow, event)
		}
	})
	seen := func() (int, int) {
		mu.Lock()
		defer mu.Unlock()
		return len(winners), len(directEnds)
	}

	defer SetDirectHeadStart(50 * time.Millisecond)()

	runtime.GC()
	time.Sleep(20 * time.Millisecond)
	base := runtime.NumGoroutine()

	const rounds = 5
	for i := range rounds {
		// The relay cannot win until the blackholed direct dial is proven in flight: its handshake is held at the relay
		// until the silent listener has accepted this round's connection.
		release := rs.HoldForwarding()
		type opened struct {
			sec  *session.Secure
			used string
			err  error
		}
		done := make(chan opened, 1)
		go func() {
			sec, used, err := OpenPaths(traced, []string{directURL}, []string{rs.URL}, node.NodeID(),
				func(ctx context.Context, conn relay.Conn) (*session.Pending, error) {
					return session.InitiateHandshake(ctx, conn, session.KindSession, node.NodeID(), node.NoisePub, client, nil,
						session.Payload{V: 1, Stream: "service", Name: "goat2"})
				})
			done <- opened{sec, used, err}
		}()
		for limit := time.Now().Add(milestoneBound); accepted.Load() < int32(i+1); {
			if time.Now().After(limit) {
				release()
				t.Fatalf("round %d: the direct dial never reached the silent listener", i)
			}
			time.Sleep(time.Millisecond)
		}
		release()
		var o opened
		select {
		case o = <-done:
		case <-time.After(milestoneBound):
			t.Fatalf("round %d: the race did not end within %v", i, milestoneBound)
		}
		sec, used, err := o.sec, o.used, o.err
		if err != nil {
			t.Fatal(err)
		}
		if used != rs.URL {
			sec.Close(wire.CodeNormal)
			t.Fatalf("used = %q, want %q", used, rs.URL)
		}
		sec.Close(wire.CodeNormal)
		// Milestone: this round's winner and its direct dial's end are both in the trace.
		limit := time.Now().Add(milestoneBound)
		for {
			w, d := seen()
			if w >= i+1 && d >= i+1 {
				break
			}
			if time.Now().After(limit) {
				t.Fatalf("round %d: after %v the trace shows %d winners and %d direct dial ends", i, milestoneBound, w, d)
			}
			time.Sleep(time.Millisecond)
		}
		mu.Lock()
		how, lag := directHow[i], directEnds[i].Sub(winners[i])
		mu.Unlock()
		// Blackholed direct dials must cancel right away, not linger for DialRaceTimeout (15s).
		if how != "cancelled" || lag > directCancelBound {
			t.Fatalf("round %d: the blackholed direct dial ended %q %v after the relay won; want cancelled within %v",
				i, how, lag, directCancelBound)
		}
	}

	// And nothing of the races stays behind: armed only once every direct dial is known to have ended.
	deadline := time.Now().Add(goroutineBound)
	for time.Now().Before(deadline) {
		runtime.GC()
		if runtime.NumGoroutine() <= base+1 {
			return
		}
		time.Sleep(20 * time.Millisecond)
	}
	t.Fatalf("goroutines lingered after blackholed direct fallback: got %d, baseline %d", runtime.NumGoroutine(), base)
}
