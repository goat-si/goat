package daemon

import (
	"context"
	"net"
	"net/netip"
	"slices"
	"sync/atomic"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/mdns"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
)

// The mDNS record names only addresses on private networks (RFC 1918 on a real adapter, Tailscale's addresses on a
// Tailscale interface; never link-local, which no member dials: dialable) and carries no version: nothing a LAN
// observer learns beyond the node id, the direct port and those addresses (and the mesh id that LAN discovery between
// members filters on).
func TestTheMDNSRecordAdvertisesPrivateAddressesOnlyAndNoVersion(t *testing.T) {
	d := &Daemon{nodeID: "aaaaaaaaaaaaaaaaaaaaaaaaaa", opt: Options{InterfaceAddrs: func() []IfaceAddr {
		var out []IfaceAddr
		for _, s := range []string{"192.168.1.20", "10.0.0.4", "172.16.3.3", "169.254.7.7", "fe80::1",
			"203.0.113.5", "2001:db8::5", "fd00::5", "100.128.0.1", "100.64.9.9"} {
			out = append(out, IfaceAddr{Name: "en0", MTU: 1500, Addr: netip.MustParseAddr(s)})
		}
		for _, s := range []string{"100.101.102.103", "fd7a:115c:a1e0::9"} {
			out = append(out, IfaceAddr{Name: "tailscale0", MTU: 1280, Addr: netip.MustParseAddr(s)})
		}
		return out
	}, DefaultRouteAddr: route("")}}
	rec := d.mdnsRecord()
	var got []string
	for _, a := range rec.Addresses {
		got = append(got, a.String())
	}
	want := []string{"192.168.1.20", "10.0.0.4", "172.16.3.3", "100.101.102.103", "fd7a:115c:a1e0::9"}
	// mdns.MaxAddrsPerPeer may cut the list; every address kept must be a wanted one, in order.
	if len(got) == 0 || !slices.Equal(got, want[:min(len(want), len(got))]) {
		t.Fatalf("advertised %v, want the private ones %v", got, want)
	}
	for _, s := range []string{"203.0.113.5", "2001:db8::5", "fd00::5", "100.128.0.1", "169.254.7.7", "fe80::1", "100.64.9.9"} {
		if slices.Contains(got, s) {
			t.Fatalf("advertised %s, which is not a private address on a real adapter or a Tailscale address", s)
		}
	}
	if rec.Version != "" {
		t.Fatalf("the record carries version %q", rec.Version)
	}
}

// A node with no private address sends no mDNS record at all, neither at start nor in answer to a query, nor a
// goodbye at stop; it still browses.
func TestANodeWithoutAPrivateAddressAdvertisesNothing(t *testing.T) {
	asNonWindows(t)
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	bus := mdns.NewMemoryBus()
	observer := bus.Join("observer")
	defer observer.Close()

	st := shortDir(t)
	id := identity(t, st, rs.URL, "a")
	if _, err := mesh.Found(st, id, "a", 1); err != nil {
		t.Fatal(err)
	}
	a := startMDNSNode(t, ctx, rs, st, bus, "node-a", []netip.Addr{netip.MustParseAddr("203.0.113.9")}, "127.0.0.1:0")
	stB := shortDir(t)
	idB := identity(t, stB, rs.URL, "b")
	if _, err := mesh.Found(stB, idB, "b", 1); err != nil {
		t.Fatal(err)
	}
	b := startMDNSNode(t, ctx, rs, stB, bus, "node-b", []netip.Addr{netip.MustParseAddr("192.168.9.9")}, "127.0.0.1:0")

	// The observer asks for every Pen node; b answers, a stays silent.
	q, err := mdns.BuildQuery("")
	if err != nil {
		t.Fatal(err)
	}
	if _, err := observer.WriteTo(q, nil); err != nil {
		t.Fatal(err)
	}
	sawB := false
	buf := make([]byte, 4096)
	for deadline := time.Now().Add(2 * time.Second); time.Now().Before(deadline); {
		_ = observer.SetReadDeadline(time.Now().Add(100 * time.Millisecond))
		n, _, err := observer.ReadFrom(buf)
		if err != nil {
			if ne, ok := err.(net.Error); ok && ne.Timeout() && sawB {
				break
			}
			continue
		}
		recs, err := mdns.ParseResponse(buf[:n], mdns.ServiceType, time.Now())
		if err != nil {
			continue
		}
		for _, rec := range recs {
			if rec.NodeID == a.d.NodeID() || rec.Instance == a.d.NodeID() {
				t.Fatalf("a node with only a public address advertised %+v", rec)
			}
			if rec.NodeID == b.d.NodeID() {
				sawB = true
			}
		}
	}
	if !sawB {
		t.Fatal("the node on a private network never answered: the observer heard nothing at all")
	}
}

