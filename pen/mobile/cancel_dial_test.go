package mobile

import (
	"context"
	"errors"
	"sync/atomic"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/daemon"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
	"github.com/goat-si/goat/apps/pen/internal/session"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// A canceled replacement that has verified the response must not confirm
// its fifth slot and evict the phone's oldest working session.
func TestCanceledWinnerLeavesFourPhoneSessionsAlive(t *testing.T) {
	ctx, cancel := context.WithTimeout(t.Context(), 30*time.Second)
	defer cancel()
	rs := relaytest.NewUnstarted()
	rs.Relay.EnableV2Tunnel = true
	rs.Start()
	t.Cleanup(rs.Close)
	phone, err := NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	slots := make(chan int, 16)
	var confirmed atomic.Int32
	mac := startNode(t, ctx, rs, phone, echoProgram, func(o *daemon.Options) {
		o.PhoneSlots = func(n int) { slots <- n }
		o.ClientConfirmed = func() { confirmed.Add(1) }
	})
	node, err := NewNode(mac.nodeID, mac.noisePub, rs.URL)
	if err != nil {
		t.Fatal(err)
	}
	wantSlots := func(want int) {
		t.Helper()
		select {
		case got := <-slots:
			if got != want {
				t.Fatalf("slots = %d, want %d", got, want)
			}
		case <-ctx.Done():
			t.Fatalf("waiting for %d slots", want)
		}
	}
	echo := func(c *phoneConn) {
		t.Helper()
		if err := c.s.Send([]byte("live\n")); err != nil {
			t.Fatal(err)
		}
		if got, err := c.line(5 * time.Second); err != nil || got != "live" {
			t.Fatalf("existing stream lost: %q, %v", got, err)
		}
	}
	var live []*phoneConn
	for i := 1; i <= 4; i++ {
		s, err := Dial(phone, node, "goat2", 10000)
		if err != nil {
			t.Fatal(err)
		}
		c := wrapStream(s)
		defer c.close()
		wantSlots(i)
		echo(c)
		live = append(live, c)
		if i == 1 {
			for !phoneTunnels.Supported(rs.URL) {
				select {
				case <-ctx.Done():
					t.Fatal("relay tunnel probe did not finish")
				case <-time.After(5 * time.Millisecond):
				}
			}
		}
	}
	race, stop := context.WithCancel(ctx)
	defer stop()
	hook := func(relay.Conn) { stop() }
	afterHandshakeHook.Store(&hook)
	defer afterHandshakeHook.Store(nil)
	sec, _, err := openSecure(race, phone, node, session.KindSession, nil, session.Payload{V: 1, Stream: "service", Name: "goat2", Refusal: 1})
	if sec != nil {
		defer sec.Close(wire.CodeNormal)
	}
	if !errors.Is(err, context.Canceled) {
		t.Errorf("dial after cancellation: %v, want context.Canceled", err)
	}
	wantSlots(5)
	wantSlots(4)
	if n := confirmed.Load(); n != 4 {
		t.Errorf("%d confirmed sessions, want 4", n)
	}
	for _, c := range live {
		echo(c)
	}
}

func TestDialAttemptCloseOnlyCancelsSetup(t *testing.T) {
	ctx, cancel := context.WithTimeout(t.Context(), 20*time.Second)
	defer cancel()
	phone, node := pairedPhone(t, ctx)
	stopped := NewDialAttempt()
	stopped.Close()
	if s, err := stopped.Dial(phone, node, "goat2", 10000); s != nil || !errors.Is(err, context.Canceled) {
		t.Fatalf("pre-canceled attempt returned stream=%t, err=%v", s != nil, err)
	}
	a := NewDialAttempt()
	defer a.Close()
	s, err := a.Dial(phone, node, "goat2", 10000)
	if err != nil {
		t.Fatal(err)
	}
	defer s.Close()
	a.Close()
	roundTrip(t, s, "still connected")
}
