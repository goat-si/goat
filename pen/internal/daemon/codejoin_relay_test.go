package daemon

import (
	"context"
	"encoding/json"
	"errors"
	"net"
	"strings"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
	"github.com/goat-si/goat/apps/pen/internal/session"
)

const testRendezvous = "tail1234.ts.net/100.101.1.2"

// relayJoinPair is a member node a with no direct listener (Windows, a strict firewall, direct connections off) and a
// lone joiner b whose direct dial to a never connects, both on one relay.
func relayJoinPair(t *testing.T, ctx context.Context, rs *relaytest.Server, set func(*Options)) (a, b *node) {
	t.Helper()
	st := shortDir(t)
	id := identity(t, st, rs.URL, "member")
	if _, err := mesh.Found(st, id, "member", 1); err != nil {
		t.Fatal(err)
	}
	a = startWith(t, ctx, rs, st, func(o *Options) {
		o.InterfaceAddrs = noInterfaces
		if set != nil {
			set(o)
		}
	})
	bst := shortDir(t)
	bid := identity(t, bst, rs.URL, "joiner")
	if _, err := mesh.Found(bst, bid, "joiner", 1); err != nil {
		t.Fatal(err)
	}
	b = startWithDaemon(t, ctx, rs, bst, func(*Options) {}, func(d *Daemon) {
		d.allowLoopbackCodeJoin = true
		d.codeJoinDial = func(context.Context, string, string) (net.Conn, error) {
			return nil, errors.New("connect: connection refused")
		}
	})
	return a, b
}

// openRendezvous opens (label) or closes ("") n's rendezvous. An open one is returned only once rs has registered its
// uplink: Up means the uplink answered the relay's challenge, and the relay still closes 4404 until it has checked the
// answer (CI run 49001974276, TestCodeJoinThroughTheRelayRendezvous/decline).
func openRendezvous(t *testing.T, rs *relaytest.Server, n *node, label string) RendezvousResult {
	t.Helper()
	var res RendezvousResult
	if err := Call(n.st, Request{Op: "join.code.relay", Label: label}, &res); err != nil {
		t.Fatal(err)
	}
	if label == "" {
		return res
	}
	if !res.Open || !res.Up {
		t.Fatalf("join.code.relay %q answered %+v, want open with an uplink up", label, res)
	}
	id, err := rendezvousIdentity(label)
	if err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	if err := rs.WaitOnline(ctx, ident.NodeID(id.SignPub)); err != nil {
		t.Fatalf("the relay never registered the rendezvous %q: %v", label, err)
	}
	return res
}

type codeLine struct{ T, Code, Node, Path string }

// startRelayJoin sends join.code toward a dead address with rendezvous label from b and returns the connection and
// its first line (or the error it ended with).
func startRelayJoin(t *testing.T, b *node, label string) (*Client, codeLine, error) {
	t.Helper()
	join, err := Dial(b.st)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { join.Close() })
	join.SetDeadline(time.Now().Add(30 * time.Second))
	if err = join.Send(Request{Op: "join.code", Address: "127.0.0.1:9", Rendezvous: label, Name: "joiner"}); err != nil {
		t.Fatal(err)
	}
	var code codeLine
	err = join.Next(&code)
	return join, code, err
}

func watchJoins(t *testing.T, a *node) (*Client, *codeWatch) {
	t.Helper()
	watch, err := Dial(a.st)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { watch.Close() })
	watch.SetDeadline(time.Now().Add(30 * time.Second))
	if err = watch.Send(Request{Op: "join.code.watch"}); err != nil {
		t.Fatal(err)
	}
	var w codeWatch
	if err = watch.Next(&w); err != nil {
		t.Fatal(err)
	}
	return watch, &w
}

