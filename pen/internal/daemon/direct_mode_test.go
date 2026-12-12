package daemon

import (
	"context"
	"errors"
	"net"
	"net/netip"
	"slices"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/mdns"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
)

// Op direct.set takes mode off, tailnet or lan (v1.16); a request without mode is the v1.12 switch, and one that also
// leaves out lan (an older host's or Go client's payload) means off.
func TestDirectSetModeDecoding(t *testing.T) {
	for _, tc := range []struct {
		req  Request
		want string
	}{
		{Request{Op: "direct.set"}, DirectModeOff},
		{Request{Op: "direct.set", LAN: true}, DirectModeLAN},
		{Request{Op: "direct.set", Mode: "off"}, DirectModeOff},
		{Request{Op: "direct.set", Mode: "tailnet"}, DirectModeTailnet},
		{Request{Op: "direct.set", Mode: "lan"}, DirectModeLAN},
		// mode wins over lan: a host sends lan beside mode only for nodes older than 1.16.
		{Request{Op: "direct.set", Mode: "tailnet", LAN: false}, DirectModeTailnet},
	} {
		got, err := parseDirectMode(tc.req)
		if err != nil || got != tc.want {
			t.Errorf("%+v: mode %q err %v, want %q", tc.req, got, err, tc.want)
		}
	}
	for _, bad := range []string{"wifi", "LAN", "on", " tailnet"} {
		if got, err := parseDirectMode(Request{Op: "direct.set", Mode: bad}); err == nil {
			t.Errorf("mode %q: got %q, want a refusal", bad, got)
		}
	}
}

// tailnetIfaces is a machine with a LAN address, Tailscale on Linux, another VPN's utun in the shared range, and
// virtual bridges that carry Tailscale-looking addresses (Docker, a macOS bridge, a veth pair).
func tailnetIfaces() []IfaceAddr {
	a := netip.MustParseAddr
	return []IfaceAddr{
		{Name: "en0", MTU: 1500, Addr: a("192.168.1.5")},
		{Name: "en0", MTU: 1500, Addr: a("fe80::1%en0")},
		{Name: "tailscale0", MTU: 1280, Addr: a("100.101.1.2")},
		{Name: "tailscale0", MTU: 1280, Addr: a("fd7a:115c:a1e0::2")},
		{Name: "utun9", MTU: 1400, Addr: a("100.70.0.1")},
		{Name: "utun9", MTU: 1400, Addr: a("fd7a:115c:a1e0::77")},
		{Name: "docker0", MTU: 1500, Addr: a("100.64.0.9")},
		{Name: "docker0", MTU: 1500, Addr: a("fd7a:115c:a1e0::9")},
		{Name: "bridge100", MTU: 1500, Addr: a("100.66.0.1")},
		{Name: "veth1a2b", MTU: 1500, Addr: a("fd7a:115c:a1e0::7")},
		{Name: "lo0", MTU: 16384, Addr: a("127.0.0.1")},
	}
}

// A tailnet listener binds only this machine's Tailscale addresses: never a LAN or loopback address, never a
// wildcard, never a bridge, Docker, veth or non-Tailscale utun interface that holds an address in Tailscale's ranges.
func TestTailnetBindIPsAreTailscaleOnlyWithoutVirtualBridges(t *testing.T) {
	got := tailnetBindIPs(tailnetIfaces())
	want := []netip.Addr{netip.MustParseAddr("100.101.1.2"), netip.MustParseAddr("fd7a:115c:a1e0::2")}
	if !slices.Equal(got, want) {
		t.Fatalf("tailnet binds %v, want %v", got, want)
	}
	mac := []IfaceAddr{
		{Name: "utun4", MTU: 1280, Addr: netip.MustParseAddr("100.99.0.1")},
		{Name: "utun4", MTU: 1280, Addr: netip.MustParseAddr("fd7a:115c:a1e0::3")},
	}
	if got := tailnetBindIPs(mac); len(got) != 2 {
		t.Fatalf("macOS Tailscale utun: binds %v, want both addresses", got)
	}
	if got := tailnetBindIPs(nil); len(got) != 0 {
		t.Fatalf("no interfaces: binds %v", got)
	}
}

// fakeListens binds every requested address on loopback instead (a test machine has no Tailscale interface) and
// reports the address that was asked for, so the daemon sees the listener it would have on that machine.
type fakeListens struct {
	mu    sync.Mutex
	binds []string
}

type reportedListener struct {
	net.Listener
	addr net.Addr
}

func (l reportedListener) Addr() net.Addr { return l.addr }

