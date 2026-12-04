package daemon

import (
	"context"
	"net"
	"net/http"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/coder/websocket"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
	"github.com/goat-si/goat/apps/pen/internal/session"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// On the direct listener, as on a relay, the Noise layer admits: a phone key the goat2 service lists reaches the
// program, and a key it does not list is closed 4401 at the handshake, before message 2, and the program never sees a
// connection from it.
func TestAnUnlistedKeyGetsNothingPastTheHandshakeOnTheDirectListener(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a := hookedFounder(t, ctx, rs, func(o *Options) {
		o.DirectListen = "127.0.0.1:0"
		o.DirectPrivatePeersOnly = true
		o.InterfaceAddrs = noInterfaces
	})
	key := newKey(t)
	prog := newProgram(t, "goat2", key)
	prog.serve()
	h := register(t, a, "goat2", prog.port(), key)
	listed, stranger := phone(t), phone(t)
	h.setList(t, 1, listed)
	direct := []string{directURL(a)}

	if _, err := openMember(ctx, direct, stranger, a.d.NodeID(), a.id.NoisePub, goatService()); relay.CodeOf(err) != wire.CodeNotAdmitted {
		t.Fatalf("an unlisted key over the direct listener: %v, want 4401", err)
	}
	if n := prog.accepts.Load(); n != 0 {
		t.Fatalf("the program saw %d connections from an unlisted key", n)
	}

	sec, err := openMember(ctx, direct, listed, a.d.NodeID(), a.id.NoisePub, goatService())
	if err != nil {
		t.Fatalf("a listed key over the direct listener: %v", err)
	}
	defer sec.Close(wire.CodeNormal)
	if err := echo(ctx, sec, "hello"); err != nil {
		t.Fatalf("echo over the direct listener: %v", err)
	}
	if n := prog.accepts.Load(); n != 1 {
		t.Fatalf("the program saw %d connections, want the listed key's one", n)
	}
}

// A direct listener whose port is taken is logged once and the node runs on its relays: it starts, answers ls, and
// publishes no direct address.
func TestADirectListenerWhosePortIsTakenLeavesTheNodeOnItsRelays(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	taken, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer taken.Close()
	var mu sync.Mutex
	var logs []string
	a := hookedFounder(t, ctx, rs, func(o *Options) {
		o.DirectListen = taken.Addr().String()
		o.InterfaceAddrs = noInterfaces
		o.Logf = func(format string, args ...any) {
			mu.Lock()
			defer mu.Unlock()
			logs = append(logs, format)
			t.Logf(format, args...)
		}
	})
	if addr := a.d.DirectAddr(); addr != "" {
		t.Fatalf("DirectAddr() = %q on a taken port, want none", addr)
	}
	if got := names(a.ls(t).Members); got != "a" {
		t.Fatalf("ls members %q, want the node running on its relays", got)
	}
	mu.Lock()
	defer mu.Unlock()
	n := 0
	for _, l := range logs {
		if strings.HasPrefix(l, "direct: cannot listen") {
			n++
		}
	}
	if n != 1 {
		t.Fatalf("logged the taken port %d times, want once", n)
	}
}

// Account sessions, which any key may open, spend their direct-listener handshake tokens: a LAN peer that keeps
// finishing account handshakes is refused 429 once its bucket is empty. A listed phone's confirmed sessions give
// their tokens back, so it opens far more than a bucket's worth.
func TestAccountHandshakesSpendDirectTokensAndListedSessionsGiveThemBack(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	frozen := time.Unix(1_000_000, 0)
	a := hookedFounder(t, ctx, rs, func(o *Options) {
		o.DirectListen = "127.0.0.1:0"
		o.DirectPrivatePeersOnly = true
		o.InterfaceAddrs = noInterfaces
		o.DirectNow = func() time.Time { return frozen }
	})
	key := newKey(t)
	prog := newProgram(t, "goat2", key)
	prog.serve()
	h := register(t, a, "goat2", prog.port(), key)
	listed := phone(t)
	h.setList(t, 1, listed)
	direct := []string{directURL(a)}

	for i := range 3 * relay.DirectHandshakeBurst {
		sec, err := openMember(ctx, direct, listed, a.d.NodeID(), a.id.NoisePub, goatService())
		if err != nil {
			t.Fatalf("listed session %d: %v", i+1, err)
		}
		if err := echo(ctx, sec, "hi"); err != nil {
			t.Fatalf("listed session %d: echo: %v", i+1, err)
		}
		sec.Close(wire.CodeNormal)
	}

	stranger := phone(t)
	account := func() error {
		sec, _, err := openSessionVia(ctx, direct, a.d.NodeID(), func(ctx context.Context, conn relay.Conn) (*session.Pending, error) {
			return session.InitiateHandshake(ctx, conn, session.KindAccount, a.d.NodeID(), a.id.NoisePub, stranger, nil,
				session.Payload{V: 1, Stream: "account", Name: "probe"})
		})
		if err == nil {
			sec.Close(wire.CodeNormal)
		}
		return err
	}
	for i := range relay.DirectHandshakeBurst {
		if err := account(); err != nil {
			t.Fatalf("account handshake %d inside the burst: %v", i+1, err)
		}
	}
	ws, res, err := websocket.Dial(ctx, directURL(a)+"/v1/client/"+a.d.NodeID(), nil)
	if err == nil {
		ws.CloseNow()
		t.Fatal("an upgrade after a bucket of account handshakes was admitted, want 429")
	}
	if res == nil || res.StatusCode != http.StatusTooManyRequests {
		t.Fatalf("an upgrade after a bucket of account handshakes: %v (%v), want HTTP 429", err, res)
	}
}
