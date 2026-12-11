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

// primaryDialLine is op service.dial.primary for member m's service name, from a session that runs on relay current.
func primaryDialLine(m mesh.Member, name, current string) string {
	b, _ := json.Marshal(map[string]string{"op": "service.dial.primary", "nodeId": m.NodeID, "noisePub": m.NoisePub, "name": name, "relay": current})
	return string(b) + "\n"
}

// primaryPair is a (uplinks on both relays) and b, whose relays are primary then fallback, with a's goat2 program.
func primaryPair(t *testing.T, ctx context.Context) (a, b *node, am mesh.Member, primary, fallback *relaytest.Server, p *program) {
	t.Helper()
	primary, fallback = relaytest.New(), relaytest.New()
	t.Cleanup(primary.Close)
	t.Cleanup(fallback.Close)
	a = founderOn(t, ctx, "a", primary, fallback)
	b = joiner(t, ctx, primary, a.invite(t, time.Minute), "b")
	var st Status
	if err := Call(b.st, Request{Op: "relays", Relays: []string{primary.URL, fallback.URL}}, &st); err != nil {
		t.Fatal(err)
	}
	key := newKey(t)
	p = newProgram(t, "goat2", key)
	p.serve()
	register(t, a, "goat2", p.port(), key)
	return a, b, memberNamed(t, b, "a"), primary, fallback, p
}

// A host whose link already runs on this node's primary relay is told no_better_path at once: nothing is dialed, so
// the host's periodic fail-back probe costs nothing while the link is where it should be.
func TestServiceDialPrimaryOnThePrimaryAlreadyFailsWithoutDialing(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	_, b, am, primary, _, p := primaryPair(t, ctx)

	for _, current := range []string{primary.URL, primary.URL + "/", ""} {
		dc := serviceDial(t, b, primaryDialLine(am, "goat2", current), nil)
		if dc.reply["t"] != "failed" || dc.reply["code"] != "no_better_path" {
			t.Fatalf("relay %q: answer %v, want failed with code no_better_path", current, dc.reply)
		}
	}
	if n := p.accepts.Load(); n != 0 {
		t.Fatalf("a dial with no better path reached the program %d times", n)
	}
	waitFor(t, 5*time.Second, "the refused primary dial kept its slot", func() bool { return len(b.d.dialSlots) == 0 })
}

// A host whose link fell onto the fallback relay asks for the primary: the session runs on the primary relay alone
// (its path line names it), and when the primary cannot carry it the dial fails instead of landing on another relay.
func TestServiceDialPrimaryFromAFallbackRacesOnlyThePrimaryRelay(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	_, b, am, primary, fallback, _ := primaryPair(t, ctx)

	dc := serviceDial(t, b, primaryDialLine(am, "goat2", fallback.URL), nil)
	if dc.reply["t"] != "ready" || dc.reply["path"] != "pen-path v1 relay "+primary.URL {
		t.Fatalf("answer %v, want ready on the primary relay %s", dc.reply, primary.URL)
	}
	dc.c.Close()

	primary.Close()
	down := serviceDial(t, b, primaryDialLine(am, "goat2", fallback.URL), nil)
	if down.reply["t"] == "ready" {
		t.Fatalf("with the primary relay down the dial answered %v; it must not use another relay", down.reply)
	}
	if path := down.reply["path"]; strings.Contains(path, fallback.URL) {
		t.Fatalf("the primary-only dial ran on the fallback relay: %v", down.reply)
	}
}

func TestStatusAdvertisesServiceDialPrimary(t *testing.T) {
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
		if f == "service.dial.primary/1" {
			return
		}
	}
	t.Fatalf("features %v lack service.dial.primary/1", s.Features)
}