func (f *fakeListens) listen(addr string) (net.Listener, error) {
	host, port, err := net.SplitHostPort(addr)
	if err != nil {
		return nil, err
	}
	f.mu.Lock()
	f.binds = append(f.binds, addr)
	f.mu.Unlock()
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		return nil, err
	}
	if host == "" {
		host = "::"
	}
	if port == "0" {
		_, port, _ = net.SplitHostPort(ln.Addr().String())
	}
	ap, err := netip.ParseAddrPort(net.JoinHostPort(host, port))
	if err != nil {
		ln.Close()
		return nil, err
	}
	return reportedListener{Listener: ln, addr: net.TCPAddrFromAddrPort(ap)}, nil
}

func (f *fakeListens) taken() []string {
	f.mu.Lock()
	defer f.mu.Unlock()
	out := append([]string{}, f.binds...)
	f.binds = nil
	return out
}

// tailnetFounder is switchableFounder on a macOS or Linux machine (asNonWindows) whose interfaces the test sets, its
// listens faked, mDNS transport opens counted, and the tailnet watcher's ticks left to the test.
func tailnetFounder(t *testing.T, ctx context.Context, rs *relaytest.Server, ifaces *atomic.Pointer[[]IfaceAddr], clk *clock) (*node, *fakeListens, *atomic.Int32) {
	t.Helper()
	return tailnetFounderFn(t, ctx, rs, func() []IfaceAddr { return *ifaces.Load() }, clk)
}

// tailnetFounderFn is tailnetFounder with the interface table read through read.
func tailnetFounderFn(t *testing.T, ctx context.Context, rs *relaytest.Server, read func() []IfaceAddr, clk *clock) (*node, *fakeListens, *atomic.Int32) {
	t.Helper()
	asNonWindows(t)
	st := shortDir(t)
	id := identity(t, st, rs.URL, "a")
	if _, err := mesh.Found(st, id, "a", 1); err != nil {
		t.Fatal(err)
	}
	fl := &fakeListens{}
	var mdnsOpens atomic.Int32
	n := startWith(t, ctx, rs, st, func(o *Options) {
		o.DirectLAN = ":47021"
		o.DirectAddrs = []string{"127.0.0.1"}
		o.InterfaceAddrs = read
		o.ListenTCP = fl.listen
		o.TailnetEvery = time.Hour
		o.DirectSettle = 10 * time.Second
		if clk != nil {
			o.Now = clk.now
		}
		o.MDNSDisabled = false
		o.MDNSTransport = func() (mdns.Transport, net.Addr, error) {
			mdnsOpens.Add(1)
			return nil, nil, errors.New("no multicast in tests")
		}
	})
	return n, fl, &mdnsOpens
}

func directSetMode(t *testing.T, ctx context.Context, n *node, mode string) DirectSetResult {
	t.Helper()
	res, err := n.d.do(ctx, Request{Op: "direct.set", Mode: mode})
	if err != nil {
		t.Fatal(err)
	}
	return res.(DirectSetResult)
}

func wildcard(addr string) bool {
	host, _, err := net.SplitHostPort(addr)
	if err != nil {
		return true
	}
	ip, err := netip.ParseAddr(host)
	return host == "" || err == nil && ip.IsUnspecified()
}

