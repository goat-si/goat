package daemon

import (
	"context"
	"encoding/json"
	"errors"
	"net"
	"net/http"
	"net/netip"
	"os"
	"slices"
	"strings"
	"sync"
	"sync/atomic"
	"syscall"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
)

// ifa is one mocked interface address.
func ifa(name, addr string, mods ...func(*IfaceAddr)) IfaceAddr {
	a := IfaceAddr{Name: name, MTU: 1500, Addr: netip.MustParseAddr(addr)}
	for _, m := range mods {
		m(&a)
	}
	return a
}

func mtu(n int) func(*IfaceAddr) { return func(a *IfaceAddr) { a.MTU = n } }
func loopback(a *IfaceAddr)      { a.Loopback = true }
func p2p(a *IfaceAddr)           { a.PointToPoint = true }
func noCarrier(a *IfaceAddr)     { a.NoCarrier = true }
func route(s string) func() (netip.Addr, bool) {
	return func() (netip.Addr, bool) {
		if s == "" {
			return netip.Addr{}, false
		}
		return netip.MustParseAddr(s), true
	}
}

// A Windows machine as net.Interfaces lists it (friendly names): Wi-Fi with the default route, an unplugged Ethernet,
// WSL, Hyper-V and Docker vEthernet switches, VMware and VirtualBox host-only adapters, an APIPA address on a dead
// adapter, Bluetooth PAN, a Wi-Fi Direct virtual adapter, OpenVPN's TAP, Tailscale and the loopback pseudo-interface.
func windowsTable() []IfaceAddr {
	return []IfaceAddr{
		ifa("Ethernet", "10.0.0.5", noCarrier),
		ifa("vEthernet (WSL (Hyper-V firewall))", "172.20.48.1"),
		ifa("vEthernet (Default Switch)", "172.29.0.1"),
		ifa("vEthernet (DockerNAT)", "10.0.75.1"),
		ifa("VMware Network Adapter VMnet8", "192.168.150.1"),
		ifa("VirtualBox Host-Only Network", "192.168.56.1"),
		ifa("Ethernet 2", "169.254.10.10"),
		ifa("Bluetooth Network Connection", "169.254.20.20"),
		ifa("Local Area Connection* 10", "192.168.137.1"),
		ifa("OpenVPN TAP-Windows6", "10.8.0.6"),
		ifa("Wi-Fi", "fe80::1c2d:3e4f:5a6b:7c8d"),
		ifa("Wi-Fi", "192.168.1.20"),
		ifa("Tailscale", "100.101.1.2", mtu(1280)),
		ifa("Loopback Pseudo-Interface 1", "127.0.0.1", loopback),
	}
}

// A Linux workstation: Ethernet with the default route, Wi-Fi, Docker with a compose bridge and a veth, libvirt,
// a CNI bridge, WireGuard, an OpenVPN tun, Tailscale, a link-local fallback and loopback.
func linuxTable() []IfaceAddr {
	return []IfaceAddr{
		ifa("lo", "127.0.0.1", loopback),
		ifa("docker0", "172.17.0.1"),
		ifa("br-1a2b3c4d5e6f", "172.18.0.1"),
		ifa("veth9f8e7d6", "169.254.5.5"),
		ifa("virbr0", "192.168.122.1", noCarrier),
		ifa("cni0", "10.244.0.1"),
		ifa("wg0", "10.6.0.2", p2p),
		ifa("tun0", "10.8.0.10", p2p),
		ifa("tailscale0", "100.101.1.3", mtu(1280), p2p),
		ifa("vxlan.calico", "10.244.1.0"),
		ifa("wwan0", "10.170.3.4"),
		ifa("enp3s0", "169.254.77.1"),
		ifa("wlp2s0", "192.168.1.31"),
		ifa("enp3s0", "192.168.1.30"),
	}
}

