package relay_test

import (
	"bytes"
	"context"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/coder/websocket"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// tunnelRelay is the in-process relay behind a handler that counts client sockets and tunnels. mode "on" enables
// /v2/tunnel, "off" leaves the switch at its default (404), "mismatch" upgrades /v2/tunnel and closes it 4402 at once
// (a relay that does not speak the contract's tunnel).
type tunnelRelay struct {
	rs                     *relaytest.Server
	sockets, tunnels, live atomic.Int32
	served                 atomic.Int32 // tunnels handed to the relay (live counts the ones still open)
	// hold, while set, keeps each /v2/tunnel upgrade waiting until the channel is closed.
	hold atomic.Pointer[chan struct{}]
}

func newTunnelRelay(t *testing.T, mode string) *tunnelRelay {
	t.Helper()
	tr := &tunnelRelay{rs: relaytest.NewUnstarted()}
	tr.rs.Relay.EnableV2Tunnel = mode == "on"
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		switch {
		case strings.HasPrefix(r.URL.Path, "/v1/client/"):
			tr.sockets.Add(1)
		case strings.HasPrefix(r.URL.Path, "/v2/tunnel/"):
			tr.tunnels.Add(1)
			if h := tr.hold.Load(); h != nil {
				<-*h
			}
			if mode == "mismatch" {
				if ws, err := websocket.Accept(w, r, nil); err == nil {
					_ = ws.Close(websocket.StatusCode(wire.CodeRelayProtocol), "")
				}
				return
			}
			if mode == "nopong" {
				if ws, err := websocket.Accept(w, r, nil); err == nil {
					_, _, _ = ws.Read(r.Context()) // takes the ping, never answers
					<-r.Context().Done()
					ws.CloseNow()
				}
				return
			}
			if mode == "stall" {
				if ws, err := websocket.Accept(w, r, nil); err == nil {
					// Answers the probe's ping, then stops reading: a blackholed path.
					if _, _, err := ws.Read(r.Context()); err == nil {
						_ = ws.Write(r.Context(), websocket.MessageText, []byte("pong"))
					}
					<-r.Context().Done()
					ws.CloseNow()
				}
				return
			}
			tr.live.Add(1)
			tr.served.Add(1)
			defer tr.live.Add(-1)
		}
		tr.rs.Relay.ServeHTTP(w, r)
	}))
	tr.rs.URL = srv.URL
	t.Cleanup(func() {
		tr.rs.Close()
		srv.CloseClientConnections()
		srv.Close()
	})
	return tr
}

func eventually(t *testing.T, what string, cond func() bool) {
	t.Helper()
	deadline := time.Now().Add(10 * time.Second)
	for !cond() {
		if time.Now().After(deadline) {
			t.Fatalf("timed out waiting for %s", what)
		}
		time.Sleep(5 * time.Millisecond)
	}
}

// session dials one session under ctx and answers it from the node.
func session(t *testing.T, ctx context.Context, url, nodeID string, u *relay.Uplink) (relay.Conn, relay.Conn) {
	t.Helper()
	c, err := relay.Dial(ctx, url, nodeID)
	if err != nil {
		t.Fatal(err)
	}
	n, err := u.Accept(ctx)
	if err != nil {
		t.Fatal(err)
	}
	answer(t, ctx, c, n)
	return c, n
}