// direct.set tailnet binds one listener per Tailscale address (no wildcard, no LAN address, no mDNS), publishes only
// those addresses, and lan / off move between the modes; the backend listeners and the advertised endpoints are
// separate lists.
func TestDirectSetTailnetBindsOnlyTailscaleAddressesWithoutMDNS(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	var ifaces atomic.Pointer[[]IfaceAddr]
	list := tailnetIfaces()
	ifaces.Store(&list)
	a, fl, mdnsOpens := tailnetFounder(t, ctx, rs, &ifaces, nil)
	if got := fl.taken(); len(got) != 0 {
		t.Fatalf("a node started off listened on %v", got)
	}

	res := directSetMode(t, ctx, a, DirectModeTailnet)
	binds := fl.taken()
	slices.Sort(binds)
	if want := []string{"100.101.1.2:47021", "[fd7a:115c:a1e0::2]:47021"}; !slices.Equal(binds, want) {
		t.Fatalf("tailnet mode bound %v, want %v", binds, want)
	}
	for _, b := range binds {
		if wildcard(b) {
			t.Fatalf("tailnet mode bound the wildcard %q", b)
		}
	}
	if res.DirectMode != DirectModeTailnet || res.Direct == "off" || res.Direct == "failed" {
		t.Fatalf("direct.set tailnet answered %+v", res)
	}
	if n := mdnsOpens.Load(); n != 0 {
		t.Fatalf("tailnet mode opened mDNS %d times", n)
	}
	if s := statusOf(t, ctx, a); s.DirectMode != DirectModeTailnet {
		t.Fatalf("status directMode %q, want tailnet", s.DirectMode)
	}
	backend := a.d.backendListeners()
	if len(backend) != 2 {
		t.Fatalf("backend listeners %v, want the two Tailscale binds", backend)
	}
	// Advertised: the Tailscale addresses the listeners serve, never the configured 127.0.0.1 or the LAN address
	// (no listener serves them).
	want := "100.101.1.2:47021,[fd7a:115c:a1e0::2]:47021"
	if got := strings.Join(a.d.advertisedEndpoints(), ","); got != want {
		t.Fatalf("advertised %q, want %q", got, want)
	}
	if got := strings.Join(a.d.directCandidates(), ","); got != want {
		t.Fatalf("phone candidates %q, want %q", got, want)
	}
	waitPublished(t, a, want)

	// lan: the wildcard listener with mDNS; tailnet's listeners close first.
	lan := directSetMode(t, ctx, a, DirectModeLAN)
	if binds := fl.taken(); len(binds) != 1 || binds[0] != ":47021" {
		t.Fatalf("lan mode bound %v, want :47021", binds)
	}
	if lan.DirectMode != DirectModeLAN || len(a.d.backendListeners()) != 1 {
		t.Fatalf("lan: answer %+v, listeners %v", lan, a.d.backendListeners())
	}
	if mdnsOpens.Load() == 0 {
		t.Fatal("lan mode did not start mDNS")
	}
	// The wildcard listener serves every address: the configured one and the Tailscale ones are advertised.
	waitPublished(t, a, "100.101.1.2:47021,127.0.0.1:47021,[fd7a:115c:a1e0::2]:47021")

	off := directSetMode(t, ctx, a, DirectModeOff)
	if off.Direct != "off" || off.DirectMode != DirectModeOff || len(a.d.backendListeners()) != 0 {
		t.Fatalf("off: answer %+v, listeners %v", off, a.d.backendListeners())
	}
	waitPublished(t, a, "")
}

// The legacy switch still works: lan true is lan mode, and a request without lan or mode turns everything off.
func TestDirectSetWithoutModeIsTheLegacySwitch(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	var ifaces atomic.Pointer[[]IfaceAddr]
	list := tailnetIfaces()
	ifaces.Store(&list)
	a, fl, _ := tailnetFounder(t, ctx, rs, &ifaces, nil)
	directSetMode(t, ctx, a, DirectModeTailnet)
	fl.taken()
	res, err := a.d.do(ctx, Request{Op: "direct.set"})
	if err != nil {
		t.Fatal(err)
	}
	if r := res.(DirectSetResult); r.Direct != "off" || r.DirectMode != DirectModeOff || len(a.d.backendListeners()) != 0 {
		t.Fatalf("legacy payload without lan: %+v, listeners %v", r, a.d.backendListeners())
	}
	if r := directSet(t, ctx, a, true); r.DirectMode != DirectModeLAN {
		t.Fatalf("legacy lan true: %+v", r)
	}
	if binds := fl.taken(); len(binds) != 1 || !wildcard(binds[0]) {
		t.Fatalf("legacy lan bound %v", binds)
	}
}

// A Tailscale address that flaps does not rebind or re-sign the addrs record; one that stays changed for the settle
// time does, once.
func TestTailnetInterfaceFlapsAreDebounced(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	var ifaces atomic.Pointer[[]IfaceAddr]
	ts := func(v4 string) *[]IfaceAddr {
		l := []IfaceAddr{{Name: "tailscale0", MTU: 1280, Addr: netip.MustParseAddr(v4)}}
		return &l
	}
	ifaces.Store(ts("100.101.1.2"))
	clk := &clock{}
	clk.ms.Store(time.Now().UnixMilli())
	a, fl, _ := tailnetFounder(t, ctx, rs, &ifaces, clk)
	directSetMode(t, ctx, a, DirectModeTailnet)
	fl.taken()
	waitPublished(t, a, "100.101.1.2:47021")
	signed := a.d.view().Members[a.d.selfKey()].AddrsN

	var w tailnetWatch
	step := func() { a.d.tailnetStep(ctx, &w) }
	// A flap: the address moves and comes back within the settle time.
	ifaces.Store(ts("100.101.9.9"))
	step()
	clk.advance(5 * time.Second)
	step()
	ifaces.Store(ts("100.101.1.2"))
	clk.advance(5 * time.Second)
	step()
	clk.advance(30 * time.Second)
	step()
	if binds := fl.taken(); len(binds) != 0 {
		t.Fatalf("a flap rebound %v", binds)
	}
	if n := a.d.view().Members[a.d.selfKey()].AddrsN; n != signed {
		t.Fatalf("a flap re-signed the addrs record (%d -> %d)", signed, n)
	}

	// A lasting change: rebinds and re-signs once the settle time has passed.
	ifaces.Store(ts("100.101.9.9"))
	step()
	clk.advance(9 * time.Second)
	step()
	if binds := fl.taken(); len(binds) != 0 {
		t.Fatalf("rebound %v before the settle time", binds)
	}
	clk.advance(2 * time.Second)
	step()
	if binds := fl.taken(); !slices.Equal(binds, []string{"100.101.9.9:47021"}) {
		t.Fatalf("after the settle time bound %v, want 100.101.9.9:47021", binds)
	}
	waitPublished(t, a, "100.101.9.9:47021")
	if got := a.d.backendListeners(); len(got) != 1 || got[0].Addr() != netip.MustParseAddr("100.101.9.9") {
		t.Fatalf("listeners after the change %v", got)
	}
}

