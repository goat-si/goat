package daemon

import (
	"context"
	"net"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
)

// switchableFounder founds a mesh on a node whose listener is off until op direct.set (docs/design/pen-lan-off.md),
// with 127.0.0.1 as its published address so the addrs record follows the listener.
func switchableFounder(t *testing.T, ctx context.Context, rs *relaytest.Server, lan string) *node {
	t.Helper()
	st := shortDir(t)
	id := identity(t, st, rs.URL, "a")
	if _, err := mesh.Found(st, id, "a", 1); err != nil {
		t.Fatal(err)
	}
	return startWith(t, ctx, rs, st, func(o *Options) {
		o.DirectLAN = lan
		o.DirectAddrs = []string{"127.0.0.1"}
		o.InterfaceAddrs = noInterfaces
	})
}

func directSet(t *testing.T, ctx context.Context, n *node, lan bool) DirectSetResult {
	t.Helper()
	res, err := n.d.do(ctx, Request{Op: "direct.set", LAN: lan})
	if err != nil {
		t.Fatal(err)
	}
	return res.(DirectSetResult)
}

// waitPublished waits (bounded) until this node's signed addrs record says want ("" = no address).
func waitPublished(t *testing.T, n *node, want string) {
	t.Helper()
	for deadline := time.Now().Add(5 * time.Second); time.Now().Before(deadline); time.Sleep(20 * time.Millisecond) { // discipline-allow: test-fixed-sleep bounded poll of the signed record under a 5 s deadline, no fake child
		got := strings.Join(n.d.view().Members[n.d.selfKey()].Addrs, ",")
		if got == want {
			return
		}
	}
	t.Fatalf("published addrs %v, want %q", n.d.view().Members[n.d.selfKey()].Addrs, want)
}

// direct.set opens, closes and reopens the listener at once, and the signed addrs record follows each change without
// waiting for the periodic pass.
func TestDirectSetOpensClosesAndReopensTheListenerAndItsAddrs(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a := switchableFounder(t, ctx, rs, "127.0.0.1:0")
	if s := statusOf(t, ctx, a); s.Direct != "off" || a.d.DirectAddr() != "" {
		t.Fatalf("before direct.set: direct %q addr %q, want off and none", s.Direct, a.d.DirectAddr())
	}
	waitPublished(t, a, "")

	on := directSet(t, ctx, a, true)
	addr := a.d.DirectAddr()
	if addr == "" || on.Direct != addr || statusOf(t, ctx, a).Direct != addr {
		t.Fatalf("direct.set lan: reply %+v, addr %q", on, addr)
	}
	_, port, _ := net.SplitHostPort(addr)
	waitPublished(t, a, "127.0.0.1:"+port)

	if off := directSet(t, ctx, a, false); off.Direct != "off" || a.d.DirectAddr() != "" {
		t.Fatalf("direct.set off: reply %+v, addr %q", off, a.d.DirectAddr())
	}
	if c, err := net.DialTimeout("tcp", addr, time.Second); err == nil {
		c.Close()
		t.Fatalf("%s still accepts connections after direct.set off", addr)
	}
	waitPublished(t, a, "")

	again := directSet(t, ctx, a, true)
	if again.Direct == "off" || a.d.DirectAddr() == "" {
		t.Fatalf("reopen: reply %+v", again)
	}
	_, port, _ = net.SplitHostPort(a.d.DirectAddr())
	waitPublished(t, a, "127.0.0.1:"+port)
}

// Closing the listener cuts the live direct sessions on it; the member still reaches the node over the relay.
func TestDirectSetOffCutsLiveDirectSessionsAndTheRelayStillCarries(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a := switchableFounder(t, ctx, rs, "127.0.0.1:0")
	b := joiner(t, ctx, rs, a.invite(t, time.Minute), "b")
	directSet(t, ctx, a, true)
	direct := directURL(a)

	sec, used, err := OpenTCPVia(ctx, []string{direct}, b.id, memberNamed(t, b, "a"), echoServer(t))
	if err != nil || used != direct {
		t.Fatalf("direct session: used %q err %v", used, err)
	}
	ended := make(chan error, 1)
	go func() {
		_, err := sec.Recv(ctx)
		ended <- err
	}()
	directSet(t, ctx, a, false)
	select {
	case err := <-ended:
		if err == nil {
			t.Fatal("the direct session read data after direct.set off, want it closed")
		}
	case <-time.After(10 * time.Second):
		t.Fatal("the direct session stayed open after direct.set off")
	}

	_, used, err = OpenTCPVia(ctx, []string{direct, rs.URL}, b.id, memberNamed(t, b, "a"), echoServer(t))
	if err != nil || used != rs.URL {
		t.Fatalf("after direct.set off: used %q err %v, want the relay", used, err)
	}
}

// A listener that cannot bind is reported as failed with its error, and nothing listens.
func TestDirectSetReportsABindFailure(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	taken, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer taken.Close()
	a := switchableFounder(t, ctx, rs, taken.Addr().String())
	res := directSet(t, ctx, a, true)
	if res.Direct != "failed" || res.DirectError == "" || a.d.DirectAddr() != "" {
		t.Fatalf("bind failure: reply %+v addr %q", res, a.d.DirectAddr())
	}
	if s := statusOf(t, ctx, a); s.Direct != "failed" || s.DirectError == "" {
		t.Fatalf("status after a bind failure: %q %q", s.Direct, s.DirectError)
	}
}