// A Mac: Wi-Fi en0, a Thunderbolt Ethernet en7 with the default route, a VM bridge, AWDL and LLW, a corporate VPN's
// utun (MTU 1380), Tailscale's utun (MTU 1280), anpi and loopback.
func macTable() []IfaceAddr {
	return []IfaceAddr{
		ifa("lo0", "127.0.0.1", loopback),
		ifa("en0", "192.168.1.40"),
		ifa("en0", "fe80::1%en0"),
		ifa("bridge100", "192.168.64.1"),
		ifa("awdl0", "fe80::2%awdl0"),
		ifa("llw0", "fe80::3%llw0"),
		ifa("anpi0", "169.254.9.9"),
		ifa("vmenet0", "192.168.65.1"),
		ifa("utun3", "10.20.30.40", mtu(1380), p2p),
		ifa("utun4", "100.101.1.4", mtu(1280), p2p),
		ifa("utun4", "fd7a:115c:a1e0::4", mtu(1280), p2p),
		ifa("en7", "10.0.1.50"),
	}
}

// Only Wi-Fi and Ethernet addresses on private networks are LAN candidates, the default route's interface first; every
// virtual, hypervisor, container, VPN, tunnel, link-local, loopback or unplugged address is left out.
func TestLANAddressesKeepOnlyRealWiFiAndEthernetDefaultRouteFirst(t *testing.T) {
	for _, tc := range []struct {
		name  string
		table []IfaceAddr
		route string
		want  []string
	}{
		{"windows", windowsTable(), "192.168.1.20", []string{"192.168.1.20"}},
		{"linux, Ethernet holds the default route", linuxTable(), "192.168.1.30", []string{"192.168.1.30", "192.168.1.31"}},
		{"linux, Wi-Fi holds the default route", linuxTable(), "192.168.1.31", []string{"192.168.1.31", "192.168.1.30"}},
		{"macOS, Thunderbolt Ethernet holds the default route", macTable(), "10.0.1.50", []string{"10.0.1.50", "192.168.1.40"}},
		{"macOS, a VPN holds the default route", macTable(), "10.20.30.40", []string{"192.168.1.40", "10.0.1.50"}},
		{"no default route", macTable(), "", []string{"192.168.1.40", "10.0.1.50"}},
	} {
		t.Run(tc.name, func(t *testing.T) {
			d := &Daemon{opt: Options{DefaultRouteAddr: route(tc.route)}}
			var got []string
			for _, ip := range d.lanAddrs(tc.table) {
				got = append(got, ip.String())
			}
			if !slices.Equal(got, tc.want) {
				t.Fatalf("LAN addresses %v, want %v", got, tc.want)
			}
		})
	}
}

// An unnamed adapter (a localized Windows name, a renamed Linux NIC) still counts, after Wi-Fi and Ethernet by name.
func TestAnUnknownAdapterNameCountsAfterWiFiAndEthernet(t *testing.T) {
	d := &Daemon{opt: Options{DefaultRouteAddr: route("")}}
	table := []IfaceAddr{ifa("Беспроводная сеть", "192.168.7.7"), ifa("eth0", "10.1.1.1")}
	got := d.lanAddrs(table)
	if want := []netip.Addr{netip.MustParseAddr("10.1.1.1"), netip.MustParseAddr("192.168.7.7")}; !slices.Equal(got, want) {
		t.Fatalf("LAN addresses %v, want %v", got, want)
	}
}

// The OS list becomes interface addresses with their flags: a down interface gives none, loopback, point-to-point
// and up-but-not-running interfaces are marked.
func TestCollectIfaceAddrsKeepsTheFlagsAndDropsDownInterfaces(t *testing.T) {
	pfx := netip.MustParsePrefix
	got := collectIfaceAddrs([]sysIface{
		{Name: "lo", MTU: 65536, Flags: net.FlagUp | net.FlagLoopback | net.FlagRunning, Prefixes: []netip.Prefix{pfx("127.0.0.1/8")}},
		{Name: "eth0", MTU: 1500, Flags: net.FlagUp | net.FlagRunning | net.FlagBroadcast, Prefixes: []netip.Prefix{pfx("192.168.1.30/24")}},
		{Name: "eth1", MTU: 1500, Flags: net.FlagUp | net.FlagBroadcast, Prefixes: []netip.Prefix{pfx("10.0.0.5/24")}},
		{Name: "wlan0", MTU: 1500, Flags: net.FlagBroadcast, Prefixes: []netip.Prefix{pfx("192.168.2.2/24")}},
		{Name: "wg0", MTU: 1420, Flags: net.FlagUp | net.FlagRunning | net.FlagPointToPoint, Prefixes: []netip.Prefix{pfx("10.6.0.2/32")}},
	})
	want := []IfaceAddr{
		{Name: "lo", MTU: 65536, Addr: netip.MustParseAddr("127.0.0.1"), Loopback: true},
		{Name: "eth0", MTU: 1500, Addr: netip.MustParseAddr("192.168.1.30")},
		{Name: "eth1", MTU: 1500, Addr: netip.MustParseAddr("10.0.0.5"), NoCarrier: true},
		{Name: "wg0", MTU: 1420, Addr: netip.MustParseAddr("10.6.0.2"), PointToPoint: true},
	}
	if !slices.Equal(got, want) {
		t.Fatalf("collected %+v, want %+v", got, want)
	}
	d := &Daemon{opt: Options{DefaultRouteAddr: route("")}}
	if lan := d.lanAddrs(got); !slices.Equal(lan, []netip.Addr{netip.MustParseAddr("192.168.1.30")}) {
		t.Fatalf("LAN addresses %v, want only eth0's", lan)
	}
}