// Option C: with no direct path, a code join meets the other machine at its rendezvous on the relay. Both screens
// show the same code (the handshake's SAS), the member's person accepts, the joiner's person confirms, and the joiner
// becomes a member; a code the person says differs, or a decline, joins nothing.
func TestCodeJoinThroughTheRelayRendezvous(t *testing.T) {
	for _, order := range []string{"accept", "codes-differ", "decline"} {
		t.Run(order, func(t *testing.T) {
			ctx, cancel := context.WithCancel(context.Background())
			defer cancel()
			rs := relaytest.New()
			defer rs.Close()
			a, b := relayJoinPair(t, ctx, rs, nil)
			if a.d.DirectAddr() != "" {
				t.Fatal("the member has a direct listener")
			}
			if res := openRendezvous(t, rs, a, testRendezvous); !res.Open || res.Relays != 1 {
				t.Fatalf("join.code.relay answered %+v", res)
			}
			watch, w := watchJoins(t, a)
			join, code, err := startRelayJoin(t, b, testRendezvous)
			if err != nil {
				t.Fatal(err)
			}
			if code.T != "code" || code.Path != "relay" || code.Node != a.d.NodeID() || len(code.Code) != 6 {
				t.Fatalf("join.code answered %+v", code)
			}
			if err = watch.Next(w); err != nil {
				t.Fatal(err)
			}
			if len(w.Requests) != 1 || w.Requests[0].Name != "joiner" || w.Requests[0].Code != code.Code {
				t.Fatalf("the member shows %+v, the joiner %+v: the codes must match", w.Requests, code)
			}
			answer := func(accept bool) {
				var result struct{ State string }
				if err := Call(a.st, Request{Op: "join.code.answer", ID: w.Requests[0].ID, Accept: accept}, &result); err != nil {
					t.Fatal(err)
				}
			}
			switch order {
			case "accept":
				answer(true)
				if err = join.Send(Request{Op: "confirm"}); err != nil {
					t.Fatal(err)
				}
			case "codes-differ":
				// The joiner's person sees a different code on the other screen and says so.
				if err = join.Send(Request{Op: "cancel"}); err != nil {
					t.Fatal(err)
				}
			case "decline":
				answer(false)
			}
			var ls LsReply
			err = join.Next(&ls)
			if order == "accept" {
				if err != nil {
					t.Fatal(err)
				}
				if len(ls.Members) != 2 || len(a.ls(t).Members) != 2 {
					t.Fatalf("membership: %+v %+v", ls.Members, a.ls(t).Members)
				}
				return
			}
			prefix := map[string]string{"codes-differ": "cancelled", "decline": "declined"}[order]
			if err == nil || !strings.HasPrefix(err.Error(), prefix) {
				t.Fatalf("want %s, got %v", prefix, err)
			}
			for len(w.Requests) != 0 {
				if err = watch.Next(w); err != nil {
					t.Fatal(err)
				}
			}
			if len(a.ls(t).Members) != 1 || len(b.ls(t).Members) != 1 {
				t.Fatalf("a refused join changed membership: %d %d", len(a.ls(t).Members), len(b.ls(t).Members))
			}
		})
	}
}

// Without an open rendezvous, or toward another label, the joiner finds nobody and the member never sees a request;
// closing the rendezvous ends new joins at once; with a reachable direct listener the direct path wins.
func TestCodeJoinRendezvousOnlyWhileOpen(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a, b := relayJoinPair(t, ctx, rs, nil)
	watch, w := watchJoins(t, a)

	if _, _, err := startRelayJoin(t, b, testRendezvous); err == nil || !strings.Contains(err.Error(), "through a relay") {
		t.Fatalf("no rendezvous open: %v", err)
	}
	openRendezvous(t, rs, a, testRendezvous)
	if _, _, err := startRelayJoin(t, b, "tail9999.ts.net/100.101.1.2"); err == nil || !strings.Contains(err.Error(), "through a relay") {
		t.Fatalf("another tailnet's label: %v", err)
	}
	if res := openRendezvous(t, rs, a, ""); res.Open {
		t.Fatalf("closing answered %+v", res)
	}
	if _, _, err := startRelayJoin(t, b, testRendezvous); err == nil {
		t.Fatal("a closed rendezvous still took a join")
	}
	watch.SetDeadline(time.Now().Add(300 * time.Millisecond))
	if err := watch.Next(w); err == nil {
		t.Fatalf("the member saw a request: %+v", w.Requests)
	}

	// Invalid labels are refused before anything is dialed.
	for _, bad := range []string{"has space", strings.Repeat("x", maxRendezvousLabel+1)} {
		if err := Call(a.st, Request{Op: "join.code.relay", Label: bad}, &RendezvousResult{}); err == nil {
			t.Fatalf("label %q was taken", bad)
		}
	}
}

