package daemon

import (
	"context"
	"errors"
	"net"
	"net/netip"
	"runtime"
	"slices"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/mdns"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
	"github.com/goat-si/goat/apps/pen/internal/state"
)

func waitForCondition(t *testing.T, timeout time.Duration, desc string, cond func() bool) {
	t.Helper()
	deadline := time.Now().Add(timeout)
	for time.Now().Before(deadline) {
		if cond() {
			return
		}
		time.Sleep(15 * time.Millisecond)
	}
	t.Fatalf("timed out after %v waiting for %s", timeout, desc)
}

func startMDNSNode(t *testing.T, ctx context.Context, rs *relaytest.Server, st *state.Store, bus *mdns.MemoryBus, label string, addrs []netip.Addr, directListen string) *node {
	t.Helper()
	return startWith(t, ctx, rs, st, func(o *Options) {
		o.MDNSDisabled = false
		o.MDNSBrowseEvery = 200 * time.Millisecond
		o.MDNSBrowseWindow = 80 * time.Millisecond
		o.MDNSTransport = func() (mdns.Transport, net.Addr, error) {
			return bus.Join(label), nil, nil
		}
		o.DirectListen = directListen
		o.InterfaceAddrs = func() []IfaceAddr {
			out := make([]IfaceAddr, 0, len(addrs))
			for _, ip := range addrs {
				out = append(out, IfaceAddr{Name: "en0", MTU: 1500, Addr: ip})
			}
			return out
		}
	})
}

func TestDaemonMDNSDiscoveryMeshFilterAndDirectCandidates(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()

	bus := mdns.NewMemoryBus()

	// Node A founds mesh-1 and advertises valid LAN IP plus invalid loopback/metadata IPs
	// (the daemon must filter out loopback and metadata before advertising).
	stA := shortDir(t)
	idA := identity(t, stA, rs.URL, "a")
	if _, err := mesh.Found(stA, idA, "a", 1); err != nil {
		t.Fatal(err)
	}
	a := startMDNSNode(t, ctx, rs, stA, bus, "node-a", []netip.Addr{
		netip.MustParseAddr("192.168.50.10"),
		netip.MustParseAddr("127.0.0.1"),
		netip.MustParseAddr("169.254.169.254"),
		netip.MustParseAddr("fe80::1"),
	}, "127.0.0.1:0")

	// Node B joins mesh-1 and runs on the same mDNS bus.
	tok := a.invite(t, time.Minute)
	stB := shortDir(t)
	idB := identity(t, stB, tok.Relays[0], "b")
	sB, err := Join(ctx, stB, idB, tok, "b")
	if err != nil {
		t.Fatal(err)
	}
	if err := sB.Save(); err != nil {
		t.Fatal(err)
	}
	b := startMDNSNode(t, ctx, rs, stB, bus, "node-b", []netip.Addr{
		netip.MustParseAddr("192.168.50.11"),
	}, "127.0.0.1:0")

	// Node C founds a DIFFERENT mesh on the same mDNS bus and must be excluded by mesh filter.
	stC := shortDir(t)
	idC := identity(t, stC, rs.URL, "c")
	if _, err := mesh.Found(stC, idC, "c", 1); err != nil {
		t.Fatal(err)
	}
	c := startMDNSNode(t, ctx, rs, stC, bus, "node-c", []netip.Addr{
		netip.MustParseAddr("192.168.50.12"),
	}, "127.0.0.1:0")

	// A discovers B (excluding self A and foreign-mesh C).
	waitForCondition(t, 2*time.Second, "node A to discover node B via mDNS", func() bool {
		peers := a.d.MDNSPeers()
		return len(peers) == 1 && peers[0].NodeID == b.d.NodeID()
	})
	// B discovers A (excluding self B and foreign-mesh C).
	waitForCondition(t, 2*time.Second, "node B to discover node A via mDNS", func() bool {
		peers := b.d.MDNSPeers()
		return len(peers) == 1 && peers[0].NodeID == a.d.NodeID()
	})

	peersOnB := b.d.MDNSPeers()
	if len(peersOnB) != 1 || peersOnB[0].NodeID != a.d.NodeID() {
		t.Fatalf("expected only node A on B, got %+v", peersOnB)
	}
	if len(peersOnB[0].Addresses) != 2 ||
		!slices.Contains(peersOnB[0].Addresses, netip.MustParseAddr("192.168.50.10")) ||
		!slices.Contains(peersOnB[0].Addresses, netip.MustParseAddr("fe80::1")) {
		t.Fatalf("expected valid LAN/link-local addresses [192.168.50.10 fe80::1] for A (no loopback/metadata), got %v", peersOnB[0].Addresses)
	}

	// Verify directURLsForMember includes A's dialable LAN endpoint and excludes loopback, metadata, and link-local.
	aPort := netip.MustParseAddrPort(a.d.DirectAddr()).Port()
	wantURL := "ws://" + netip.AddrPortFrom(netip.MustParseAddr("192.168.50.10"), aPort).String()
	memberA := memberNamed(t, b, "a")
	urls := b.d.directURLsForMember(memberA)
	if !slices.Contains(urls, wantURL) {
		t.Fatalf("expected directURLsForMember to include %q, got %v", wantURL, urls)
	}
	for _, u := range urls {
		if u == "ws://"+netip.AddrPortFrom(netip.MustParseAddr("127.0.0.1"), aPort).String() ||
			u == "ws://"+netip.AddrPortFrom(netip.MustParseAddr("169.254.169.254"), aPort).String() ||
			u == "ws://"+netip.AddrPortFrom(netip.MustParseAddr("fe80::1"), aPort).String() {
			t.Fatalf("directURLsForMember leaked unsafe/non-dialable address %q in %v", u, urls)
		}
	}

	// Verify C (different mesh) never sees A or B in MDNSPeers.
	if cPeers := c.d.MDNSPeers(); len(cPeers) != 0 {
		t.Fatalf("expected foreign mesh C to see 0 peers, got %+v", cPeers)
	}
}

