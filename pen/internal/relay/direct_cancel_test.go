package relay

import (
	"context"
	"io"
	"net"
	"sync/atomic"
	"testing"
	"time"
)

// A path race cancels a losing direct dial at once (pathrace directCancel). When the cancel comes while the TCP
// connect is still in progress, the HTTP transport finishes that connect on its own and, with keep-alives on, parks
// the connection in its idle pool: an orphan socket to the LAN address for up to the idle timeout (90 s), which is what
// made pathrace's blackholed-direct leak test fail about 1 run in 50 under load. A direct dial is one WebSocket per
// connection, so nothing is lost by closing such a connection instead.
func TestADirectDialCancelledWhileConnectingLeavesNoConnectionOpen(t *testing.T) {
	cancelledWhileConnecting(t, func(dial func(context.Context, string, string) (net.Conn, error)) func() {
		old := noRedirect
		noRedirect = newDirectClient(dial)
		return func() { noRedirect = old }
	}, func(ctx context.Context, url string) (Conn, error) {
		return DialDirect(ctx, url, "aaaaaaaaaaaaaaaaaaaaaaaaaa")
	})
}

// The same holds for a relay socket: a race loser cancelled while its TCP connect to the relay was in progress must
// not leave that connection in an idle pool either.
func TestARelayDialCancelledWhileConnectingLeavesNoConnectionOpen(t *testing.T) {
	cancelledWhileConnecting(t, func(dial func(context.Context, string, string) (net.Conn, error)) func() {
		old := relayHTTP
		relayHTTP = newRelayClient(dial)
		return func() { relayHTTP = old }
	}, func(ctx context.Context, url string) (Conn, error) {
		return Dial(ctx, url, "aaaaaaaaaaaaaaaaaaaaaaaaaa")
	})
}

// cancelledWhileConnecting dials a silent listener through a client whose dialer use installs, cancels the dial once
// the connect has started, lets the connect finish after the dial returned, and requires that connection closed.
func cancelledWhileConnecting(t *testing.T, use func(func(context.Context, string, string) (net.Conn, error)) func(), dialURL func(context.Context, string) (Conn, error)) {
	t.Helper()
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer ln.Close()
	var open, accepted atomic.Int32
	go func() {
		for {
			c, err := ln.Accept()
			if err != nil {
				return
			}
			open.Add(1)
			accepted.Add(1)
			go func() {
				defer c.Close()
				_, _ = io.Copy(io.Discard, c) // a silent listener: it never answers the upgrade
				open.Add(-1)
			}()
		}
	}()
	// The injected dialer proves it started, then connects only after the dial was cancelled and returned.
	started, release, connected := make(chan struct{}), make(chan struct{}), make(chan struct{}, 1)
	slow := func(_ context.Context, network, addr string) (net.Conn, error) {
		close(started)
		<-release
		c, err := (&net.Dialer{}).Dial(network, addr)
		connected <- struct{}{}
		return c, err
	}
	defer use(slow)()

	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	dialed := make(chan error, 1)
	go func() {
		c, err := dialURL(ctx, "ws://"+ln.Addr().String())
		if err == nil {
			c.Close(1000)
		}
		dialed <- err
	}()
	select { // milestone: the transport is connecting
	case <-started:
	case <-time.After(10 * time.Second):
		t.Fatal("the dial never started connecting")
	}
	cancel()
	select { // the dial gave up while the connect was still in progress
	case err := <-dialed:
		if err == nil {
			t.Fatal("a dial to a silent listener succeeded")
		}
	case <-time.After(10 * time.Second):
		t.Fatal("the cancelled dial never returned")
	}
	close(release)
	select { // milestone: the late connect happened
	case <-connected:
	case <-time.After(10 * time.Second):
		t.Fatal("the slow connect never finished")
	}
	for limit := time.Now().Add(10 * time.Second); accepted.Load() == 0; { // and the listener has it
		if time.Now().After(limit) {
			t.Fatal("the listener never accepted the late connection")
		}
		time.Sleep(time.Millisecond)
	}
	deadline := time.Now().Add(5 * time.Second)
	for open.Load() != 0 {
		if time.Now().After(deadline) {
			t.Fatalf("%d connection(s) dialed for a cancelled dial are still open 5 s later: the transport kept them", open.Load())
		}
		time.Sleep(10 * time.Millisecond)
	}
}