// A direct listener that answers is used first even when a rendezvous is named.
func TestCodeJoinPrefersTheDirectPath(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a, b := relayJoinPair(t, ctx, rs, func(o *Options) { o.DirectListen = "127.0.0.1:0" })
	b.d.codeJoinDial = nil
	openRendezvous(t, rs, a, testRendezvous)
	join, err := Dial(b.st)
	if err != nil {
		t.Fatal(err)
	}
	defer join.Close()
	join.SetDeadline(time.Now().Add(15 * time.Second))
	if err = join.Send(Request{Op: "join.code", Address: a.d.DirectAddr(), Rendezvous: testRendezvous, Name: "joiner"}); err != nil {
		t.Fatal(err)
	}
	var code codeLine
	if err = join.Next(&code); err != nil {
		t.Fatal(err)
	}
	if code.Path != "direct" {
		t.Fatalf("join.code took %q with a direct listener answering", code.Path)
	}
}

// The rendezvous carries code joins only: a member's session, or any other stream, is refused there with 4401 even for
// a key the member admits on its other paths.
func TestRendezvousAdmitsCodeJoinsOnly(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a, _ := relayJoinPair(t, ctx, rs, nil)
	openRendezvous(t, rs, a, testRendezvous)
	id, err := rendezvousIdentity(testRendezvous)
	if err != nil {
		t.Fatal(err)
	}
	for _, stream := range []string{"mesh", "tcp", "service"} {
		conn, err := relay.Dial(ctx, rs.URL, ident.NodeID(id.SignPub))
		if err != nil {
			t.Fatal(err)
		}
		p, err := conn.Recv(ctx)
		if err != nil {
			t.Fatal(err)
		}
		var info rendezvousInfo
		if err := json.Unmarshal(p, &info); err != nil || info.Node != a.d.NodeID() {
			t.Fatalf("first message %s", p)
		}
		// a's own identity: a member key everywhere else.
		_, err = session.Initiate(ctx, conn, session.KindSession, info.Node, a.d.id.NoisePub, a.d.id, nil, session.Payload{V: 1, Stream: stream, Port: 22, Name: "goat2"})
		if relay.CodeOf(err) != 4401 {
			t.Fatalf("stream %s on the rendezvous: %v, want 4401", stream, err)
		}
		conn.Close(1000)
	}
}

// The rendezvous identity depends on the label alone: both machines derive the same nodeId, and another label another.
func TestRendezvousIdentityIsTheLabels(t *testing.T) {
	a, err := rendezvousIdentity(testRendezvous)
	if err != nil {
		t.Fatal(err)
	}
	b, _ := rendezvousIdentity(testRendezvous)
	c, _ := rendezvousIdentity("tail9999.ts.net/100.101.1.2")
	if ident.NodeID(a.SignPub) != ident.NodeID(b.SignPub) || ident.NodeID(a.SignPub) == ident.NodeID(c.SignPub) {
		t.Fatal("rendezvous nodeIds do not follow the label")
	}
}

// join.code.relay answers Up once the rendezvous uplink has answered the relay's challenge, and a busy relay registers it
// only after checking that answer: a join in between met 4404 (CI run 49001974276). openRendezvous waits for the
// registration, so a join right after it reaches the member even when the relay checks the answer late.
func TestCodeJoinRightAfterASlowRendezvousRegistration(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a, b := relayJoinPair(t, ctx, rs, nil)
	release := rs.HoldNextUplinkMessage()
	defer release()
	late := time.AfterFunc(300*time.Millisecond, release)
	defer late.Stop()
	openRendezvous(t, rs, a, testRendezvous)
	_, code, err := startRelayJoin(t, b, testRendezvous)
	if err != nil {
		t.Fatal(err)
	}
	if code.T != "code" || code.Path != "relay" || code.Node != a.d.NodeID() {
		t.Fatalf("join.code answered %+v", code)
	}
}
