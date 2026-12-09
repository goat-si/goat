package daemon

import (
	"context"
	"encoding/json"
	"strings"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
)

// directDialLine is op service.dial.direct for member m's service name (contract "Service dial", direct only).
func directDialLine(m mesh.Member, name string) string {
	b, _ := json.Marshal(map[string]string{"op": "service.dial.direct", "nodeId": m.NodeID, "noisePub": m.NoisePub, "name": name})
	return string(b) + "\n"
}

// publishedDirectPair starts a, whose direct listener runs on loopback and is published in its addrs record, and b,
// which sees that address; loopback candidates are dialable for the test.
func publishedDirectPair(t *testing.T, ctx context.Context, rs *relaytest.Server) (a, b *node, am mesh.Member) {
	t.Helper()
	dialLoopback.Store(true)
	t.Cleanup(func() { dialLoopback.Store(false) })
	st := shortDir(t)
	id := identity(t, st, rs.URL, "a")
	if _, err := mesh.Found(st, id, "a", 1); err != nil {
		t.Fatal(err)
	}
	a = startWith(t, ctx, rs, st, func(o *Options) {
		o.DirectListen = "127.0.0.1:0"
		o.DirectAddrs = []string{"127.0.0.1"}
		o.InterfaceAddrs = noInterfaces
	})
	b = joiner(t, ctx, rs, a.invite(t, time.Minute), "b")
	waitFor(t, 5*time.Second, "b never saw a's published address", func() bool {
		am = memberNamed(t, b, "a")
		return len(am.Addrs) == 1 && am.Addrs[0] == a.d.DirectAddr()
	})
	return a, b, am
}

// A member that publishes no direct address answers a direct-only dial "failed" with code no_direct_path at once:
// nothing is dialed (no relay session, no delivery to the program), while the same member is reached over the relay
// by a plain service.dial.
func TestServiceDialDirectWithNoDirectAddressFailsWithoutDialing(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a := founder(t, ctx, rs, "a", nil)
	b := joiner(t, ctx, rs, a.invite(t, time.Minute), "b")
	key := newKey(t)
	p := newProgram(t, "goat2", key)
	p.serve()
	register(t, a, "goat2", p.port(), key)
	am := memberNamed(t, b, "a")

	dc := serviceDial(t, b, directDialLine(am, "goat2"), nil)
	if dc.reply["t"] != "failed" || dc.reply["code"] != "no_direct_path" || dc.reply["error"] == "" {
		t.Fatalf("answer %v, want failed with code no_direct_path", dc.reply)
	}
	if n := p.accepts.Load(); n != 0 {
		t.Fatalf("a direct-only dial with no direct address reached the program %d times", n)
	}
	waitFor(t, 5*time.Second, "the refused direct dial kept its slot", func() bool { return len(b.d.dialSlots) == 0 })

	plain := serviceDial(t, b, dialLine(am, "goat2"), nil)
	if plain.reply["t"] != "ready" || !strings.HasPrefix(plain.reply["path"], "pen-path v1 relay") {
		t.Fatalf("plain answer %v, want ready over the relay", plain.reply)
	}
}

// A member whose direct listener answers is reached on it: the answer is ready with a direct path line, and the
// stream carries bytes.
func TestServiceDialDirectReachesAPublishedListener(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a, b, am := publishedDirectPair(t, ctx, rs)
	key := newKey(t)
	p := newProgram(t, "goat2", key)
	p.serve()
	register(t, a, "goat2", p.port(), key)

	dc := serviceDial(t, b, directDialLine(am, "goat2"), nil)
	if dc.reply["t"] != "ready" || dc.reply["path"] != "pen-path v1 direct lan" || dc.reply["nodeId"] != am.NodeID {
		t.Fatalf("answer %v, want ready on the direct path", dc.reply)
	}
	dc.send(t, "hello")
	if got := dc.readN(t, 5); got != "hello" {
		t.Fatalf("read %q through the direct stream, want the echo", got)
	}
}

// Once the member's direct listener is gone, a direct-only dial fails and is never carried by a relay, whether b
// still holds the old address (the dial fails) or already saw the withdrawal (nothing to dial).
func TestServiceDialDirectNeverFallsBackToARelay(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a, b, am := publishedDirectPair(t, ctx, rs)
	key := newKey(t)
	p := newProgram(t, "goat2", key)
	p.serve()
	register(t, a, "goat2", p.port(), key)
	var off map[string]any
	if err := Call(a.st, Request{Op: "direct.set", Mode: "off"}, &off); err != nil {
		t.Fatal(err)
	}
	if off["direct"] != "off" {
		t.Fatalf("direct.set off answered %v", off)
	}
	dc := serviceDial(t, b, directDialLine(am, "goat2"), nil)
	if dc.reply["t"] != "failed" {
		t.Fatalf("answer %v, want failed: a direct-only dial never takes a relay", dc.reply)
	}
	plain := serviceDial(t, b, dialLine(am, "goat2"), nil)
	if plain.reply["t"] != "ready" || !strings.HasPrefix(plain.reply["path"], "pen-path v1 relay") {
		t.Fatalf("plain answer %v, want ready over the relay", plain.reply)
	}
}

// A member with nothing to dial is answered no_direct_path even when every service stream place is taken: the answer
// comes before a place is needed (a busy answer would read as "try again" to the host).
func TestServiceDialDirectWithNoDirectAddressIsNotBusyWhenThePlacesAreFull(t *testing.T) {
	old := serviceDialCap
	serviceDialCap = 1
	defer func() { serviceDialCap = old }()
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	_, b, _, _ := openSilent(t, ctx, rs)
	am := memberNamed(t, b, "a")
	if busy := serviceDial(t, b, dialLine(am, "goat2"), nil); busy.reply["t"] != "busy" {
		t.Fatalf("plain answer %v, want busy: the one place is taken", busy.reply)
	}
	dc := serviceDial(t, b, directDialLine(am, "goat2"), nil)
	if dc.reply["t"] != "failed" || dc.reply["code"] != "no_direct_path" {
		t.Fatalf("answer %v, want failed with code no_direct_path", dc.reply)
	}
}

// status lists service.dial.direct/1 among its features.
func TestStatusNamesServiceDialDirect(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a := founder(t, ctx, rs, "a", nil)
	var s Status
	if err := Call(a.st, Request{Op: "status"}, &s); err != nil {
		t.Fatal(err)
	}
	for _, f := range s.Features {
		if f == ServiceDialDirectFeature {
			return
		}
	}
	t.Fatalf("features %v lack %s", s.Features, ServiceDialDirectFeature)
}
