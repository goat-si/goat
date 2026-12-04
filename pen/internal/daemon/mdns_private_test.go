package daemon

import (
	"context"
	"net"
	"net/netip"
	"slices"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/mdns"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
)

// The mDNS record names only addresses on private networks (RFC 1918, link-local, Tailscale's ranges) and carries
// no version: nothing a LAN observer learns beyond the node id, the direct port and those addresses (and the mesh id
// that LAN discovery between members filters on).
func TestTheMDNSRecordAdvertisesPrivateAddressesOnlyAndNoVersion(t *testing.T) {
	d := &Daemon{nodeID: "aaaaaaaaaaaaaaaaaaaaaaaaaa", opt: Options{InterfaceAddrs: func() []IfaceAddr {
		var out []IfaceAddr
		for _, s := range []string{"192.168.1.20", "10.0.0.4", "172.16.3.3", "169.254.7.7", "fe80::1", "100.101.102.103",
			"fd7a:115c:a1e0::9", "203.0.113.5", "2001:db8::5", "fd00::5", "100.128.0.1"} {
			out = append(out, IfaceAddr{Name: "en0", MTU: 1500, Addr: netip.MustParseAddr(s)})
		}
		return out
	}}}
	rec := d.mdnsRecord()
	var got []string
	for _, a := range rec.Addresses {
		got = append(got, a.String())
	}
	want := []string{"192.168.1.20", "10.0.0.4", "172.16.3.3", "169.254.7.7", "fe80::1", "100.101.102.103", "fd7a:115c:a1e0::9"}
	// mdns.MaxAddrsPerPeer may cut the list; every address kept must be a wanted one, in order.
	if len(got) == 0 || !slices.Equal(got, want[:min(len(want), len(got))]) {
		t.Fatalf("advertised %v, want the private ones %v", got, want)
	}
	for _, s := range []string{"203.0.113.5", "2001:db8::5", "fd00::5", "100.128.0.1"} {
		if slices.Contains(got, s) {
			t.Fatalf("advertised %s, which is not on a private network", s)
		}
	}
	if rec.Version != "" {
		t.Fatalf("the record carries version %q", rec.Version)
	}
}

// A node with no private address sends no mDNS record at all, neither at start nor in answer to a query, nor a
// goodbye at stop; it still browses.
func TestANodeWithoutAPrivateAddressAdvertisesNothing(t *testing.T) {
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