// The invite and addrs answer: Tailscale addresses as before, the Wi-Fi address with the default route, and nothing
// from WSL, Hyper-V, Docker, VMware, VirtualBox, a VPN, APIPA or an unplugged NIC; an address whose self-probe fails
// is left out too.
func TestDirectCandidatesSkipVirtualAndDeadAdaptersAndUnprobedAddresses(t *testing.T) {
	var mu sync.Mutex
	probed := map[netip.AddrPort]int{}
	failing := netip.MustParseAddrPort("192.168.1.30:47021")
	d := &Daemon{opt: Options{
		InterfaceAddrs:   linuxTable,
		DefaultRouteAddr: route("192.168.1.30"),
		DirectProbe: func(_ context.Context, ap netip.AddrPort) error {
			mu.Lock()
			defer mu.Unlock()
			probed[ap]++
			if ap == failing {
				return errors.New("connection refused")
			}
			return nil
		},
	}}
	d.direct.listeners = []*boundListener{{addr: "[::]:47021"}}
	d.direct.tailnet = tailnetBindIPs(linuxTable()) // what lan mode's open settles (startLANTailnetLocked)
	want := []string{"100.101.1.3:47021", "192.168.1.31:47021"}
	if got := d.directCandidates(); !slices.Equal(got, want) {
		t.Fatalf("candidates %v, want %v", got, want)
	}
	// A second answer within the TTL reuses the verdicts.
	d.directCandidates()
	mu.Lock()
	defer mu.Unlock()
	if probed[failing] != 1 || probed[netip.MustParseAddrPort("192.168.1.31:47021")] != 1 || len(probed) != 2 {
		t.Fatalf("probes %v, want each LAN address probed once", probed)
	}

	d = &Daemon{opt: Options{InterfaceAddrs: windowsTable, DefaultRouteAddr: route("192.168.1.20"),
		DirectProbe: func(context.Context, netip.AddrPort) error { return nil }}}
	d.direct.listeners = []*boundListener{{addr: "0.0.0.0:47021"}}
	d.direct.tailnet = tailnetBindIPs(windowsTable())
	if got, want := d.directCandidates(), []string{"100.101.1.2:47021", "192.168.1.20:47021"}; !slices.Equal(got, want) {
		t.Fatalf("Windows candidates %v, want %v", got, want)
	}
}

// The mDNS record holds the real LAN addresses (default route first) and the Tailscale ones: no virtual adapter, no
// VPN, no link-local, and no address whose self-probe failed.
func TestTheMDNSRecordSkipsVirtualAndDeadAdapters(t *testing.T) {
	d := &Daemon{nodeID: "aaaaaaaaaaaaaaaaaaaaaaaaaa", opt: Options{InterfaceAddrs: macTable, DefaultRouteAddr: route("10.0.1.50")}}
	var got []string
	for _, a := range d.mdnsRecord().Addresses {
		got = append(got, a.String())
	}
	if want := []string{"10.0.1.50", "192.168.1.40", "100.101.1.4", "fd7a:115c:a1e0::4"}; !slices.Equal(got, want) {
		t.Fatalf("mDNS addresses %v, want %v", got, want)
	}
	d.direct.listeners = []*boundListener{{addr: "[::]:47021"}}
	d.lanProbes.m = map[netip.AddrPort]lanProbe{netip.MustParseAddrPort("10.0.1.50:47021"): {err: errors.New("refused"), at: time.Now()}}
	got = nil
	for _, a := range d.mdnsRecord().Addresses {
		got = append(got, a.String())
	}
	if want := []string{"192.168.1.40", "100.101.1.4", "fd7a:115c:a1e0::4"}; !slices.Equal(got, want) {
		t.Fatalf("mDNS addresses after a failed probe %v, want %v", got, want)
	}
}

