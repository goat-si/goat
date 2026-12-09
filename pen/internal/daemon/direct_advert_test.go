package daemon

import (
	"context"
	"net/netip"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/relaytest"
)

// The signed addrs record follows the settled set of Tailscale addresses, never what the interfaces show at the
// moment of a check (TS-1 hardening): a check that runs while Tailscale reconnects (the wake kick, the hourly pass)
// must not sign a withdrawal the watcher would never undo. Every step is driven by hand on a fake clock.

func tsIfaces(v4s ...string) *[]IfaceAddr {
	var l []IfaceAddr
	for _, s := range v4s {
		l = append(l, IfaceAddr{Name: "tailscale0", MTU: 1280, Addr: netip.MustParseAddr(s)})
	}
	return &l
}

func publishedAddrs(n *node) (string, uint64) {
	m := n.d.view().Members[n.d.selfKey()]
	return strings.Join(m.Addrs, ","), m.AddrsN
}

// settledNow applies the Tailscale addresses the interfaces show now, as the tailnet watcher does once a change stayed
// for the settle time (tests of the addrs bookkeeping, which change interfaces only to change the list).
func settledNow(n *node) { n.d.settleTailnet(tailnetBindIPs(n.d.interfaceAddrs())) }

// settleAndCheck runs the watcher step and then one synchronous addrs check, so the record reflects the step without
// waiting for the kicked worker.
func settleAndCheck(ctx context.Context, n *node, w *tailnetWatch) {
	n.d.tailnetStep(ctx, w)
	n.d.checkAddrs(ctx)
}

func advertFounder(t *testing.T, mode string, first *[]IfaceAddr) (context.Context, *node, *atomic.Pointer[[]IfaceAddr], *clock) {
	t.Helper()
	ctx, cancel := context.WithCancel(context.Background())
	t.Cleanup(cancel)
	rs := relaytest.New()
	t.Cleanup(rs.Close)
	var ifaces atomic.Pointer[[]IfaceAddr]
	ifaces.Store(first)
	clk := &clock{}
	clk.ms.Store(time.Now().UnixMilli())
	a, _, _ := tailnetFounder(t, ctx, rs, &ifaces, clk)
	directSetMode(t, ctx, a, mode)
	a.d.checkAddrs(ctx)
	return ctx, a, &ifaces, clk
}

// Tailnet mode: the interface drops out for a moment and an addrs check runs meanwhile. The listener still serves the
// address, so the record keeps it; before the fix the check signed an empty record that stayed until the hourly pass.
func TestTailnetCheckDuringFlapKeepsTheSignedRecord(t *testing.T) {
	ctx, a, ifaces, clk := advertFounder(t, DirectModeTailnet, tsIfaces("100.101.1.2"))
	want := "100.101.1.2:47021"
	got, n := publishedAddrs(a)
	if got != want {
		t.Fatalf("published %q, want %q", got, want)
	}
	ifaces.Store(tsIfaces())
	a.d.checkAddrs(ctx) // the wake kick, while Tailscale reconnects
	if got, n2 := publishedAddrs(a); got != want || n2 != n {
		t.Fatalf("a check during the flap signed %q (#%d -> #%d), want %q unchanged", got, n, n2, want)
	}
	ifaces.Store(tsIfaces("100.101.1.2"))
	var w tailnetWatch
	clk.advance(time.Minute)
	settleAndCheck(ctx, a, &w)
	if got, n2 := publishedAddrs(a); got != want || n2 != n {
		t.Fatalf("after the flap: %q #%d, want %q #%d", got, n2, want, n)
	}
}