func TestTunnelSessionsShareOneSocketOnceTheRelayIsProbed(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	tr := newTunnelRelay(t, "on")
	id := newID(t)
	u, _, _ := startUplink(t, ctx, tr.rs, id)
	tunnels := relay.NewTunnels()
	tctx := relay.WithTunnels(ctx, tunnels)

	// The first dial does not wait for the probe: it takes a socket of its own.
	session(t, tctx, tr.rs.URL, id.NodeID(), u)
	eventually(t, "the probe to find the tunnel", func() bool { return tunnels.Supported(tr.rs.URL) })
	if got := tr.sockets.Load(); got != 1 {
		t.Fatalf("client sockets = %d, want 1", got)
	}

	var conns, nodes []relay.Conn
	for range 5 {
		c, n := session(t, tctx, tr.rs.URL, id.NodeID(), u)
		conns, nodes = append(conns, c), append(nodes, n)
	}
	if s, tn := tr.sockets.Load(), tr.tunnels.Load(); s != 1 || tn != 1 {
		t.Fatalf("5 more sessions opened %d client sockets and %d tunnels, want 1 and 1 (the probe's)", s, tn)
	}
	// Each session is its own: messages and close codes stay on it, the others keep working.
	for i, c := range conns {
		msg := []byte{byte(i), 1, 2, 3}
		if err := c.Send(msg); err != nil {
			t.Fatal(err)
		}
		if got, err := nodes[i].Recv(ctx); err != nil || !bytes.Equal(got, msg) {
			t.Fatalf("node %d got %v %v", i, got, err)
		}
	}
	if err := conns[0].Close(4000); err != nil {
		t.Fatal(err)
	}
	if _, err := nodes[0].Recv(ctx); relay.CodeOf(err) != 4000 {
		t.Fatalf("node saw %v, want the client's 4000", err)
	}
	if err := nodes[1].Close(wire.CodeNotAdmitted); err != nil {
		t.Fatal(err)
	}
	if _, err := conns[1].Recv(ctx); relay.CodeOf(err) != wire.CodeNotAdmitted {
		t.Fatalf("client saw %v, want the node's 4401", err)
	}
	if err := conns[1].Send([]byte("late")); relay.CodeOf(err) != wire.CodeNotAdmitted {
		t.Fatalf("send after the node closed: %v, want 4401", err)
	}
	// The relay's 4 MiB window toward the tunnel only stays open if the tunnel acknowledges what it reads.
	big := bytes.Repeat([]byte{9}, 60<<10)
	for i := range 120 {
		if err := nodes[2].Send(big); err != nil {
			t.Fatalf("node send %d: %v", i, err)
		}
		if got, err := conns[2].Recv(ctx); err != nil || len(got) != len(big) {
			t.Fatalf("client recv %d: %v", i, err)
		}
	}
	if err := conns[3].Send([]byte("still here")); err != nil {
		t.Fatal(err)
	}
	if got, err := nodes[3].Recv(ctx); err != nil || string(got) != "still here" {
		t.Fatalf("node 3 got %q %v", got, err)
	}
	if got := tr.rs.BadAcks.Load(); got != 0 {
		t.Fatalf("relay rejected %d acks", got)
	}
}

func TestTunnelFallsBackToSocketsWhereTheRelayHasNone(t *testing.T) {
	for _, mode := range []string{"off", "mismatch"} {
		t.Run(mode, func(t *testing.T) {
			ctx, cancel := context.WithCancel(context.Background())
			defer cancel()
			tr := newTunnelRelay(t, mode)
			id := newID(t)
			u, _, _ := startUplink(t, ctx, tr.rs, id)
			tunnels := relay.NewTunnels()
			tctx := relay.WithTunnels(ctx, tunnels)

			session(t, tctx, tr.rs.URL, id.NodeID(), u)
			eventually(t, "the probe", func() bool { return tr.tunnels.Load() == 1 })
			for range 3 {
				c, n := session(t, tctx, tr.rs.URL, id.NodeID(), u)
				if err := c.Send([]byte("x")); err != nil {
					t.Fatal(err)
				}
				if got, err := n.Recv(ctx); err != nil || string(got) != "x" {
					t.Fatalf("node got %q %v", got, err)
				}
			}
			if tunnels.Supported(tr.rs.URL) {
				t.Fatal("a relay without tunnels is marked as having them")
			}
			if s, tn := tr.sockets.Load(), tr.tunnels.Load(); s != 4 || tn != 1 {
				t.Fatalf("client sockets %d, tunnel attempts %d; want 4 and one probe", s, tn)
			}
		})
	}
}

