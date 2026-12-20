package relay

import (
	"context"
	"testing"
	"time"

	"github.com/coder/websocket"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// A phone that walks off the Wi-Fi leaves its direct sockets half open: no FIN, no close, and no pong. The listener's
// own keepalive closes such an answered session 4408 within one ping interval and pong timeout and gives its slot back,
// while a client that keeps reading (every WebSocket stack answers a ping while it reads) is never touched.
func TestDirectKeepaliveClosesAnAnsweredSessionWhoseClientStoppedAnsweringPings(t *testing.T) {
	if DirectPingInterval+DirectPongTimeout < 3*time.Second || DirectPingInterval+DirectPongTimeout > 4*time.Second || DirectPingInterval+DirectPongTimeout >= DirectIdleTimeout {
		t.Fatalf("the direct keepalive must detect a dead direct link in 3-4 s, got %v", DirectPingInterval+DirectPongTimeout)
	}
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	ds, url, accept := directStand(t, ctx)
	// Read only by the pinger goroutines that the Sends below start, so no socket sees another value.
	ds.PingInterval, ds.PongTimeout = 30*time.Millisecond, 30*time.Millisecond

	liveWS, live := open(t, ctx, url, accept)
	go func() {
		for {
			if _, _, err := liveWS.Read(ctx); err != nil {
				return
			}
		}
	}()
	if err := live.Send([]byte("m2")); err != nil {
		t.Fatal(err)
	}
	// The silent client sent its first message and then stopped reading: its pongs never come.
	_, silent := open(t, ctx, url, accept)
	if err := silent.Send([]byte("m2")); err != nil {
		t.Fatal(err)
	}
	rctx, rcancel := context.WithTimeout(ctx, 10*time.Second)
	defer rcancel()
	if _, err := silent.Recv(rctx); CodeOf(err) != wire.CodeTimeout {
		t.Fatalf("the silent session ended with %v, want the keepalive's 4408", err)
	}
	waitCounts(t, ds, 0, 1)
	// The reading client answered every ping meanwhile and its session still carries data.
	if err := liveWS.Write(ctx, websocket.MessageBinary, []byte("m3")); err != nil {
		t.Fatal(err)
	}
	if p, err := live.Recv(rctx); err != nil || string(p) != "m3" {
		t.Fatalf("the live session read %q %v after the keepalive ran, want m3", p, err)
	}
}