// Turning direct connections on from off forgets which members a relay won the last race to, so this node's next
// dials race their direct candidates first; a change between on modes, or to off, forgets nothing.
func TestDirectModeUpgradeForgetsRelayWinners(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	var ifaces atomic.Pointer[[]IfaceAddr]
	list := tailnetIfaces()
	ifaces.Store(&list)
	a, _, _ := tailnetFounder(t, ctx, rs, &ifaces, nil)
	b := joiner(t, ctx, rs, a.invite(t, time.Minute), "b")
	waitMember(t, a, b.d.NodeID())

	var mu sync.Mutex
	var forgot []string
	old := forgetNodeRelayWinner
	forgetNodeRelayWinner = func(id string) {
		mu.Lock()
		forgot = append(forgot, id)
		mu.Unlock()
	}
	t.Cleanup(func() { forgetNodeRelayWinner = old })
	take := func() []string {
		mu.Lock()
		defer mu.Unlock()
		out := forgot
		forgot = nil
		return out
	}

	directSetMode(t, ctx, a, DirectModeTailnet)
	if got := take(); !slices.Equal(got, []string{b.d.NodeID()}) {
		t.Fatalf("off -> tailnet forgot %v, want only member b %s", got, b.d.NodeID())
	}
	directSetMode(t, ctx, a, DirectModeLAN)
	if got := take(); len(got) != 0 {
		t.Fatalf("tailnet -> lan forgot %v", got)
	}
	directSetMode(t, ctx, a, DirectModeOff)
	if got := take(); len(got) != 0 {
		t.Fatalf("lan -> off forgot %v", got)
	}
	directSetMode(t, ctx, a, DirectModeLAN)
	if got := take(); !slices.Equal(got, []string{b.d.NodeID()}) {
		t.Fatalf("off -> lan forgot %v", got)
	}
}

// waitMember waits (bounded) until n's view lists nodeID.
func waitMember(t *testing.T, n *node, nodeID string) {
	t.Helper()
	for deadline := time.Now().Add(5 * time.Second); time.Now().Before(deadline); time.Sleep(20 * time.Millisecond) { // discipline-allow: test-fixed-sleep bounded poll of the view under a 5 s deadline, no fake child
		for _, m := range n.d.view().Members {
			if m.NodeID == nodeID {
				return
			}
		}
	}
	t.Fatalf("%s never appeared in the view", nodeID)
}

// A node started in tailnet mode (GOAT2_PEN_DIRECT=tailnet) binds its Tailscale addresses only and never starts mDNS.
func TestStartupInTailnetModeBindsTailscaleOnlyWithoutMDNS(t *testing.T) {
	asNonWindows(t)
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	st := shortDir(t)
	id := identity(t, st, rs.URL, "a")
	if _, err := mesh.Found(st, id, "a", 1); err != nil {
		t.Fatal(err)
	}
	fl := &fakeListens{}
	var mdnsOpens atomic.Int32
	a := startWith(t, ctx, rs, st, func(o *Options) {
		o.DirectMode = DirectModeTailnet
		o.DirectLAN = ":47021"
		o.InterfaceAddrs = tailnetIfaces
		o.ListenTCP = fl.listen
		o.TailnetEvery = time.Hour
		o.MDNSDisabled = false
		o.MDNSTransport = func() (mdns.Transport, net.Addr, error) {
			mdnsOpens.Add(1)
			return nil, nil, errors.New("no multicast in tests")
		}
	})
	binds := fl.taken()
	slices.Sort(binds)
	if want := []string{"100.101.1.2:47021", "[fd7a:115c:a1e0::2]:47021"}; !slices.Equal(binds, want) {
		t.Fatalf("startup in tailnet mode bound %v, want %v", binds, want)
	}
	if a.d.DirectMode() != DirectModeTailnet || mdnsOpens.Load() != 0 {
		t.Fatalf("mode %q, mDNS opens %d", a.d.DirectMode(), mdnsOpens.Load())
	}
	waitPublished(t, a, "100.101.1.2:47021,[fd7a:115c:a1e0::2]:47021")
}
