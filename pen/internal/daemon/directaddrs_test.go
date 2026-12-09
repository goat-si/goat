package daemon

import (
	"context"
	"net/netip"
	"slices"
	"strconv"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/directaddrs"
	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
	"github.com/goat-si/goat/apps/pen/internal/session"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

func addrsPayload() session.Payload { return session.Payload{V: 1, Stream: directaddrs.Stream} }

// askAddrs runs one addrs session as id and returns the node's answer and the code the node closed with after it.
func askAddrs(ctx context.Context, rs *relaytest.Server, id *ident.Identity, n *node) ([]string, uint16, error) {
	sec, err := dialAs(ctx, rs, id, n, addrsPayload())
	if err != nil {
		return nil, 0, err
	}
	defer sec.Close(wire.CodeNormal)
	rec, err := sec.Recv(ctx)
	if err != nil {
		return nil, 0, err
	}
	addrs, err := directaddrs.Decode(rec)
	if err != nil {
		return nil, 0, err
	}
	_, err = sec.Recv(ctx)
	return addrs, relay.CodeOf(err), nil
}

// Only a phone the goat2 registration lists learns the node's direct candidates; a member, an unlisted key and a key
// the list dropped get 4401 before message 2, exactly what a node older than 1.5 answers, and nothing else.
func TestTheAddrsStreamAnswersOnlyAListedPhone(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 60*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a := hookedFounder(t, ctx, rs, func(o *Options) {
		o.DirectListen = "127.0.0.1:0"
		o.DirectAddrs = []string{"127.0.0.1"}
		o.InterfaceAddrs = func() []IfaceAddr { return nil }
	})
	key := newKey(t)
	prog := newProgram(t, "goat2", key)
	prog.serve()
	h := register(t, a, "goat2", prog.port(), key)
	listed, other := phone(t), phone(t)
	h.setList(t, 1, listed)

	port := netip.MustParseAddrPort(a.d.DirectAddr()).Port()
	want := []string{"127.0.0.1:" + strconv.Itoa(int(port))}
	// More asks than the per-key phone slot cap: every answered session gives its slot back.
	for i := range phoneSlotsPerKey + 2 {
		got, code, err := askAddrs(ctx, rs, listed, a)
		if err != nil {
			t.Fatalf("ask %d: %v", i, err)
		}
		if !slices.Equal(got, want) || code != wire.CodeNormal {
			t.Fatalf("ask %d = %v closed %d, want %v closed 1000", i, got, code, want)
		}
	}
	if _, err := dialAs(ctx, rs, other, a, addrsPayload()); relay.CodeOf(err) != wire.CodeNotAdmitted {
		t.Fatalf("unlisted key: %v, want 4401", err)
	}
	b := joiner(t, ctx, rs, a.invite(t, time.Minute), "b")
	if _, err := dialAs(ctx, rs, b.id, a, addrsPayload()); relay.CodeOf(err) != wire.CodeNotAdmitted {
		t.Fatalf("member: %v, want 4401", err)
	}
	h.setList(t, 2, other)
	if _, err := dialAs(ctx, rs, listed, a, addrsPayload()); relay.CodeOf(err) != wire.CodeNotAdmitted {
		t.Fatalf("dropped key: %v, want 4401", err)
	}
	if got, _, err := askAddrs(ctx, rs, other, a); err != nil || !slices.Equal(got, want) {
		t.Fatalf("newly listed key: %v, %v", got, err)
	}
	h.c.Close() // the registration ends with its holder
	waitForCondition(t, 10*time.Second, "the ended registration to refuse addrs", func() bool {
		_, err := dialAs(ctx, rs, other, a, addrsPayload())
		return relay.CodeOf(err) == wire.CodeNotAdmitted
	})
}

// The candidates are the addrs record's addresses, sorted, then the LAN addresses (private IPv4 on a real adapter,
// default route first, never link-local, public, loopback or a Tailscale address on another interface), all on the
// listener's port; a listener bound to one IP gives only that IP, and no listener gives none.
func TestDirectCandidatesArePrivateAddressesOnTheListenerPort(t *testing.T) {
	ifaces := []IfaceAddr{
		{Name: "en0", MTU: 1500, Addr: netip.MustParseAddr("192.168.1.20")},
		{Name: "en0", MTU: 1500, Addr: netip.MustParseAddr("fe80::1")},
		{Name: "en0", MTU: 1500, Addr: netip.MustParseAddr("169.254.3.4")},
		{Name: "en0", MTU: 1500, Addr: netip.MustParseAddr("8.8.8.8")},
		{Name: "en0", MTU: 1500, Addr: netip.MustParseAddr("2001:db8::5")},
		{Name: "en1", MTU: 1500, Addr: netip.MustParseAddr("10.1.2.3")},
		{Name: "lo0", MTU: 16384, Addr: netip.MustParseAddr("127.0.0.1")},
		{Name: "utun4", MTU: 1280, Addr: netip.MustParseAddr("100.101.1.2")},
		{Name: "utun4", MTU: 1280, Addr: netip.MustParseAddr("fd7a:115c:a1e0::9")},
	}
	accept := func(context.Context, netip.AddrPort) error { return nil }
	d := &Daemon{opt: Options{DirectAddrs: []string{"172.16.0.9"}, InterfaceAddrs: func() []IfaceAddr { return ifaces },
		DefaultRouteAddr: route("10.1.2.3"), DirectProbe: accept}}
	if got := d.directCandidates(); got != nil {
		t.Fatalf("no listener: %v, want none", got)
	}
	d.direct.listeners = []*boundListener{{addr: "[::]:47021"}}
	d.direct.tailnet = tailnetBindIPs(ifaces) // what lan mode's open settles (startLANTailnetLocked)
	want := []string{"100.101.1.2:47021", "172.16.0.9:47021", "[fd7a:115c:a1e0::9]:47021", "10.1.2.3:47021", "192.168.1.20:47021"}
	if got := d.directCandidates(); !slices.Equal(got, want) {
		t.Fatalf("candidates = %v, want %v", got, want)
	}
	d.direct.listeners = []*boundListener{{addr: "192.168.1.20:47022"}}
	if got := d.directCandidates(); !slices.Equal(got, []string{"192.168.1.20:47022"}) {
		t.Fatalf("bound listener: %v", got)
	}
	many := []IfaceAddr{}
	for i := range 40 {
		many = append(many, IfaceAddr{Name: "en0", MTU: 1500, Addr: netip.AddrFrom4([4]byte{10, 0, 0, byte(i + 1)})})
	}
	d = &Daemon{opt: Options{InterfaceAddrs: func() []IfaceAddr { return many }, DefaultRouteAddr: route(""), DirectProbe: accept}}
	d.direct.listeners = []*boundListener{{addr: "0.0.0.0:47021"}}
	if got := d.directCandidates(); len(got) != directaddrs.MaxAddrs {
		t.Fatalf("%d candidates, want the cap %d", len(got), directaddrs.MaxAddrs)
	}
}

// A listed phone's addrs sessions over the direct listener give their handshake tokens back like its service sessions,
// so asking for addresses never uses up the phone's bucket.
func TestAddrsSessionsOverTheDirectListenerGiveTheirTokensBack(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 60*time.Second)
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
	for i := range 2 * relay.DirectHandshakeBurst {
		sec, err := openMember(ctx, direct, listed, a.d.NodeID(), a.id.NoisePub, addrsPayload())
		if err != nil {
			t.Fatalf("addrs session %d: %v", i+1, err)
		}
		rec, err := sec.Recv(ctx)
		if err != nil {
			t.Fatalf("addrs session %d: %v", i+1, err)
		}
		if _, err := directaddrs.Decode(rec); err != nil {
			t.Fatalf("addrs session %d: %v", i+1, err)
		}
		sec.Close(wire.CodeNormal)
	}
}
