package relay_test

import (
	"context"
	"io"
	"net"
	"runtime/debug"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
)

// severProxy forwards TCP to a relay and can cut every connection at once, as a NAT, a sleeping laptop or a relay's
// load balancer does: the client sees its socket end (EOF) with no WebSocket close frame.
type severProxy struct {
	ln    net.Listener
	mu    sync.Mutex
	conns []net.Conn
}

func newSeverProxy(t *testing.T, target string) *severProxy {
	t.Helper()
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	p := &severProxy{ln: ln}
	go func() {
		for {
			c, err := ln.Accept()
			if err != nil {
				return
			}
			up, err := net.Dial("tcp", target)
			if err != nil {
				c.Close()
				continue
			}
			p.mu.Lock()
			p.conns = append(p.conns, c, up)
			p.mu.Unlock()
			go func() { _, _ = io.Copy(up, c); up.Close() }()
			go func() { _, _ = io.Copy(c, up); c.Close() }()
		}
	}()
	t.Cleanup(func() { ln.Close(); p.sever() })
	return p
}

func (p *severProxy) url() string { return "http://" + p.ln.Addr().String() }

func (p *severProxy) sever() {
	p.mu.Lock()
	conns := p.conns
	p.conns = nil
	p.mu.Unlock()
	for _, c := range conns {
		c.Close()
	}
}

// countedConn counts a client connection as open until its owner closes it.
type countedConn struct {
	net.Conn
	open *atomic.Int32
	once sync.Once
}

func (c *countedConn) Close() error {
	c.once.Do(func() { c.open.Add(-1) })
	return c.Conn.Close()
}

// countSocketsTo makes every relay socket dial through a counter of the connections to addr not yet closed. The
// garbage collector is off meanwhile: a websocket.Conn's finalizer would close a leaked connection at some later GC and
// hide the leak this measures.
func countSocketsTo(t *testing.T, addr string) *atomic.Int32 {
	t.Helper()
	open := &atomic.Int32{}
	restore := relay.SetRelayDial(func(ctx context.Context, network, a string) (net.Conn, error) {
		c, err := (&net.Dialer{}).DialContext(ctx, network, a)
		if err != nil || a != addr {
			return c, err
		}
		open.Add(1)
		return &countedConn{Conn: c, open: open}, nil
	})
	gc := debug.SetGCPercent(-1)
	t.Cleanup(func() {
		debug.SetGCPercent(gc)
		restore()
	})
	return open
}

func waitOpen(t *testing.T, open *atomic.Int32, want int32, what string) {
	t.Helper()
	deadline := time.Now().Add(3 * time.Second)
	for open.Load() != want {
		if time.Now().After(deadline) {
			t.Fatalf("%s: %d relay connections still open, want %d", what, open.Load(), want)
		}
		time.Sleep(5 * time.Millisecond) // discipline-allow: test-fixed-sleep poll period of a wait bounded by its 3 s deadline
	}
}

// An uplink whose connection the network cut (no close frame) must close its socket before it waits to redial:
// production nodes kept one (CLOSED) socket per such drop until a garbage collection happened to finalize it.
func TestAnUplinkCutByTheNetworkClosesItsSocketEachTime(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	p := newSeverProxy(t, strings.TrimPrefix(rs.URL, "http://"))
	open := countSocketsTo(t, p.ln.Addr().String())

	id := newID(t)
	u := relay.NewUplink(p.url(), id)
	u.MinBackoff, u.MaxBackoff = 20*time.Millisecond, 20*time.Millisecond
	ev := make(chan bool, 64)
	u.OnState = func(up bool) { ev <- up }
	done := make(chan error, 1)
	go func() { done <- u.Run(ctx) }()

	for cycle := range 5 {
		if !<-ev {
			t.Fatalf("cycle %d: uplink reported down before up", cycle)
		}
		if err := rs.WaitOnline(ctx, id.NodeID()); err != nil {
			t.Fatal(err)
		}
		p.sever()
		if <-ev {
			t.Fatalf("cycle %d: uplink reported up twice", cycle)
		}
		// Down, and the next dial is at most one connection.
		if n := open.Load(); n > 1 {
			t.Fatalf("cycle %d: %d relay connections open after the uplink dropped, want at most the next dial's", cycle, n)
		}
	}
	cancel()
	<-done
	waitOpen(t, open, 0, "after the uplink stopped")
}

// A client socket and a shared tunnel whose connections the network cut must close those sockets when their readers
// end, before any owner calls Close: the tunnel pool drops a failed tunnel without closing it.
func TestClientSocketsAndTunnelsCutByTheNetworkCloseTheirSockets(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.NewUnstarted()
	rs.Relay.EnableV2Tunnel = true
	rs.Start()
	defer rs.Close()
	id := newID(t)
	u, _, _ := startUplink(t, ctx, rs, id)
	p := newSeverProxy(t, strings.TrimPrefix(rs.URL, "http://"))
	open := countSocketsTo(t, p.ln.Addr().String())

	tunnels := relay.NewTunnels()
	tctx := relay.WithTunnels(ctx, tunnels)
	var conns []relay.Conn
	c, _ := session(t, tctx, p.url(), id.NodeID(), u)
	conns = append(conns, c)
	eventually(t, "the probe to find the tunnel", func() bool { return tunnels.Supported(p.url()) })
	for range 3 {
		c, _ := session(t, tctx, p.url(), id.NodeID(), u)
		conns = append(conns, c)
	}
	if open.Load() < 2 {
		t.Fatalf("want a client socket and a tunnel open, got %d connections", open.Load())
	}

	p.sever()
	for _, c := range conns {
		rctx, rcancel := context.WithTimeout(ctx, 3*time.Second)
		_, err := c.Recv(rctx)
		rcancel()
		if err == nil {
			t.Fatal("a session read data after its connection was cut")
		}
	}
	waitOpen(t, open, 0, "after the network cut every socket")
	for _, c := range conns {
		c.Close(1000)
	}
}