// Concurrent toggles leave one consistent listener, and the last request decides.
func TestDirectSetTogglesConvergeToTheLastRequest(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a := switchableFounder(t, ctx, rs, "127.0.0.1:0")
	var wg sync.WaitGroup
	for i := range 20 {
		wg.Add(1)
		go func() {
			defer wg.Done()
			if _, err := a.d.do(ctx, Request{Op: "direct.set", LAN: i%2 == 0}); err != nil {
				t.Error(err)
			}
		}()
	}
	wg.Wait()
	directSet(t, ctx, a, true)
	addr := a.d.DirectAddr()
	c, err := net.DialTimeout("tcp", addr, time.Second)
	if err != nil {
		t.Fatalf("after the toggles the listener %q does not accept: %v", addr, err)
	}
	c.Close()
	directSet(t, ctx, a, false)
	if a.d.DirectAddr() != "" {
		t.Fatalf("after the last off: addr %q", a.d.DirectAddr())
	}
}

// runHeldAtStartup runs a founder node whose startup stops inside the direct listener's startup (op held) until
// release is closed; entered closes when it gets there.
func runHeldAtStartup(t *testing.T, ctx context.Context, rs *relaytest.Server) (d *Daemon, entered, release chan struct{}) {
	t.Helper()
	st := shortDir(t)
	id := identity(t, st, rs.URL, "a")
	if _, err := mesh.Found(st, id, "a", 1); err != nil {
		t.Fatal(err)
	}
	d, err := New(Options{Store: st, HostKeyGlob: "none", KnownHosts: "none", MDNSDisabled: true, Logf: t.Logf,
		DirectListen: "127.0.0.1:0", InterfaceAddrs: noInterfaces})
	if err != nil {
		t.Fatal(err)
	}
	entered, release = make(chan struct{}), make(chan struct{})
	d.direct.startupHook = func() {
		close(entered)
		<-release
	}
	done := make(chan error, 1)
	go func() { done <- d.Run(ctx) }()
	t.Cleanup(func() { d.Stop(); <-done })
	return d, entered, release
}

// A direct.set that arrives while startup opens the listener waits for it and then applies: off wins over the
// startup listener, and on leaves exactly the one listener startup opened (review r1 P1).
func TestDirectSetDuringStartupAppliesAfterIt(t *testing.T) {
	for _, lan := range []bool{false, true} {
		ctx, cancel := context.WithCancel(context.Background())
		rs := relaytest.New()
		d, entered, release := runHeldAtStartup(t, ctx, rs)
		<-entered
		answered := make(chan DirectSetResult, 1)
		go func() {
			res, err := d.do(ctx, Request{Op: "direct.set", LAN: lan})
			if err != nil {
				t.Error(err)
			}
			r, _ := res.(DirectSetResult)
			answered <- r
		}()
		close(release)
		res := <-answered
		addr := d.DirectAddr()
		switch {
		case !lan && (addr != "" || res.Direct != "off"):
			t.Fatalf("direct.set off during startup: addr %q reply %+v, want off", addr, res)
		case lan && (addr == "" || res.Direct != addr):
			t.Fatalf("direct.set lan during startup: addr %q reply %+v, want the startup listener", addr, res)
		}
		cancel()
		rs.Close()
	}
}

// direct.set is refused before the run starts and once it is stopping, and then takes nothing over.
func TestDirectSetOutsideTheRunIsRefused(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	st := shortDir(t)
	if _, err := mesh.Found(st, identity(t, st, rs.URL, "a"), "a", 1); err != nil {
		t.Fatal(err)
	}
	d, err := New(Options{Store: st, HostKeyGlob: "none", KnownHosts: "none", MDNSDisabled: true, Logf: t.Logf, DirectLAN: "127.0.0.1:0"})
	if err != nil {
		t.Fatal(err)
	}
	if _, err := d.do(ctx, Request{Op: "direct.set", LAN: true}); err == nil || d.directControlled() || d.DirectAddr() != "" {
		t.Fatalf("before Run: err %v controlled %v addr %q", err, d.directControlled(), d.DirectAddr())
	}
	a := switchableFounder(t, ctx, rs, "127.0.0.1:0")
	a.d.Stop()
	runErr := <-a.done
	a.done <- runErr
	if _, err := a.d.do(ctx, Request{Op: "direct.set", LAN: true}); err == nil || a.d.DirectAddr() != "" || mdnsRunning(a.d) {
		t.Fatalf("after Stop: err %v addr %q mdns %v", err, a.d.DirectAddr(), mdnsRunning(a.d))
	}
}

// statusOf is op status as the control socket answers it.
func statusOf(t *testing.T, ctx context.Context, n *node) Status {
	t.Helper()
	res, err := n.d.do(ctx, Request{Op: "status"})
	if err != nil {
		t.Fatal(err)
	}
	return res.(Status)
}