// Lan mode: the wildcard listener serves every address, so before the fix the Tailscale addresses in the record
// followed the interfaces at each check with no settle at all. Now a flap changes nothing, and a lasting change is
// signed once, after the settle time.
func TestLANTailscaleAddressesInTheRecordAreDebounced(t *testing.T) {
	ctx, a, ifaces, clk := advertFounder(t, DirectModeLAN, tsIfaces("100.101.1.2"))
	want := "100.101.1.2:47021,127.0.0.1:47021"
	got, n := publishedAddrs(a)
	if got != want {
		t.Fatalf("published %q, want %q", got, want)
	}
	var w tailnetWatch
	// A flap: the address moves and comes back within the settle time, with checks in between.
	ifaces.Store(tsIfaces("100.101.9.9"))
	settleAndCheck(ctx, a, &w)
	clk.advance(5 * time.Second)
	settleAndCheck(ctx, a, &w)
	ifaces.Store(tsIfaces("100.101.1.2"))
	clk.advance(5 * time.Second)
	settleAndCheck(ctx, a, &w)
	if got, n2 := publishedAddrs(a); got != want || n2 != n {
		t.Fatalf("a flap in lan mode signed %q (#%d -> #%d), want %q unchanged", got, n, n2, want)
	}
	// A lasting change: signed once the settle time (10 s in tailnetFounder) has passed.
	ifaces.Store(tsIfaces("100.101.9.9"))
	settleAndCheck(ctx, a, &w)
	clk.advance(9 * time.Second)
	settleAndCheck(ctx, a, &w)
	if got, _ := publishedAddrs(a); got != want {
		t.Fatalf("signed %q before the settle time", got)
	}
	clk.advance(2 * time.Second)
	settleAndCheck(ctx, a, &w)
	if got, n2 := publishedAddrs(a); got != "100.101.9.9:47021,127.0.0.1:47021" || n2 != n+1 {
		t.Fatalf("after the settle time: %q #%d, want the new address signed once (#%d)", got, n2, n+1)
	}
}

// A run of lasting changes in a short time is a storm: each one doubles the settle time (up to maxDirectSettle), so a
// flapping interface cannot push the lineage's name and host-key records out with addrs records. A calm spell (the
// interfaces matched the applied set for at least directQuiet and the hold) starts the settle time afresh.
func TestTailnetAdvertisementStormBacksOff(t *testing.T) {
	ctx, a, ifaces, clk := advertFounder(t, DirectModeTailnet, tsIfaces("100.101.1.1"))
	var w tailnetWatch
	change := func(v4 string, wait time.Duration) {
		t.Helper()
		ifaces.Store(tsIfaces(v4))
		settleAndCheck(ctx, a, &w)
		clk.advance(wait - time.Second)
		settleAndCheck(ctx, a, &w)
		if got, _ := publishedAddrs(a); got == v4+":47021" {
			t.Fatalf("%s signed before %v", v4, wait)
		}
		clk.advance(time.Second)
		settleAndCheck(ctx, a, &w)
		if got, _ := publishedAddrs(a); got != v4+":47021" {
			t.Fatalf("%s not signed after %v: %q", v4, wait, got)
		}
	}
	change("100.101.1.2", 10*time.Second) // the base settle time
	change("100.101.1.3", 20*time.Second) // a second change soon after: twice
	change("100.101.1.4", 40*time.Second) // and again
	// Calm: the interfaces keep matching the applied set for directQuiet (longer than the 80 s hold).
	settleAndCheck(ctx, a, &w)
	clk.advance(directQuiet)
	settleAndCheck(ctx, a, &w)
	change("100.101.1.5", 10*time.Second) // after a quiet spell: the base again
}

