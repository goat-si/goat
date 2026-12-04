package mobile

import (
	"context"
	"crypto/rand"
	"fmt"
	"io"
	"net"
	"os"
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/pathrace"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
	"github.com/goat-si/goat/apps/pen/internal/session"
)

// A hint that is not a dialable LAN/overlay endpoint is dropped, never failing the node. A node needs a relay or a
// usable hint: one paired from a pairing QR version 2 without a relay (CONTRACT v1.7 "Pairing QR") is dialled on its
// addresses alone.
func TestNodeFromHintsDropsUnusableHintsAndKeepsTheRelays(t *testing.T) {
	id, err := ident.Generate(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	nid, pub := id.NodeID(), ident.B64.EncodeToString(id.NoisePub)
	hints := strings.Join([]string{"8.8.8.8:47021", "not an address", "192.168.1.10:47021", "[fe80::1]:47021",
		"127.0.0.1:47021", "192.168.1.10:47021", "100.101.1.2:47022", "192.168.1.10:0"}, "\n")
	n, err := NodeFromHints(nid, pub, hints, "https://relay.example")
	if err != nil {
		t.Fatal(err)
	}
	if got, want := n.DirectAddrs(), "ws://192.168.1.10:47021\nws://100.101.1.2:47022"; got != want {
		t.Fatalf("DirectAddrs() = %q, want %q", got, want)
	}
	n, err = NodeFromHints(nid, pub, "8.8.8.8:47021\n100.101.1.2:47021", "")
	if err != nil {
		t.Fatalf("a node with a usable hint and no relay: %v", err)
	}
	if got, want := n.DirectAddrs(), "ws://100.101.1.2:47021"; got != want {
		t.Fatalf("DirectAddrs() = %q, want %q", got, want)
	}
	if _, err := NodeFromHints(nid, pub, "8.8.8.8:47021\nnot an address", ""); err == nil {
		t.Fatal("a node with no relay and no usable hint was accepted")
	}
	if _, err := NodeFromHints("bad", pub, "", "https://relay.example"); err == nil {
		t.Fatal("a bad node id was accepted")
	}
	many := make([]string, 0, 2*maxDirectCandidates)
	for i := range 2 * maxDirectCandidates {
		many = append(many, fmt.Sprintf("10.0.0.%d:47021", i+1))
	}
	n, err = NodeFromHints(nid, pub, strings.Join(many, "\n"), "https://relay.example")
	if err != nil {
		t.Fatal(err)
	}
	if got := strings.Split(n.DirectAddrs(), "\n"); len(got) != maxDirectCandidates {
		t.Fatalf("%d candidates kept, want the cap %d", len(got), maxDirectCandidates)
	}
}

// A phone given the node's direct address as a hint (beside one that goes nowhere) pairs and dials on the direct path.
func TestAPhoneWithADirectHintReachesTheNodeDirectly(t *testing.T) {
	allowLoopbackDirect.Store(true)
	defer allowLoopbackDirect.Store(false)
	defer pathrace.SetDirectHeadStart(time.Hour)()
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	secret := make([]byte, 32)
	rand.Read(secret)
	nid, directAddr := fakeDualNode(t, ctx, rs, secret)
	node, err := NodeFromHints(nid.NodeID(), ident.B64.EncodeToString(nid.NoisePub), "8.8.8.8:1\n"+directAddr, rs.URL)
	if err != nil {
		t.Fatal(err)
	}
	phone, err := NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	p, err := Pair(phone, node, "goat2", secret, 10000)
	if err != nil {
		t.Fatal(err)
	}
	if p.Path() != relay.DirectLabel {
		t.Fatalf("pair Path() = %q, want direct", p.Path())
	}
	p.Close()
	d, err := Dial(phone, node, "goat2", 10000)
	if err != nil {
		t.Fatal(err)
	}
	if d.Path() != relay.DirectLabel {
		t.Fatalf("dial Path() = %q, want direct", d.Path())
	}
	roundTrip(t, d, "hinted-direct")
	d.Close()
}

// impostorListener serves the client path for nodeID but answers the handshake with another key, as a LAN device that
// advertised the paired node's id would.
func impostorListener(t *testing.T, ctx context.Context, nodeID string) string {
	t.Helper()
	fake, err := ident.Generate(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	accept := make(chan relay.Conn, 16)
	ds := &relay.DirectServer{NodeID: nodeID, Accept: accept, Ctx: ctx}
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	srv := ds.Server()
	go srv.Serve(ds.Listen(ln))
	t.Cleanup(func() { srv.Close(); ln.Close() })
	go func() {
		for {
			select {
			case <-ctx.Done():
				return
			case c := <-accept:
				go session.Respond(ctx, c, fake, nodeID, func(byte, []byte, session.Payload) ([]byte, error) { return nil, nil })
			}
		}
	}()
	return ln.Addr().String()
}

// A hint is only a hint: a listener that answers for the paired node id with another Noise key never wins, and the
// session goes to the relay, where the real node answers.
func TestADirectHintAnsweredWithAnotherKeyLosesToTheRelay(t *testing.T) {
	allowLoopbackDirect.Store(true)
	defer allowLoopbackDirect.Store(false)
	defer pathrace.SetDirectHeadStart(time.Hour)()
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	secret := make([]byte, 32)
	rand.Read(secret)
	nid, _ := fakeDualNode(t, ctx, rs, secret)
	node, err := NodeFromHints(nid.NodeID(), ident.B64.EncodeToString(nid.NoisePub), impostorListener(t, ctx, nid.NodeID()), rs.URL)
	if err != nil {
		t.Fatal(err)
	}
	phone, err := NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	p, err := Pair(phone, node, "goat2", secret, 10000)
	if err != nil {
		t.Fatalf("pair with an impostor hint: %v", err)
	}
	if p.Path() != rs.URL {
		t.Fatalf("pair Path() = %q, want the relay %q", p.Path(), rs.URL)
	}
	roundTrip(t, p, "past-the-impostor")
	p.Close()
}

// TestMeasureTimeToFirstByte prints the time from Dial to the first echoed byte for the paths a phone meets, on
// loopback with the relay holding each client message 40 ms (a far relay). It only measures; run it with
// GOAT2_PEN_MEASURE=1 go test -run TestMeasureTimeToFirstByte -v ./mobile.
func TestMeasureTimeToFirstByte(t *testing.T) {
	if os.Getenv("GOAT2_PEN_MEASURE") != "1" {
		t.Skip("measurement only: set GOAT2_PEN_MEASURE=1")
	}
	allowLoopbackDirect.Store(true)
	defer allowLoopbackDirect.Store(false)
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.NewUnstarted()
	rs.ForwardDelay = 40 * time.Millisecond
	rs.Start()
	defer rs.Close()
	secret := make([]byte, 32)
	rand.Read(secret)
	nid, directAddr := fakeDualNode(t, ctx, rs, secret)
	pub := ident.B64.EncodeToString(nid.NoisePub)
	phone, err := NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	pair, err := NodeFromHints(nid.NodeID(), pub, "", rs.URL)
	if err != nil {
		t.Fatal(err)
	}
	p, err := Pair(phone, pair, "goat2", secret, 10000)
	if err != nil {
		t.Fatal(err)
	}
	p.Close()
	silent, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer silent.Close()
	go func() {
		for {
			c, err := silent.Accept()
			if err != nil {
				return
			}
			go func() { defer c.Close(); io.Copy(io.Discard, c) }()
		}
	}()
	ttfb := func(hints string) (time.Duration, string) {
		node, err := NodeFromHints(nid.NodeID(), pub, hints, rs.URL)
		if err != nil {
			t.Fatal(err)
		}
		start := time.Now()
		d, err := Dial(phone, node, "goat2", 10000)
		if err != nil {
			t.Fatal(err)
		}
		defer d.Close()
		if err := d.Send([]byte("x")); err != nil {
			t.Fatal(err)
		}
		if _, err := d.Recv(); err != nil {
			t.Fatal(err)
		}
		return time.Since(start), d.Path()
	}
	const runs = 21
	median := func(name, hints string, before func()) {
		var ds []time.Duration
		path := ""
		for range runs {
			if before != nil {
				before()
			}
			d, p := ttfb(hints)
			ds = append(ds, d)
			path = p
		}
		slices.Sort(ds)
		t.Logf("%-52s median %6.1f ms  p90 %6.1f ms  path %s", name, ms(ds[runs/2]), ms(ds[runs*9/10]), path)
	}
	relayOnly := func() { pathrace.ForgetRelayWinners() }
	median("relay only (phone before this lane)", "", nil)
	median("LAN direct hint (phone after this lane)", directAddr, relayOnly)
	restore := pathrace.SetDirectHeadStart(300 * time.Millisecond)
	median("blackholed hint + relay, 300 ms head start (before)", silent.Addr().String(), relayOnly)
	restore()
	median("blackholed hint + relay, 100 ms head start (after)", silent.Addr().String(), relayOnly)
	median("blackholed hint + relay, after a relay win (0 ms)", silent.Addr().String(), nil)
}

func ms(d time.Duration) float64 { return float64(d.Microseconds()) / 1000 }

// A machine with no relay a phone may dial (pairing QR version 2 without relays, CONTRACT v1.7 "Pairing QR") pairs and
// is dialled over its direct address alone, with the same Noise handshake. With that address gone there is no path: the
// dial fails with no close code (a direct path never carries the node's verdict), so the phone shows it as unreachable,
// never as a refusal that would forget the machine.
func TestAPhoneWithNoRelayPairsAndDialsOverItsDirectHintAlone(t *testing.T) {
	allowLoopbackDirect.Store(true)
	defer allowLoopbackDirect.Store(false)
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	secret := make([]byte, 32)
	rand.Read(secret)
	nid, directAddr := fakeDualNode(t, ctx, rs, secret)
	pub := ident.B64.EncodeToString(nid.NoisePub)
	node, err := NodeFromHints(nid.NodeID(), pub, directAddr, "")
	if err != nil {
		t.Fatal(err)
	}
	phone, err := NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	p, err := Pair(phone, node, "goat2", secret, 10000)
	if err != nil {
		t.Fatal(err)
	}
	if p.Path() != relay.DirectLabel {
		t.Fatalf("pair Path() = %q, want direct", p.Path())
	}
	p.Close()
	d, err := Dial(phone, node, "goat2", 10000)
	if err != nil {
		t.Fatal(err)
	}
	if d.Path() != relay.DirectLabel {
		t.Fatalf("dial Path() = %q, want direct", d.Path())
	}
	roundTrip(t, d, "relayless-direct")
	d.Close()

	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	closed := ln.Addr().String()
	ln.Close()
	gone, err := NodeFromHints(nid.NodeID(), pub, closed, "")
	if err != nil {
		t.Fatal(err)
	}
	if _, err := Dial(phone, gone, "goat2", 3000); err == nil {
		t.Fatal("a dial with no relay and no listening address succeeded")
	} else if code := RelayCloseCode(err); code != 0 {
		t.Fatalf("no path gave close code %d, want none (unreachable, not refused)", code)
	}
}
