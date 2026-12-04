package daemon

import (
	"context"
	"net"
	"strings"
	"sync"
	"testing"

	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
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