func TestTunnelToAnOfflineNodeEndsTheSession4404(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	tr := newTunnelRelay(t, "on")
	id := newID(t)
	u, _, _ := startUplink(t, ctx, tr.rs, id)
	tunnels := relay.NewTunnels()
	tctx := relay.WithTunnels(ctx, tunnels)
	session(t, tctx, tr.rs.URL, id.NodeID(), u)
	eventually(t, "the probe", func() bool { return tunnels.Supported(tr.rs.URL) })

	other := newID(t) // never online
	c, err := relay.Dial(tctx, tr.rs.URL, other.NodeID())
	if err == nil {
		_ = c.Send(make([]byte, 100))
		_, err = c.Recv(ctx)
	}
	if relay.CodeOf(err) != wire.CodeOffline {
		t.Fatalf("session to an offline node: %v, want 4404", err)
	}
}

func TestRetiredAndIdleTunnelsClose(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	tr := newTunnelRelay(t, "on")
	id := newID(t)
	u, _, _ := startUplink(t, ctx, tr.rs, id)
	tunnels := relay.NewTunnels()
	tunnels.IdleClose = 200 * time.Millisecond
	tctx := relay.WithTunnels(ctx, tunnels)
	session(t, tctx, tr.rs.URL, id.NodeID(), u)
	eventually(t, "the probe", func() bool { return tunnels.Supported(tr.rs.URL) })

	c, n := session(t, tctx, tr.rs.URL, id.NodeID(), u)
	tunnels.Retire()
	// A retired tunnel keeps its sessions; new ones get a new tunnel.
	c2, _ := session(t, tctx, tr.rs.URL, id.NodeID(), u)
	if got := tr.tunnels.Load(); got != 2 {
		t.Fatalf("tunnels dialed %d, want 2 after Retire", got)
	}
	if err := c.Send([]byte("old")); err != nil {
		t.Fatal(err)
	}
	if got, err := n.Recv(ctx); err != nil || string(got) != "old" {
		t.Fatalf("retired tunnel's session: %q %v", got, err)
	}
	_ = c.Close(wire.CodeNormal)
	eventually(t, "the retired tunnel to close with its last session", func() bool { return tr.live.Load() == 1 })
	_ = c2.Close(wire.CodeNormal)
	eventually(t, "the idle tunnel to close", func() bool { return tr.live.Load() == 0 })
}

// After the app comes back from the background the relay tunnels are usually dead: the peer never answers the close
// frame. Retire (the phone's EvictTunnelSessions on every foreground resume) and the close of a retired tunnel's last
// session must still return at once. The WebSocket close handshake waits up to 5 s for the write and 5 s for the
// peer's answer; done in the caller it held the native module queue on resume (and froze the app) until it timed out.
func TestRetiringATunnelWhosePeerNeverAnswersTheCloseDoesNotBlock(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	tr := newTunnelRelay(t, "stall")
	id := newID(t)
	tunnels := relay.NewTunnels()
	tunnels.IdleClose = time.Hour
	tctx := relay.WithTunnels(ctx, tunnels)
	if c, err := relay.Dial(tctx, tr.rs.URL, id.NodeID()); err == nil {
		_ = c.Close(wire.CodeNormal) // the first dial takes a socket and starts the probe
	}
	eventually(t, "the probe", func() bool { return tunnels.Supported(tr.rs.URL) })

	// The probe's tunnel has no session: Retire ends it.
	start := time.Now()
	tunnels.Retire()
	if took := time.Since(start); took > time.Second {
		t.Fatalf("Retire of a tunnel whose peer never answers the close took %v, want it to return at once", took)
	}

	// A retired tunnel with a session ends when that session closes: the close must not wait for the peer either.
	a, err := relay.Dial(tctx, tr.rs.URL, id.NodeID())
	if err != nil {
		t.Fatal(err)
	}
	tunnels.Retire()
	start = time.Now()
	_ = a.Close(wire.CodeNormal)
	if took := time.Since(start); took > time.Second {
		t.Fatalf("closing the last session of a retired, unanswering tunnel took %v, want it to return at once", took)
	}
}