// A probe still under way when the listener closes (forgetLANProbes) or its caller's context ends never stores its
// verdict: a new listener on the same port is probed afresh instead of being taken for unreachable (A-Gate r1 P1).
func TestAProbeUnderWayWhenTheListenerClosesStoresNothing(t *testing.T) {
	ap := netip.MustParseAddrPort("192.168.1.30:47021")
	started := make(chan struct{}, 1)
	release := make(chan struct{})
	var calls atomic.Int32
	d := &Daemon{opt: Options{DirectProbe: func(ctx context.Context, _ netip.AddrPort) error {
		calls.Add(1)
		started <- struct{}{}
		select {
		case <-release:
		case <-ctx.Done():
		}
		return errors.New("connection reset by peer")
	}}}
	done := make(chan []error, 1)
	go func() { done <- d.probeLAN(context.Background(), []netip.AddrPort{ap}) }()
	select {
	case <-started:
	case <-time.After(10 * time.Second):
		t.Fatal("the probe never started")
	}
	d.forgetLANProbes() // the listener closes while the probe runs
	close(release)
	if errs := <-done; errs[0] == nil {
		t.Fatal("the probe's own answer must still report its failure")
	}
	if d.lanProbeFailed(ap) {
		t.Fatal("a probe of the closed listener stored its failure for the next listener")
	}
	d.probeLAN(context.Background(), []netip.AddrPort{ap})
	<-started
	if n := calls.Load(); n != 2 {
		t.Fatalf("%d probes, want the next answer to probe afresh", n)
	}

	// A cancelled caller (the LAN watcher stopping) stores nothing either.
	d.forgetLANProbes()
	ctx, cancel := context.WithCancel(context.Background())
	cancel()
	d.probeLAN(ctx, []netip.AddrPort{ap})
	<-started
	if d.lanProbeFailed(ap) {
		t.Fatal("a cancelled probe stored its verdict")
	}
}

// The real self-probe asks the listener's /v1/node: this node's own listener passes; another Pen node, another HTTP
// program and a closed port fail.
func TestTheSelfProbeAcceptsOnlyThisNodesOwnListener(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	serve := func(nodeID string) netip.AddrPort {
		ln, err := net.Listen("tcp", "127.0.0.1:0")
		if err != nil {
			t.Fatal(err)
		}
		ds := &relay.DirectServer{NodeID: nodeID, NoisePub: "k", Ctx: ctx, Accept: make(chan relay.Conn), Logf: t.Logf}
		srv := ds.Server()
		go srv.Serve(ds.Listen(ln))
		t.Cleanup(func() { srv.Close() })
		return netip.MustParseAddrPort(ln.Addr().String())
	}
	self := "aaaaaaaaaaaaaaaaaaaaaaaaaa"
	if err := probeNode(ctx, serve(self), self); err != nil {
		t.Fatalf("own listener: %v", err)
	}
	if err := probeNode(ctx, serve("bbbbbbbbbbbbbbbbbbbbbbbbbb"), self); err == nil || !strings.Contains(err.Error(), "another Pen node") {
		t.Fatalf("another node's listener: %v, want refused", err)
	}
	other, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	go http.Serve(other, http.NotFoundHandler())
	defer other.Close()
	if err := probeNode(ctx, netip.MustParseAddrPort(other.Addr().String()), self); err == nil || !strings.Contains(err.Error(), "HTTP 404") {
		t.Fatalf("another program: %v, want refused", err)
	}
	closed, _ := net.Listen("tcp", "127.0.0.1:0")
	ap := netip.MustParseAddrPort(closed.Addr().String())
	closed.Close()
	if err := probeNode(ctx, ap, self); err == nil {
		t.Fatal("a closed port passed the probe")
	}
}

