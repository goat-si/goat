package mobile

import (
	"context"
	"io"
	"net"
	"sync/atomic"
	"testing"
	"time"
)

// A subscription stopped (or dropped, or timed out) while its TCP connect to the relay is still in progress must not
// leave that connection in an HTTP idle pool: an orphan socket to the relay for the transport's idle timeout (90 s).
// The account room is one WebSocket per connection, so nothing is lost by closing it.
func TestAnAccountRoomDialCancelledWhileConnectingLeavesNoConnectionOpen(t *testing.T) {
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
				_, _ = io.Copy(io.Discard, c) // a silent relay: it never answers the upgrade
				open.Add(-1)
			}()
		}
	}()
	started, release, connected := make(chan struct{}), make(chan struct{}), make(chan struct{}, 1)
	var once atomic.Bool
	slow := func(_ context.Context, network, addr string) (net.Conn, error) {
		if once.CompareAndSwap(false, true) {
			close(started)
		}
		<-release
		c, err := (&net.Dialer{}).Dial(network, addr)
		select {
		case connected <- struct{}{}:
		default:
		}
		return c, err
	}
	old := accountRoomHTTP
	accountRoomHTTP = newAccountRoomClient(slow)
	defer func() { accountRoomHTTP = old }()

	phone, err := NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	key := make([]byte, 32)
	key[0] = 1
	sub, err := SubscribeAccountRoom(phone, "acct_mobile_01", key, "http://"+ln.Addr().String(), newTestRoomListener())
	if err != nil {
		t.Fatal(err)
	}
	select { // milestone: the subscription is connecting
	case <-started:
	case <-time.After(10 * time.Second):
		t.Fatal("the account room never started connecting")
	}
	sub.Stop() // the dial is cancelled while its connect is still in progress
	close(release)
	select { // milestone: the late connect happened
	case <-connected:
	case <-time.After(10 * time.Second):
		t.Fatal("the slow connect never finished")
	}
	for limit := time.Now().Add(10 * time.Second); accepted.Load() == 0; {
		if time.Now().After(limit) {
			t.Fatal("the relay never accepted the late connection")
		}
		time.Sleep(time.Millisecond)
	}
	deadline := time.Now().Add(5 * time.Second)
	for open.Load() != 0 {
		if time.Now().After(deadline) {
			t.Fatalf("%d connection(s) dialed for a stopped account room are still open 5 s later: the transport kept them", open.Load())
		}
		time.Sleep(10 * time.Millisecond)
	}
}