func TestATunnelThatNeverAnswersPongIsNotProbedForAnHour(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	tr := newTunnelRelay(t, "nopong")
	id := newID(t)
	u, _, _ := startUplink(t, ctx, tr.rs, id)
	tunnels := relay.NewTunnels()
	tunnels.ProbeTimeout = 300 * time.Millisecond
	tctx := relay.WithTunnels(ctx, tunnels)
	session(t, tctx, tr.rs.URL, id.NodeID(), u)
	eventually(t, "the probe to give up", func() bool { return !relay.TunnelRetryAfter(tunnels, tr.rs.URL).IsZero() })
	if left := time.Until(relay.TunnelRetryAfter(tunnels, tr.rs.URL)); left < 50*time.Minute {
		t.Fatalf("a relay that upgraded without answering pong is probed again in %v, want the hour", left)
	}
	session(t, tctx, tr.rs.URL, id.NodeID(), u)
	if s, tn := tr.sockets.Load(), tr.tunnels.Load(); s != 2 || tn != 1 {
		t.Fatalf("client sockets %d, tunnel attempts %d; want 2 and the one probe", s, tn)
	}
}

func TestAStalledTunnelWriteEndsTheTunnelForEverySession(t *testing.T) {
	defer relay.SetTunnelWriteTimeout(200 * time.Millisecond)()
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	tr := newTunnelRelay(t, "stall")
	id := newID(t)
	tunnels := relay.NewTunnels()
	tctx := relay.WithTunnels(ctx, tunnels)
	if c, err := relay.Dial(tctx, tr.rs.URL, id.NodeID()); err == nil {
		_ = c.Close(wire.CodeNormal) // the first dial takes a socket and starts the probe
	}
	eventually(t, "the probe", func() bool { return tunnels.Supported(tr.rs.URL) })
	a, err := relay.Dial(tctx, tr.rs.URL, id.NodeID())
	if err != nil {
		t.Fatal(err)
	}
	b, err := relay.Dial(tctx, tr.rs.URL, id.NodeID())
	if err != nil {
		t.Fatal(err)
	}
	chunk := make([]byte, 60<<10)
	var sendErr error
	for i := 0; i < 20000 && sendErr == nil; i++ {
		sendErr = a.Send(chunk) // the relay reads nothing: the socket's buffers fill, then a write stalls
	}
	if relay.CodeOf(sendErr) != wire.CodeTimeout {
		t.Fatalf("writing into a stalled tunnel: %v, want 4408", sendErr)
	}
	rctx, rcancel := context.WithTimeout(ctx, 2*time.Second)
	defer rcancel()
	if _, err := b.Recv(rctx); relay.CodeOf(err) != wire.CodeTimeout {
		t.Fatalf("the other session on the stalled tunnel: %v, want 4408", err)
	}
	done := make(chan struct{})
	go func() { _ = b.Close(wire.CodeNormal); close(done) }()
	select {
	case <-done:
	case <-time.After(2 * time.Second):
		t.Fatal("closing a session of a stalled tunnel blocked")
	}
}