// Listen errors carry a code and say what to do: a port in use, a port Windows reserved (Hyper-V/WSL/Docker excluded
// ranges, WSAEACCES), an address that left the machine.
func TestListenFailuresAreExplainedWithACode(t *testing.T) {
	old := goos
	t.Cleanup(func() { goos = old })
	opErr := func(errno syscall.Errno) error {
		return &net.OpError{Op: "listen", Net: "tcp", Err: os.NewSyscallError("bind", errno)}
	}
	for _, tc := range []struct {
		os, want, says string
		err            error
	}{
		{"linux", DirectErrPortInUse, "already used", opErr(syscall.EADDRINUSE)},
		{"windows", DirectErrPortInUse, "already used", opErr(wsaeaddrinuse)},
		{"windows", DirectErrPortForbidden, "excludedportrange", opErr(wsaeacces)},
		{"linux", DirectErrPortForbidden, "does not allow", opErr(syscall.EACCES)},
		{"darwin", DirectErrAddressUnavailable, "not on this machine", opErr(syscall.EADDRNOTAVAIL)},
		{"linux", DirectErrListenFailed, "boom", errors.New("boom")},
	} {
		goos = tc.os
		msg, code := listenFailure("0.0.0.0:47021", tc.err)
		if code != tc.want || !strings.Contains(msg, tc.says) || !strings.Contains(msg, tc.err.Error()) {
			t.Errorf("%s %v: %q %q, want code %s saying %q", tc.os, tc.err, msg, code, tc.want, tc.says)
		}
	}
}

// lanNode is a founder whose direct.set lan opens a real wildcard listener (on loopback, reported as the wildcard) on a
// macOS or Linux machine (asNonWindows) with the given interfaces, default route and self-probe.
func lanNode(t *testing.T, ctx context.Context, rs *relaytest.Server, ifaces func() []IfaceAddr, probe func(context.Context, netip.AddrPort) error) *node {
	t.Helper()
	asNonWindows(t)
	fl := &fakeListens{}
	return hookedFounder(t, ctx, rs, func(o *Options) {
		o.DirectLAN = ":0"
		o.InterfaceAddrs = ifaces
		o.DefaultRouteAddr = route("")
		o.DirectProbe = probe
		o.ListenTCP = fl.listen
		o.LANCheckEvery = 20 * time.Millisecond
	})
}

func waitStatus(t *testing.T, ctx context.Context, n *node, what string, ok func(Status) bool) Status {
	t.Helper()
	var s Status
	for deadline := time.Now().Add(5 * time.Second); time.Now().Before(deadline); time.Sleep(10 * time.Millisecond) { // discipline-allow: test-fixed-sleep bounded poll of the status op under a 5 s deadline, no fake child
		if s = statusOf(t, ctx, n); ok(s) {
			return s
		}
	}
	t.Fatalf("%s: status %+v", what, s)
	return s
}

// lan mode on a machine with only virtual adapters keeps its listener but says why nothing on the LAN reaches it,
// naming what it skipped; a Wi-Fi address that appears clears it, and leaving lan mode clears it too.
func TestLANModeWithOnlyVirtualAdaptersSaysSoInStatus(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	table := []IfaceAddr{ifa("vEthernet (WSL)", "172.20.48.1"), ifa("docker0", "172.17.0.1"), ifa("Ethernet 2", "169.254.10.10")}
	withWiFi := append(slices.Clone(table), ifa("wlan0", "192.168.1.20"))
	cur := &table
	var mu = make(chan struct{}, 1)
	mu <- struct{}{}
	ifaces := func() []IfaceAddr { <-mu; defer func() { mu <- struct{}{} }(); return *cur }
	a := lanNode(t, ctx, rs, ifaces, func(context.Context, netip.AddrPort) error { return nil })
	res := directSetMode(t, ctx, a, DirectModeLAN)
	if res.Direct == "off" || res.Direct == "failed" {
		t.Fatalf("direct.set lan: %+v, want a listener", res)
	}
	s := waitStatus(t, ctx, a, "the LAN diagnosis", func(s Status) bool { return s.DirectErrorCode == DirectErrLANNoAddress })
	if s.Direct != res.Direct || !strings.Contains(s.DirectError, "vEthernet (WSL) 172.20.48.1 (virtual adapter)") ||
		!strings.Contains(s.DirectError, "Ethernet 2 169.254.10.10 (link-local") {
		t.Fatalf("status %+v, want the listener with a warning naming the skipped adapters", s)
	}
	a.d.mu.Lock()
	var snap Snapshot
	line := a.d.snapshotLineLocked()
	a.d.mu.Unlock()
	if err := json.Unmarshal(line, &snap); err != nil || snap.DirectErrorCode != DirectErrLANNoAddress {
		t.Fatalf("snapshot %s: %v", line, err)
	}

	<-mu
	cur = &withWiFi
	mu <- struct{}{}
	waitStatus(t, ctx, a, "the warning to clear", func(s Status) bool { return s.DirectErrorCode == "" && s.DirectError == "" })

	<-mu
	cur = &table
	mu <- struct{}{}
	waitStatus(t, ctx, a, "the warning to return", func(s Status) bool { return s.DirectErrorCode == DirectErrLANNoAddress })
	if off := directSetMode(t, ctx, a, DirectModeOff); off.DirectErrorCode != "" || off.DirectError != "" {
		t.Fatalf("direct.set off: %+v, want no warning", off)
	}
}

