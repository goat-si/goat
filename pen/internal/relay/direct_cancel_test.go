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
	old := noRedirect
	noRedirect = newDirectClient(slow)
	defer func() { noRedirect = old }()

	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	dialed := make(chan error, 1)
	go func() {
		c, err := DialDirect(ctx, "ws://"+ln.Addr().String(), "aaaaaaaaaaaaaaaaaaaaaaaaaa")
		if err == nil {
			c.Close(1000)
		}
		dialed <- err
	}()
	select { // milestone: the transport is connecting
	case <-started:
	case <-time.After(10 * time.Second):
		t.Fatal("the direct dial never started connecting")
	}
	cancel()
	select { // the dial gave up while the connect was still in progress
	case err := <-dialed:
		if err == nil {
			t.Fatal("a direct dial to a silent listener succeeded")
		}
	case <-time.After(10 * time.Second):
		t.Fatal("the cancelled direct dial never returned")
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
			t.Fatalf("%d connection(s) dialed for a cancelled direct dial are still open 5 s later: the transport kept them", open.Load())
		}
		time.Sleep(10 * time.Millisecond)
	}
}
