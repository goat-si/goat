package relay

import (
	"context"
	"errors"
	"net"
	"testing"
	"time"

	"github.com/coder/websocket"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// A socket whose client sends nothing is closed 4408 after DirectFirstMessageTimeout, well before the pending
// timeout, and gives its pending slot back; a client that sent its first message is not held to that deadline.
func TestDirectSilentSocketClosesAfterTheFirstMessageTimeout(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	ds, url, accept := directStand(t, ctx)

	start := time.Now()
	silent, _, err := websocket.Dial(ctx, url, nil)
	if err != nil {
		t.Fatal(err)
	}
	rctx, rcancel := context.WithTimeout(ctx, DirectPendingTimeout)
	defer rcancel()
	if _, _, err := silent.Read(rctx); websocket.CloseStatus(err) != websocket.StatusCode(wire.CodeTimeout) {
		t.Fatalf("silent socket: %v, want close 4408 before the %v pending timeout", err, DirectPendingTimeout)
	}
	if d := time.Since(start); d < DirectFirstMessageTimeout {
		t.Fatalf("silent socket closed after %v, before the %v first-message timeout", d, DirectFirstMessageTimeout)
	}
	waitCounts(t, ds, 0, 0)
	// The silent socket was handed to the node before it closed; take it off the queue.
	select {
	case <-accept:
	case <-time.After(5 * time.Second):
		t.Fatal("the silent socket was never handed over")
	}

	ws, _ := open(t, ctx, url, accept)
	wctx, wcancel := context.WithTimeout(ctx, DirectFirstMessageTimeout+time.Second)
	defer wcancel()
	if _, _, err := ws.Read(wctx); !errors.Is(err, context.DeadlineExceeded) {
		t.Fatalf("a socket that sent its first message: read %v, want it still open past the first-message timeout", err)
	}
}

func TestPrivatePeerTakesPrivateNetworksOnly(t *testing.T) {
	for addr, want := range map[string]bool{
		"127.0.0.1:1":              true,
		"[::1]:1":                  true,
		"10.1.2.3:1":               true,
		"172.16.0.9:1":             true,
		"192.168.1.20:1":           true,
		"169.254.10.1:1":           true,
		"[fe80::1%en0]:1":          true,
		"100.100.1.2:1":            true,
		"[fd7a:115c:a1e0::1]:1":    true,
		"[fd00::5]:1":              true,
		"[::ffff:192.168.1.20]:1":  true,
		"8.8.8.8:1":                false,
		"100.128.0.1:1":            false,
		"172.32.0.1:1":             false,
		"[2001:4860:4860::8888]:1": false,
		"[::ffff:8.8.8.8]:1":       false,
		"not an address":           false,
	} {
		if got := PrivatePeer(addr); got != want {
			t.Errorf("PrivatePeer(%q) = %v, want %v", addr, got, want)
		}
	}
}

// fakeConn is a connection from a chosen remote address.
type fakeConn struct {
	net.Conn
	remote net.Addr
	closed chan struct{}
}

func (c *fakeConn) RemoteAddr() net.Addr { return c.remote }
func (c *fakeConn) Close() error         { close(c.closed); return nil }

type fakeListener struct {
	net.Listener
	conns chan net.Conn
}

func (l *fakeListener) Accept() (net.Conn, error) {
	c, ok := <-l.conns
	if !ok {
		return nil, net.ErrClosed
	}
	return c, nil
}

// With PrivatePeersOnly the listener closes a connection from a public address at accept, before any request is
// read, and hands out the next one from a private address; without it, both are handed out.
func TestDirectPrivatePeersOnlyClosesPublicPeersAtAccept(t *testing.T) {
	conn := func(ip string) *fakeConn {
		return &fakeConn{remote: &net.TCPAddr{IP: net.ParseIP(ip), Port: 5000}, closed: make(chan struct{})}
	}
	for _, privateOnly := range []bool{true, false} {
		public, lan := conn("203.0.113.7"), conn("192.168.1.20")
		fl := &fakeListener{conns: make(chan net.Conn, 2)}
		fl.conns <- public
		fl.conns <- lan
		close(fl.conns)
		ln := (&DirectServer{NodeID: directTestNode, PrivatePeersOnly: privateOnly}).Listen(fl)
		got, err := ln.Accept()
		if err != nil {
			t.Fatal(err)
		}
		want := net.Addr(lan.remote)
		if !privateOnly {
			want = public.remote
		}
		if got.RemoteAddr() != want {
			t.Fatalf("privateOnly %v: accepted %v, want %v", privateOnly, got.RemoteAddr(), want)
		}
		select {
		case <-public.closed:
			if !privateOnly {
				t.Fatal("the public peer was closed without PrivatePeersOnly")
			}
		default:
			if privateOnly {
				t.Fatal("the public peer was not closed at accept")
			}
		}
	}
}