func TestDaemonMDNSShutdownBroadcastsGoodbyeAndCleanExit(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()

	bus := mdns.NewMemoryBus()
	observer := bus.Join("observer")
	defer observer.Close()

	baseGoroutines := runtime.NumGoroutine()

	st := shortDir(t)
	id := identity(t, st, rs.URL, "a")
	if _, err := mesh.Found(st, id, "a", 1); err != nil {
		t.Fatal(err)
	}
	a := startMDNSNode(t, ctx, rs, st, bus, "node-a", []netip.Addr{
		netip.MustParseAddr("192.168.50.20"),
	}, "127.0.0.1:0")

	// Confirm observer receives a live startup announcement from node A.
	sawLive := false
	buf := make([]byte, 4096)
	deadline := time.Now().Add(1 * time.Second)
	for !sawLive && time.Now().Before(deadline) {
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
			if rec.NodeID == a.d.NodeID() && rec.TTL > 0 {
				sawLive = true
			}
		}
	}
	if !sawLive {
		t.Fatalf("observer never saw startup mDNS announcement for %s", a.d.NodeID())
	}

	// Stop daemon and verify clean exit + TTL=0 goodbye packet broadcast.
	a.d.Stop()
	select {
	case err := <-a.done:
		if err != nil {
			t.Fatalf("daemon Run returned error: %v", err)
		}
		a.done <- nil
	case <-time.After(3 * time.Second):
		t.Fatal("timed out waiting for daemon shutdown")
	}

	// Verify stopMDNS is idempotent.
	a.d.stopMDNS()
	if peers := a.d.MDNSPeers(); len(peers) != 0 {
		t.Fatalf("expected 0 MDNSPeers after stop, got %+v", peers)
	}

	sawGoodbye := false
	goodbyeDeadline := time.Now().Add(1 * time.Second)
	for !sawGoodbye && time.Now().Before(goodbyeDeadline) {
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
			if rec.NodeID == a.d.NodeID() && rec.TTL == 0 {
				sawGoodbye = true
			}
		}
	}
	if !sawGoodbye {
		t.Fatalf("observer did not receive TTL=0 mDNS goodbye packet on daemon shutdown")
	}

	// Verify mDNS goroutines exited cleanly without leaking.
	waitForCondition(t, 2*time.Second, "goroutines to settle after daemon stop", func() bool {
		return runtime.NumGoroutine() <= baseGoroutines+4
	})
}

func TestDaemonMDNSGracefulDegradationOnTransportError(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()

	st := shortDir(t)
	id := identity(t, st, rs.URL, "a")
	if _, err := mesh.Found(st, id, "a", 1); err != nil {
		t.Fatal(err)
	}

	n := startWith(t, ctx, rs, st, func(o *Options) {
		o.MDNSDisabled = false
		o.MDNSTransport = func() (mdns.Transport, net.Addr, error) {
			return nil, nil, errors.New("multicast socket unavailable")
		}
	})

	if got := names(n.ls(t).Members); got != "a" {
		t.Fatalf("expected daemon to run normally despite mDNS error, got members %q", got)
	}
	if peers := n.d.MDNSPeers(); len(peers) != 0 {
		t.Fatalf("expected empty MDNSPeers on transport error, got %+v", peers)
	}
	if urls := n.d.directURLsForMember(memberNamed(t, n, "a")); len(urls) != 0 {
		t.Fatalf("expected no direct URLs, got %v", urls)
	}
}