// A tunnel dial is shared: when the dial that started it is given up (a path race lost to the direct path, a cancelled
// open), the upgrade still finishes for the other sessions waiting on it, which ride it instead of each opening a
// client socket of its own and the next dial starting a second tunnel.
func TestASharedTunnelDialOutlivesTheDialThatStartedIt(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	tr := newTunnelRelay(t, "on")
	id := newID(t)
	u, _, _ := startUplink(t, ctx, tr.rs, id)
	tunnels := relay.NewTunnels()
	tctx := relay.WithTunnels(ctx, tunnels)
	session(t, tctx, tr.rs.URL, id.NodeID(), u)
	eventually(t, "the probe to find the tunnel", func() bool { return tunnels.Supported(tr.rs.URL) })
	// The probe's tunnel has no session: retired, it closes, and the next dial must upgrade a new one.
	tunnels.Retire()
	eventually(t, "the probe's tunnel to close", func() bool { return tr.live.Load() == 0 })

	hold := make(chan struct{})
	tr.hold.Store(&hold)
	released := false
	release := func() {
		if !released {
			released = true
			tr.hold.Store(nil)
			close(hold)
		}
	}
	defer release()

	// The first dial starts the upgrade, which the relay holds; then it is given up.
	actx, acancel := context.WithCancel(tctx)
	aerr := make(chan error, 1)
	go func() {
		c, err := relay.Dial(actx, tr.rs.URL, id.NodeID())
		if c != nil {
			_ = c.Close(wire.CodeNormal)
		}
		aerr <- err
	}()
	eventually(t, "the second tunnel upgrade to reach the relay", func() bool { return tr.tunnels.Load() == 2 })
	acancel()
	if err := <-aerr; err == nil {
		t.Fatal("the given-up dial returned a session")
	}

	// A second session dials while the shared upgrade is still held, then the relay lets it through.
	berr := make(chan error, 1)
	var bconn relay.Conn
	go func() {
		c, err := relay.Dial(tctx, tr.rs.URL, id.NodeID())
		bconn = c
		berr <- err
	}()
	release()
	n, err := u.Accept(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if err := <-berr; err != nil {
		t.Fatal(err)
	}
	answer(t, ctx, bconn, n)
	if s, tn := tr.sockets.Load(), tr.tunnels.Load(); s != 1 || tn != 2 {
		t.Fatalf("client sockets %d, tunnel upgrades %d; want 1 (the first dial before the probe) and 2 (probe + the shared one)", s, tn)
	}
}

// A shared upgrade whose every waiting dial was given up still ends: once up with no session it idles out, and a
// Retire during the upgrade ends it as soon as it is up.
func TestAnAbandonedSharedTunnelUpgradeDoesNotStayOpen(t *testing.T) {
	for _, retire := range []bool{false, true} {
		t.Run(map[bool]string{false: "idle", true: "retired"}[retire], func(t *testing.T) {
			ctx, cancel := context.WithCancel(context.Background())
			defer cancel()
			tr := newTunnelRelay(t, "on")
			id := newID(t)
			u, _, _ := startUplink(t, ctx, tr.rs, id)
			tunnels := relay.NewTunnels()
			if retire {
				tunnels.IdleClose = time.Hour // only Retire can end it in time
			} else {
				tunnels.IdleClose = 50 * time.Millisecond
			}
			tctx := relay.WithTunnels(ctx, tunnels)
			session(t, tctx, tr.rs.URL, id.NodeID(), u)
			eventually(t, "the probe to find the tunnel", func() bool { return tunnels.Supported(tr.rs.URL) })
			tunnels.Retire()
			eventually(t, "the probe's tunnel to close", func() bool { return tr.live.Load() == 0 })

			hold := make(chan struct{})
			tr.hold.Store(&hold)
			released := false
			release := func() {
				if !released {
					released = true
					tr.hold.Store(nil)
					close(hold)
				}
			}
			defer release()
			actx, acancel := context.WithCancel(tctx)
			aerr := make(chan error, 1)
			go func() {
				c, err := relay.Dial(actx, tr.rs.URL, id.NodeID())
				if c != nil {
					_ = c.Close(wire.CodeNormal)
				}
				aerr <- err
			}()
			eventually(t, "the shared upgrade to reach the relay", func() bool { return tr.tunnels.Load() == 2 })
			acancel()
			if err := <-aerr; err == nil {
				t.Fatal("the given-up dial returned a session")
			}
			if retire {
				tunnels.Retire()
			}
			release()
			eventually(t, "the upgraded tunnel to be served", func() bool { return tr.served.Load() == 2 })
			eventually(t, "the abandoned tunnel to close", func() bool { return tr.live.Load() == 0 })
		})
	}
}

// What a probe learned about a relay's tunnel holds for every spelling of that relay.
func TestTunnelSupportIsKeptPerRelayOrigin(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	tr := newTunnelRelay(t, "on")
	id := newID(t)
	u, _, _ := startUplink(t, ctx, tr.rs, id)
	tunnels := relay.NewTunnels()
	session(t, relay.WithTunnels(ctx, tunnels), tr.rs.URL, id.NodeID(), u)
	eventually(t, "the probe to find the tunnel", func() bool { return tunnels.Supported(tr.rs.URL) })
	if other := "ws://" + strings.TrimPrefix(tr.rs.URL, "http://") + "/"; !tunnels.Supported(other) {
		t.Fatalf("the tunnel found at %s is unknown at %s", tr.rs.URL, other)
	}
}