// The mDNS record follows the machine's interface addresses on every browse cycle, without any change to the signed
// addrs record: a node that started with no private address starts advertising when it gets one, and a move to
// another LAN advertises the new address.
func TestTheMDNSRecordFollowsTheNetwork(t *testing.T) {
	asNonWindows(t)
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	bus := mdns.NewMemoryBus()
	observer := bus.Join("observer")
	defer observer.Close()
	var current atomic.Pointer[netip.Addr]
	set := func(s string) { a := netip.MustParseAddr(s); current.Store(&a) }
	set("203.0.113.9")

	st := shortDir(t)
	id := identity(t, st, rs.URL, "a")
	if _, err := mesh.Found(st, id, "a", 1); err != nil {
		t.Fatal(err)
	}
	a := startWith(t, ctx, rs, st, func(o *Options) {
		o.MDNSDisabled = false
		o.MDNSBrowseEvery = 50 * time.Millisecond
		o.MDNSBrowseWindow = 20 * time.Millisecond
		o.MDNSTransport = func() (mdns.Transport, net.Addr, error) { return bus.Join("node-a"), nil, nil }
		o.DirectListen = "127.0.0.1:0"
		o.InterfaceAddrs = func() []IfaceAddr { return []IfaceAddr{{Name: "en0", MTU: 1500, Addr: *current.Load()}} }
	})
	// seen is the newest address the observer heard a's live record with, waiting at most 5 s for want.
	seen := func(want string) string {
		buf := make([]byte, 4096)
		last := ""
		for deadline := time.Now().Add(5 * time.Second); time.Now().Before(deadline); {
			_ = observer.SetReadDeadline(time.Now().Add(100 * time.Millisecond))
			n, _, err := observer.ReadFrom(buf)
			if err != nil {
				continue
			}
			recs, err := mdns.ParseResponse(buf[:n], mdns.ServiceType, time.Now())
			if err != nil {
				continue
			}
			for _, rec := range recs {
				if rec.NodeID == a.d.NodeID() && rec.TTL > 0 && len(rec.Addresses) > 0 {
					last = rec.Addresses[0].String()
					if last == want {
						return last
					}
				}
			}
		}
		return last
	}
	set("192.168.20.5")
	if got := seen("192.168.20.5"); got != "192.168.20.5" {
		t.Fatalf("after joining a LAN the node advertised %q, want 192.168.20.5", got)
	}
	set("10.4.4.4")
	if got := seen("10.4.4.4"); got != "10.4.4.4" {
		t.Fatalf("after moving to another LAN the node advertised %q, want 10.4.4.4", got)
	}
	// Leaving every private network withdraws the record with a goodbye (TTL 0).
	set("203.0.113.9")
	buf := make([]byte, 4096)
	for deadline := time.Now().Add(5 * time.Second); ; {
		if time.Now().After(deadline) {
			t.Fatal("the node never withdrew its record after losing its last private address")
		}
		_ = observer.SetReadDeadline(time.Now().Add(100 * time.Millisecond))
		n, _, err := observer.ReadFrom(buf)
		if err != nil {
			continue
		}
		recs, err := mdns.ParseResponse(buf[:n], mdns.ServiceType, time.Now())
		if err != nil {
			continue
		}
		if slices.ContainsFunc(recs, func(r mdns.Record) bool { return r.NodeID == a.d.NodeID() && r.TTL == 0 }) {
			break
		}
	}
}