// A sustained flap (the Tailscale address alternates every 3 minutes for a day) signs only a handful of records: the
// hold soon outgrows the flap period, and with no calm spell as long as the hold it never starts afresh. Before, the
// 5-minute cap and a reset after 10 minutes without an applied change signed records all day, past the 144 places of
// the lineage's share (ADR-0026).
func TestTailnetSustainedFlapSignsABoundedNumberOfRecords(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	var ifaces atomic.Pointer[[]IfaceAddr]
	ifaces.Store(tsIfaces("100.101.1.1"))
	clk := &clock{}
	clk.ms.Store(time.Now().UnixMilli())
	a, fl, _ := tailnetFounder(t, ctx, rs, &ifaces, clk)
	directSetMode(t, ctx, a, DirectModeTailnet)
	fl.taken()
	var w tailnetWatch
	const tick, half = 5 * time.Second, 3 * time.Minute
	applied := 0
	for elapsed := time.Duration(0); elapsed < 24*time.Hour; elapsed += tick {
		if (elapsed/half)%2 == 0 {
			ifaces.Store(tsIfaces("100.101.1.1"))
		} else {
			ifaces.Store(tsIfaces("100.101.1.2"))
		}
		a.d.tailnetStep(ctx, &w)
		applied += len(fl.taken())
		clk.advance(tick)
	}
	if applied > 8 {
		t.Fatalf("a day of flapping every %v applied %d changes, want at most 8", half, applied)
	}
}

// The watcher applies the set that settled, never a second interface read taken when it applies: the listeners
// follow what stayed unchanged for the settle time.
func TestTailnetStepAppliesTheSettledSnapshot(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	settled, late := *tsIfaces("100.101.1.2"), *tsIfaces("100.101.7.7")
	current := *tsIfaces("100.101.1.1")
	var mu sync.Mutex
	lateAfter := -1 // reads left before the table turns to late; -1: never
	read := func() []IfaceAddr {
		mu.Lock()
		defer mu.Unlock()
		if lateAfter == 0 {
			return late
		}
		if lateAfter > 0 {
			lateAfter--
		}
		return current
	}
	clk := &clock{}
	clk.ms.Store(time.Now().UnixMilli())
	a, fl, _ := tailnetFounderFn(t, ctx, rs, read, clk)
	directSetMode(t, ctx, a, DirectModeTailnet)
	fl.taken()
	var w tailnetWatch
	mu.Lock()
	current = settled
	mu.Unlock()
	a.d.tailnetStep(ctx, &w) // arms on the settled set
	clk.advance(11 * time.Second)
	mu.Lock()
	lateAfter = 1 // this step's first read sees the settled set; any later read sees another one
	mu.Unlock()
	a.d.tailnetStep(ctx, &w)
	if binds := fl.taken(); len(binds) != 1 || binds[0] != "100.101.1.2:47021" {
		t.Fatalf("applied %v, want the settled 100.101.1.2:47021", binds)
	}
}

// Tailscale's ranges alone never make an address a Tailscale one: an address in fd7a:115c:a1e0::/48 or 100.64.0.0/10
// on another VPN, a WSL or Hyper-V adapter or an ordinary NIC is neither bound nor advertised (fail closed, as the LAN
// filter already treats those interfaces).
func TestTailnetBindIPsRequireATailscaleInterfaceForBothFamilies(t *testing.T) {
	a := netip.MustParseAddr
	ifaces := []IfaceAddr{
		{Name: "tailscale0", MTU: 1280, Addr: a("fd7a:115c:a1e0::2")},
		{Name: "wg0", MTU: 1420, Addr: a("fd7a:115c:a1e0::10")},
		{Name: "zt5u4abc", MTU: 2800, Addr: a("fd7a:115c:a1e0::11")},
		{Name: "vEthernet (WSL)", MTU: 1500, Addr: a("fd7a:115c:a1e0::12")},
		{Name: "eth1", MTU: 1500, Addr: a("fd7a:115c:a1e0::13")},
		{Name: "eth1", MTU: 1500, Addr: a("100.70.0.13")},
		{Name: "nordlynx", MTU: 1420, Addr: a("100.80.0.2")},
	}
	got := tailnetBindIPs(ifaces)
	if len(got) != 1 || got[0] != a("fd7a:115c:a1e0::2") {
		t.Fatalf("tailnet binds %v, want only tailscale0's fd7a:115c:a1e0::2", got)
	}
}