// lan mode whose listener answers on none of its LAN addresses reports lan_unreachable with the address, the reason
// and what to check, and hands out none of them.
func TestLANModeWhoseSelfProbeFailsReportsUnreachable(t *testing.T) {
	old := goos
	goos = "linux"
	t.Cleanup(func() { goos = old })
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a := lanNode(t, ctx, rs, func() []IfaceAddr { return []IfaceAddr{ifa("eth0", "192.168.1.30")} },
		func(context.Context, netip.AddrPort) error { return errors.New("i/o timeout") })
	directSetMode(t, ctx, a, DirectModeLAN)
	s := waitStatus(t, ctx, a, "lan_unreachable", func(s Status) bool { return s.DirectErrorCode == DirectErrLANUnreachable })
	if !strings.Contains(s.DirectError, "192.168.1.30") || !strings.Contains(s.DirectError, "i/o timeout") || !strings.Contains(s.DirectError, "firewall") {
		t.Fatalf("status %+v", s)
	}
	for _, c := range a.d.directCandidates() {
		if strings.HasPrefix(c, "192.168.1.30:") {
			t.Fatalf("candidates %v hand out the address whose probe failed", a.d.directCandidates())
		}
	}
}

// Windows answers lan with a code beside its relay-only text, from direct.set and from startup alike.
func TestWindowsLANRefusalCarriesItsCode(t *testing.T) {
	old := goos
	goos = "windows"
	t.Cleanup(func() { goos = old })
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a := hookedFounder(t, ctx, rs, func(o *Options) {
		o.DirectLAN = ":47021"
		o.InterfaceAddrs = windowsTable
	})
	if res := directSetMode(t, ctx, a, DirectModeLAN); res.Direct != "failed" || res.DirectError != errRelayOnly || res.DirectErrorCode != DirectErrWindowsRelayOnly {
		t.Fatalf("direct.set lan on Windows: %+v", res)
	}
	b := hookedFounder(t, ctx, rs, func(o *Options) {
		o.DirectListen = ":47021"
		o.InterfaceAddrs = windowsTable
	})
	if s := statusOf(t, ctx, b); s.Direct != "failed" || s.DirectErrorCode != DirectErrWindowsRelayOnly || b.d.DirectAddr() != "" {
		t.Fatalf("Windows started with lan: %+v", s)
	}
}

// A listener that cannot bind reports the code in direct.set's answer and in status.
func TestABindFailureCarriesItsCode(t *testing.T) {
	asNonWindows(t)
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a := hookedFounder(t, ctx, rs, func(o *Options) {
		o.DirectLAN = ":47021"
		o.InterfaceAddrs = noInterfaces
		o.ListenTCP = func(string) (net.Listener, error) {
			return nil, &net.OpError{Op: "listen", Net: "tcp", Err: os.NewSyscallError("bind", syscall.EADDRINUSE)}
		}
	})
	res := directSetMode(t, ctx, a, DirectModeLAN)
	if res.Direct != "failed" || res.DirectErrorCode != DirectErrPortInUse || !strings.Contains(res.DirectError, "port 47021 is already used") {
		t.Fatalf("direct.set lan: %+v", res)
	}
	if s := statusOf(t, ctx, a); s.DirectErrorCode != DirectErrPortInUse {
		t.Fatalf("status %+v", s)
	}
}
