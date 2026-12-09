package daemon

import (
	"context"
	"errors"
	"fmt"
	"net"
	"net/http"
	"net/netip"
	"runtime"
	"slices"
	"strings"
	"sync"
	"sync/atomic"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/pathrace"
	"github.com/goat-si/goat/apps/pen/internal/relay"
)

// The direct listener's modes (op direct.set "mode", contract "Direct listener", v1.16): off runs no listener (relay
// only), tailnet listens on this machine's Tailscale addresses only (no wildcard bind, no LAN discovery), and lan runs
// the wildcard listener with LAN discovery, which also serves the Tailscale addresses.
const (
	DirectModeOff     = "off"
	DirectModeTailnet = "tailnet"
	DirectModeLAN     = "lan"
)

// parseDirectMode reads op direct.set: its mode when it names one, else the v1.12 switch lan, where a request without
// lan (an older host's payload) means off.
func parseDirectMode(req Request) (string, error) {
	switch req.Mode {
	case "":
		if req.LAN {
			return DirectModeLAN, nil
		}
		return DirectModeOff, nil
	case DirectModeOff, DirectModeTailnet, DirectModeLAN:
		return req.Mode, nil
	}
	return "", fmt.Errorf("direct.set: unknown mode %q (off, tailnet or lan)", req.Mode)
}

// boundListener is one backend listener: the socket the node accepts direct sessions on. A tailnet node runs one per
// Tailscale address, a lan node one wildcard listener.
type boundListener struct {
	// addr is the address it serves on (the listener's own address).
	addr string
	// stop ends it (its HTTP server and every upgraded socket); done closes once they are gone.
	stop context.CancelFunc
	done chan struct{}
}

// directState is the node's direct listeners and their mode. Each listener's goroutines remove only that listener, so
// one that was closed can never clear the state of one that replaced it.
type directState struct {
	mu sync.Mutex
	// listeners are the backend listeners that run now, in the order they opened.
	listeners []*boundListener
	// mode is the mode in force: DirectModeOff, DirectModeTailnet or DirectModeLAN.
	mode string
	// failed is the last open's error while no listener runs.
	failed string
	// failedCode is failed's code (directErrorCode, lanaddrs.go), "" when none applies.
	failedCode string
	// lan is lan mode's diagnosis of its LAN addresses while its wildcard listener runs (diagnoseLAN); lanStop ends
	// its watcher, and lanGen counts its starts and stops so a step of an ended watcher changes nothing.
	lan     lanIssue
	lanStop context.CancelFunc
	lanGen  uint64
	// runCtx is the daemon run's context, kept so direct.set can open a listener after startup.
	runCtx context.Context
	// controlled is set by the first direct.set: from then on mDNS follows the listener (docs/design/pen-lan-off.md).
	controlled bool
	// stopping is set under op when the run ends: no direct.set opens, starts mDNS or spawns after it.
	stopping bool
	// tailnetStop ends the tailnet watcher while tailnet mode is in force.
	tailnetStop context.CancelFunc
	// budget limits the changes the tailnet watcher applies (advertBudget); op guards it.
	budget advertBudget
	// tailnet is the settled set of Tailscale addresses the signed addrs record follows (advertisedEndpoints): set when
	// a mode takes effect and when the tailnet watcher applies a change that stayed for the settle time, never from a
	// passing interface read, so a check that runs mid-flap (the wake kick, the hourly pass) signs nothing new.
	tailnet []netip.Addr
	// serve is the tailscale serve route in front of the loopback backend (tailnet mode on Windows, serve.go), front
	// the Tailscale addresses it covers, and serveChecked when Tailscale's serve config was last read for it (or a
	// route was last refused).
	serve        *serveRoute
	front        []netip.Addr
	serveChecked time.Time
	// op serializes startup, opens, closes and the run's end.
	op sync.Mutex
	// addrsQueued is set while the addrs worker runs; addrsDirty asks it for another pass (kickAddrsLocked).
	addrsQueued atomic.Bool
	addrsDirty  atomic.Bool
	// startupHook, when set, runs inside startup with op held (tests).
	startupHook func()
}

// failLocked records why no listener runs, with its code; d.direct.mu is held.
func (s *directState) failLocked(msg, code string) {
	s.failed, s.failedCode = msg, code
}

// goos is runtime.GOOS; tests set it to check the Windows rule.
var goos = runtime.GOOS

// forgetNodeRelayWinner is pathrace.ForgetNodeRelayWinner; tests record the calls.
var forgetNodeRelayWinner = pathrace.ForgetNodeRelayWinner

// errRelayOnly answers a direct.set lan on Windows (owner decision 2026-12-07, docs/design/pen-lan-off.md rule 3).
const errRelayOnly = "connections on this network are off on Windows; this machine uses its relays"

// errNoTailnet answers a tailnet mode with no Tailscale address to listen on (Tailscale down or not installed); the
// tailnet watcher opens the listeners once one appears.
const errNoTailnet = "no Tailscale address on this machine; this machine uses its relays until one appears"

// Defaults for the tailnet watcher: how often it reads the interfaces, and how long a changed set of Tailscale
// addresses must stay unchanged before the listeners follow it and the addrs record is signed again.
const (
	defaultTailnetEvery = 5 * time.Second
	defaultDirectSettle = 15 * time.Second
)

// The advertisement budget (advertBudget): a settled change the tailnet watcher applies (listeners and addrs record
// together) spends one of advertBurst tokens, and one token comes back every advertRefill, whatever the flap period.
// A lineage keeps 144 ordinary records for good (ADR-0026 shares keep them by hash, not by age, and nothing prunes a
// superseded addrs record), so interface changes must sign at a bounded rate: at most advertBurst plus one per
// advertRefill (12 a day). A lasting change waits at most advertRefill for its token. Withdrawing every address when
// Tailscale disappears costs none, so dead addresses never stay advertised for want of a token; it can only follow an
// addition that paid, so it at most doubles the rate. Mode changes (direct.set, startup) are the person's and spend
// none. The budget lives with the daemon, so a mode switch or a restarted watcher does not refill it.
const (
	advertBurst  = 4
	advertRefill = 2 * time.Hour
)

// advertBudget is the token bucket above; zero means full and not started. d.direct.op guards it.
type advertBudget struct {
	started bool
	tokens  int
	at      time.Time
}

// take spends a token at now when one is left, refilling first.
func (b *advertBudget) take(now time.Time) bool {
	if !b.started {
		b.started, b.tokens, b.at = true, advertBurst, now
	}
	if n := int(now.Sub(b.at) / advertRefill); n > 0 {
		b.tokens = min(advertBurst, b.tokens+n)
		b.at = b.at.Add(time.Duration(n) * advertRefill)
	}
	if b.tokens == advertBurst {
		b.at = now // a full bucket banks nothing
	}
	if b.tokens == 0 {
		return false
	}
	b.tokens--
	return true
}

// relayOnly reports an address this node must not listen on: on Windows every address beyond loopback, so Windows
// Defender Firewall never asks (rule 3). Loopback stays allowed (tests, forwards).
func relayOnly(addr string) bool {
	if goos != "windows" {
		return false
	}
	host, _, err := net.SplitHostPort(addr)
	if err != nil {
		return true
	}
	if host == "localhost" {
		return false
	}
	ip := net.ParseIP(host)
	return ip == nil || !ip.IsLoopback()
}

// virtualIface reports an interface a tailnet listener never binds, whatever address it holds: container and VM
// bridges and veth pairs (Docker, Podman, libvirt, VMware, VirtualBox, Kubernetes CNIs) and macOS's bridges and
// peer-to-peer links. Their addresses can fall in Tailscale's ranges (100.64.0.0/10 is shared address space) without
// being reachable over the tailnet.
func virtualIface(name string) bool {
	n := strings.ToLower(name)
	for _, p := range []string{"bridge", "docker", "veth", "br-", "virbr", "vmnet", "vboxnet", "cni", "flannel", "cali", "podman", "lxc", "lxd", "awdl", "llw", "anpi"} {
		if strings.HasPrefix(n, p) {
			return true
		}
	}
	return false
}

// tailnetBindIPs are the addresses a tailnet listener binds: this machine's Tailscale addresses (tailscaleAddr) on a
// Tailscale interface, never on a virtual bridge (virtualIface) or another VPN's utun (macOS: only Tailscale's MTU),
// without zone, unique and sorted, IPv4 first.
func tailnetBindIPs(ifaces []IfaceAddr) []netip.Addr {
	v6 := map[string]bool{}
	for _, a := range ifaces {
		if tailscaleV6.Contains(a.Addr.WithZone("")) {
			v6[a.Name] = true
		}
	}
	var out []netip.Addr
	for _, a := range ifaces {
		if virtualIface(a.Name) {
			continue
		}
		if n := strings.ToLower(a.Name); strings.HasPrefix(n, "utun") && a.MTU != 1280 {
			continue
		}
		ip := a.Addr.WithZone("").Unmap()
		if !tailscaleAddr(IfaceAddr{Name: a.Name, MTU: a.MTU, Addr: ip}, v6) || slices.Contains(out, ip) {
			continue
		}
		out = append(out, ip)
	}
	slices.SortFunc(out, netip.Addr.Compare)
	return out
}

// listenTCP opens a backend listener: net.Listen, or Options.ListenTCP (tests).
func (d *Daemon) listenTCP(addr string) (net.Listener, error) {
	if d.opt.ListenTCP != nil {
		return d.opt.ListenTCP(addr)
	}
	return net.Listen("tcp", addr)
}

// DirectAddr is the address the first direct listener serves on, or "" when none runs.
func (d *Daemon) DirectAddr() string {
	d.direct.mu.Lock()
	defer d.direct.mu.Unlock()
	if len(d.direct.listeners) == 0 {
		return ""
	}
	return d.direct.listeners[0].addr
}

// backendListeners are the addresses the direct listeners serve on now (what the node accepts direct sessions on), as
// opposed to advertisedEndpoints (what it publishes for others to dial).
func (d *Daemon) backendListeners() []netip.AddrPort {
	d.direct.mu.Lock()
	defer d.direct.mu.Unlock()
	var out []netip.AddrPort
	for _, l := range d.direct.listeners {
		if ap, err := netip.ParseAddrPort(l.addr); err == nil && ap.Port() != 0 {
			out = append(out, netip.AddrPortFrom(ap.Addr().Unmap(), ap.Port()))
		}
	}
	return out
}

// serving is the address and port a direct session to ip would reach: ip with the port of a listener bound to ip or
// to the wildcard; false when no listener serves ip.
func serving(listeners []netip.AddrPort, ip netip.Addr) (netip.AddrPort, bool) {
	ip = ip.WithZone("").Unmap()
	for _, l := range listeners {
		if l.Addr() == ip {
			return netip.AddrPortFrom(ip, l.Port()), true
		}
	}
	for _, l := range listeners {
		if l.Addr().IsUnspecified() {
			return netip.AddrPortFrom(ip, l.Port()), true
		}
	}
	return netip.AddrPort{}, false
}

// DirectMode is the direct listener's mode in force: off, tailnet or lan.
func (d *Daemon) DirectMode() string {
	d.direct.mu.Lock()
	defer d.direct.mu.Unlock()
	if d.direct.mode == "" {
		return DirectModeOff
	}
	return d.direct.mode
}

// directReport is directStatus without the code.
func (d *Daemon) directReport() (state, failure, mode string) {
	state, failure, _, mode = d.directStatus()
	return state, failure, mode
}

// directStatus is the listener's state for status and snapshots: "off", "failed" or the address it serves on (the
// first one when several run), why it failed and that reason's code, and the mode in force, read together so one
// report never pairs a stale address with a new mode. A lan listener that runs carries lan mode's diagnosis
// (diagnoseLAN) as its failure and code: it listens, but nothing on the LAN can reach it.
func (d *Daemon) directStatus() (state, failure, code, mode string) {
	d.direct.mu.Lock()
	defer d.direct.mu.Unlock()
	mode = d.direct.mode
	if mode == "" {
		mode = DirectModeOff
	}
	switch {
	case d.direct.serve != nil && len(d.direct.front) > 0:
		// Behind tailscale serve: the first Tailscale address the route covers, where others reach this node.
		return netip.AddrPortFrom(d.direct.front[0], uint16(d.direct.serve.port)).String(), "", "", mode
	case d.direct.serve != nil:
		return "failed", d.direct.failed, d.direct.failedCode, mode
	case len(d.direct.listeners) > 0:
		if mode == DirectModeLAN {
			return d.direct.listeners[0].addr, d.direct.lan.msg, d.direct.lan.code, mode
		}
		return d.direct.listeners[0].addr, "", "", mode
	case d.direct.failed != "":
		return "failed", d.direct.failed, d.direct.failedCode, mode
	}
	return "off", "", "", mode
}

// startDirect opens the direct listeners the options ask for: Options.DirectMode tailnet listens on the Tailscale
// addresses, else Options.DirectListen names the one listener. Its sessions join the uplinks' on d.accept, so
// everything after the handshake is the same whichever path a session took. The run context is published under op,
// so a direct.set either comes before it (and is refused) or after the startup open (and sees its listener).
func (d *Daemon) startDirect(ctx context.Context) {
	d.direct.op.Lock()
	defer d.direct.op.Unlock()
	d.direct.mu.Lock()
	d.direct.runCtx = ctx
	d.direct.mode = DirectModeOff
	hook := d.direct.startupHook
	d.direct.mu.Unlock()
	if hook != nil {
		hook()
	}
	if d.opt.DirectMode != DirectModeTailnet || !servedBackend() {
		// A tailscale serve route an earlier run added and could not remove (it stopped first).
		d.dropStaleServe()
	}
	if d.opt.DirectMode == DirectModeTailnet {
		d.setMode(DirectModeTailnet)
		d.reconcileTailnetLocked(ctx, tailnetBindIPs(d.interfaceAddrs()))
		d.startTailnetWatchLocked(ctx)
		return
	}
	if d.opt.DirectListen == "" {
		return
	}
	d.setMode(DirectModeLAN)
	if relayOnly(d.opt.DirectListen) {
		d.opt.Logf("direct: not listening on %s: %s", d.opt.DirectListen, errRelayOnly)
		d.direct.mu.Lock()
		d.direct.failLocked(errRelayOnly, DirectErrWindowsRelayOnly)
		d.direct.mu.Unlock()
		return
	}
	if d.openDirectLocked(ctx, d.opt.DirectListen, d.opt.DirectPrivatePeersOnly) {
		d.startLANWatchLocked(ctx)
		d.startLANTailnetLocked(ctx)
	}
}

func (d *Daemon) setMode(mode string) {
	d.direct.mu.Lock()
	d.direct.mode = mode
	d.direct.mu.Unlock()
}

// settledTailnet is the settled set of Tailscale addresses the addrs record follows (directState.tailnet).
func (d *Daemon) settledTailnet() []netip.Addr {
	d.direct.mu.Lock()
	defer d.direct.mu.Unlock()
	return append([]netip.Addr{}, d.direct.tailnet...)
}

func (d *Daemon) settleTailnet(ips []netip.Addr) {
	d.direct.mu.Lock()
	d.direct.tailnet = append([]netip.Addr{}, ips...)
	d.direct.mu.Unlock()
}

// startLANTailnetLocked is lan mode's start once its wildcard listener runs: the Tailscale addresses it serves now are
// the settled set, and the tailnet watcher follows later changes with the same settle time as tailnet mode. d.direct.op
// is held.
func (d *Daemon) startLANTailnetLocked(ctx context.Context) {
	d.settleTailnet(tailnetBindIPs(d.interfaceAddrs()))
	d.startTailnetWatchLocked(ctx)
}

// endDirect marks the run as ending, under op: an in-flight direct.set finishes first, and none starts a listener,
// mDNS or a goroutine afterwards. The listeners themselves close with the run's context.
func (d *Daemon) endDirect() {
	d.direct.op.Lock()
	defer d.direct.op.Unlock()
	d.stopTailnetWatchLocked()
	d.stopLANWatchLocked()
	d.releaseServeLocked()
	d.direct.mu.Lock()
	d.direct.stopping = true
	d.direct.runCtx = nil
	d.direct.mu.Unlock()
}

// openDirectLocked adds a listener on addr; d.direct.op is held.
func (d *Daemon) openDirectLocked(ctx context.Context, addr string, privateOnly bool) bool {
	ln, err := d.listenTCP(addr)
	if err != nil {
		msg, code := listenFailure(addr, err)
		d.opt.Logf("direct: cannot listen on %s: %s; this node is reached through its relays only", addr, msg)
		d.direct.mu.Lock()
		d.direct.failLocked(msg, code)
		d.direct.mu.Unlock()
		return false
	}
	lctx, stop := context.WithCancel(ctx)
	ds := &relay.DirectServer{NodeID: d.nodeID, NoisePub: ident.B64.EncodeToString(d.id.NoisePub), Accept: d.accept, Ctx: lctx, Logf: d.opt.Logf, PrivatePeersOnly: privateOnly, Now: d.opt.DirectNow}
	srv := ds.Server()
	ln = ds.Listen(ln)
	bl := &boundListener{addr: ln.Addr().String(), stop: stop, done: make(chan struct{})}
	d.direct.mu.Lock()
	d.direct.listeners = append(d.direct.listeners, bl)
	d.direct.failLocked("", "")
	d.direct.mu.Unlock()
	d.opt.Logf("direct: listening on %s", ln.Addr())
	d.spawn(func() {
		<-lctx.Done()
		// Close ends the listener and every connection still in HTTP at once; upgraded sockets end on lctx.
		srv.Close()
	})
	d.spawn(func() {
		defer close(bl.done)
		if err := srv.Serve(ln); err != nil && !errors.Is(err, http.ErrServerClosed) {
			d.opt.Logf("direct: %v", err)
		}
		// However Serve ended, this listener is over: end its sockets too, so its goroutines finish now.
		stop()
		// Only this listener leaves the list; another one (or one that replaced it) is not this one's to clear.
		d.direct.mu.Lock()
		d.direct.listeners = slices.DeleteFunc(d.direct.listeners, func(l *boundListener) bool { return l == bl })
		d.direct.mu.Unlock()
		// Serve ends when lctx does (srv.Close); every upgraded socket closes on lctx too, so wait for them here.
		<-lctx.Done()
		ds.Wait()
	})
	return true
}

// closeListenerLocked ends one listener and every live direct session on it, and returns once they are gone;
// d.direct.op is held.
func (d *Daemon) closeListenerLocked(bl *boundListener) {
	d.direct.mu.Lock()
	d.direct.listeners = slices.DeleteFunc(d.direct.listeners, func(l *boundListener) bool { return l == bl })
	d.direct.mu.Unlock()
	bl.stop()
	<-bl.done
}

// closeDirectLocked ends every listener and every live direct session on them (they resume over a relay through the
// normal reconnect path), and returns once they are gone; a tailscale serve route this node added in front of them
// is removed first. d.direct.op is held.
func (d *Daemon) closeDirectLocked() {
	d.releaseServeLocked()
	d.direct.mu.Lock()
	ls := d.direct.listeners
	d.direct.listeners = nil
	d.direct.tailnet = nil
	d.direct.failLocked("", "")
	d.direct.mu.Unlock()
	for _, bl := range ls {
		bl.stop()
	}
	for _, bl := range ls {
		<-bl.done
	}
	d.forgetLANProbes()
}

// directPort is the port the listeners take: the configured address's (Options.DirectListen, else Options.DirectLAN).
func (d *Daemon) directPort() (string, bool) {
	addr := d.opt.DirectListen
	if addr == "" {
		addr = d.opt.DirectLAN
	}
	_, port, err := net.SplitHostPort(addr)
	return port, err == nil && port != ""
}

// reconcileTailnetLocked makes the tailnet listeners match want (this machine's Tailscale addresses as the caller read
// them: now for a mode change, the settled set for the watcher): it closes the listeners on addresses that are gone
// and opens one per new address, each admitting private peers only, and reports whether the set changed. d.direct.op
// is held.
func (d *Daemon) reconcileTailnetLocked(ctx context.Context, want []netip.Addr) bool {
	port, ok := d.directPort()
	if !ok {
		d.direct.mu.Lock()
		d.direct.failLocked("no port for connections over the tailnet (GOAT2_PEN_DIRECT)", "")
		d.direct.mu.Unlock()
		return false
	}
	if servedBackend() {
		return d.reconcileServedLocked(ctx, port, want)
	}
	d.settleTailnet(want)
	changed := false
	d.direct.mu.Lock()
	current := append([]*boundListener{}, d.direct.listeners...)
	d.direct.mu.Unlock()
	var have []netip.Addr
	for _, bl := range current {
		ap, err := netip.ParseAddrPort(bl.addr)
		if err != nil || !slices.Contains(want, ap.Addr().Unmap()) {
			d.closeListenerLocked(bl)
			changed = true
			continue
		}
		have = append(have, ap.Addr().Unmap())
	}
	var failure string
	var failureCode string
	for _, ip := range want {
		if slices.Contains(have, ip) {
			continue
		}
		bind := net.JoinHostPort(ip.String(), port)
		if d.openDirectLocked(ctx, bind, true) {
			changed = true
		} else {
			d.direct.mu.Lock()
			failure, failureCode = d.direct.failed, d.direct.failedCode
			d.direct.mu.Unlock()
		}
	}
	d.direct.mu.Lock()
	switch {
	case len(want) == 0:
		d.direct.failLocked(errNoTailnet, DirectErrNoTailnet)
	case len(d.direct.listeners) == 0:
		d.direct.failLocked(failure, failureCode)
	default:
		d.direct.failLocked("", "")
	}
	d.direct.mu.Unlock()
	return changed
}

// tailnetBound are the addresses the tailnet listeners serve on (on Windows the tailscale serve route's frontends),
// sorted.
func (d *Daemon) tailnetBound() []netip.Addr {
	var out []netip.Addr
	for _, ap := range d.reachable() {
		out = append(out, ap.Addr())
	}
	slices.SortFunc(out, netip.Addr.Compare)
	return out
}

// tailnetWatch is the tailnet watcher's debounce: a set of Tailscale addresses that differs from the applied one and
// since when it has stayed unchanged.
type tailnetWatch struct {
	pending []netip.Addr
	since   time.Time
	armed   bool
}

// startTailnetWatchLocked runs the tailnet watcher while tailnet or lan mode is in force; d.direct.op is held.
func (d *Daemon) startTailnetWatchLocked(ctx context.Context) {
	if d.direct.tailnetStop != nil {
		return
	}
	wctx, stop := context.WithCancel(ctx)
	d.direct.tailnetStop = stop
	every := d.opt.TailnetEvery
	if every <= 0 {
		every = defaultTailnetEvery
	}
	d.spawn(func() {
		var w tailnetWatch
		d.every(wctx, every, func() { d.tailnetStep(wctx, &w) })
	})
}

// stopTailnetWatchLocked ends the tailnet watcher; d.direct.op is held. It does not wait: a step that is under way
// checks its context under op and changes nothing once it ended.
func (d *Daemon) stopTailnetWatchLocked() {
	if d.direct.tailnetStop != nil {
		d.direct.tailnetStop()
		d.direct.tailnetStop = nil
	}
}

// tailnetStep is one pass of the tailnet watcher: when this machine's Tailscale addresses differ from the applied ones
// (tailnet mode: the listeners'; lan mode: the settled set its wildcard listener advertises), have stayed the same for
// the settle time (Options.DirectSettle) and the advertisement budget has a token (advertBudget), tailnet mode's
// listeners follow them, the settled set takes them and the addrs record is signed again. An interface that flaps back
// within the settle time changes nothing; a settled change without a token stays pending until one comes back.
func (d *Daemon) tailnetStep(ctx context.Context, w *tailnetWatch) {
	mode := d.DirectMode()
	if mode != DirectModeTailnet && mode != DirectModeLAN {
		return
	}
	if mode == DirectModeTailnet && servedBackend() && d.tailnetServeStep(ctx) {
		return
	}
	want := tailnetBindIPs(d.interfaceAddrs())
	have := d.tailnetBound()
	if mode == DirectModeLAN {
		have = d.settledTailnet()
	}
	if slices.Equal(want, have) {
		*w = tailnetWatch{}
		return
	}
	now := d.now()
	if !w.armed || !slices.Equal(want, w.pending) {
		*w = tailnetWatch{pending: want, since: now, armed: true}
		return
	}
	settle := d.opt.DirectSettle
	if settle <= 0 {
		settle = defaultDirectSettle
	}
	// Withdraw dead Tailscale addresses quickly when the interface disappears (Tailscale disconnected), while keeping
	// the full settle window for additions and flaps.
	withdrawAll := len(want) == 0 && len(have) > 0
	if withdrawAll && settle > 2*time.Second {
		settle = 2 * time.Second
	}
	if now.Sub(w.since) < settle {
		return
	}
	d.direct.op.Lock()
	d.direct.mu.Lock()
	runCtx, stopping, inForce := d.direct.runCtx, d.direct.stopping, d.direct.mode
	d.direct.mu.Unlock()
	if ctx.Err() != nil || runCtx == nil || stopping || inForce != mode {
		d.direct.op.Unlock()
		return
	}
	if !withdrawAll && !d.direct.budget.take(now) {
		// Settled, but this hour's changes are spent: stays pending, applied once a token comes back.
		d.direct.op.Unlock()
		return
	}
	*w = tailnetWatch{}
	changed := false
	if mode == DirectModeLAN {
		if len(d.backendListeners()) > 0 {
			d.settleTailnet(want)
			changed = true
		}
	} else {
		before := len(d.backendListeners())
		if changed = d.reconcileTailnetLocked(runCtx, want); changed && before == 0 && len(d.backendListeners()) > 0 {
			d.forgetRelayWinners()
		}
	}
	if changed {
		d.kickAddrsLocked(runCtx)
	}
	d.direct.op.Unlock()
	d.mu.Lock()
	d.publishSnapshotLocked()
	d.mu.Unlock()
}

// forgetRelayWinners forgets, for every other member, that a relay won this node's last race to it: direct
// connections just came on here, so the next dial races the direct candidates first again.
func (d *Daemon) forgetRelayWinners() {
	for _, m := range d.view().SortedMembers() {
		if m.NodeID != d.nodeID {
			forgetNodeRelayWinner(m.NodeID)
		}
	}
}

// DirectSetResult answers op direct.set.
type DirectSetResult struct {
	Direct      string `json:"direct"`
	DirectError string `json:"directError,omitempty"`
	// DirectErrorCode is DirectError's code (v1.19; lanaddrs.go), absent when none applies.
	DirectErrorCode string `json:"directErrorCode,omitempty"`
	// DirectMode is the mode in force after the op (v1.16).
	DirectMode string `json:"directMode,omitempty"`
}

// setDirect runs op direct.set: the host's switch for direct connections. lan opens the listener on the configured
// address (Options.DirectListen, else Options.DirectLAN) and starts mDNS with it; tailnet listens on the Tailscale
// addresses only, with the configured port, without mDNS, and follows them while it is in force; off closes every
// listener and mDNS. The signed addrs record follows at once. The first call hands mDNS to the listener for the rest
// of the run. Turning direct connections on from none forgets the members' relay wins (forgetRelayWinners).
func (d *Daemon) setDirect(mode string) (DirectSetResult, error) {
	d.direct.op.Lock()
	d.direct.mu.Lock()
	ctx, stopping, prev := d.direct.runCtx, d.direct.stopping, d.direct.mode
	d.direct.mu.Unlock()
	if ctx == nil || stopping {
		d.direct.op.Unlock()
		return DirectSetResult{}, errors.New("direct.set while the daemon is not running")
	}
	addr, privateOnly := d.opt.DirectListen, d.opt.DirectPrivatePeersOnly
	if addr == "" {
		addr, privateOnly = d.opt.DirectLAN, true
	}
	if mode != DirectModeOff && addr == "" {
		d.direct.op.Unlock()
		return DirectSetResult{}, errors.New("no address for direct connections (GOAT2_PEN_DIRECT)")
	}
	before := len(d.backendListeners())
	d.direct.mu.Lock()
	d.direct.controlled = true
	d.direct.mu.Unlock()
	switch mode {
	case DirectModeLAN:
		d.stopTailnetWatchLocked()
		if prev == DirectModeTailnet {
			// Tailnet listeners serve one address each; lan's listener serves them all.
			d.closeDirectLocked()
		}
		running := len(d.backendListeners()) > 0
		switch {
		case !running && relayOnly(addr):
			d.stopMDNS()
			d.direct.mu.Lock()
			d.direct.failLocked(errRelayOnly, DirectErrWindowsRelayOnly)
			d.direct.mu.Unlock()
		case !running:
			if d.openDirectLocked(ctx, addr, privateOnly) {
				d.startMDNSOnce(ctx)
			} else {
				// No listener, so no mDNS either, whatever ran before the switch took over.
				d.stopMDNS()
			}
		}
	case DirectModeTailnet:
		// No LAN discovery and never the wildcard listener: a lan listener closes before the tailnet ones open.
		d.stopMDNS()
		d.stopLANWatchLocked()
		if prev != DirectModeTailnet {
			// lan mode's watcher (and its storm guard) ends with lan mode.
			d.stopTailnetWatchLocked()
			d.closeDirectLocked()
		}
		d.reconcileTailnetLocked(ctx, tailnetBindIPs(d.interfaceAddrs()))
		d.startTailnetWatchLocked(ctx)
	default:
		d.stopTailnetWatchLocked()
		d.stopLANWatchLocked()
		d.stopMDNS()
		d.closeDirectLocked()
	}
	d.setMode(mode)
	if mode == DirectModeLAN && len(d.backendListeners()) > 0 {
		// After setMode: the watchers' first steps read the mode in force.
		d.startLANWatchLocked(ctx)
		d.startLANTailnetLocked(ctx)
	}
	if before == 0 && len(d.backendListeners()) > 0 {
		d.forgetRelayWinners()
	}
	// Withdraw or republish the signed addresses now, not on the periodic pass (one pending check at a time), and
	// tell snapshot watchers. Spawned under op, so never after endDirect.
	d.kickAddrsLocked(ctx)
	d.direct.op.Unlock()
	d.mu.Lock()
	d.publishSnapshotLocked()
	d.mu.Unlock()
	state, failure, code, inForce := d.directStatus()
	return DirectSetResult{Direct: state, DirectError: failure, DirectErrorCode: code, DirectMode: inForce}, nil
}

// kickAddrsLocked asks for an addrs check: one worker runs at a time and runs again while kicks keep coming, so slow
// pushes never pile up goroutines (slice 1 review r2 P2). d.direct.op is held, so it never spawns after endDirect.
func (d *Daemon) kickAddrsLocked(ctx context.Context) {
	d.direct.addrsDirty.Store(true)
	if !d.direct.addrsQueued.CompareAndSwap(false, true) {
		return
	}
	d.spawn(func() {
		for {
			d.direct.addrsDirty.Store(false)
			d.checkAddrs(ctx)
			if d.direct.addrsDirty.Load() {
				continue
			}
			d.direct.addrsQueued.Store(false)
			// A kick between the check and the reset found the worker still queued: take it over or leave it.
			if !d.direct.addrsDirty.Load() || !d.direct.addrsQueued.CompareAndSwap(false, true) {
				return
			}
		}
	})
}

// directControlled reports whether direct.set has taken over mDNS for this run.
func (d *Daemon) directControlled() bool {
	d.direct.mu.Lock()
	defer d.direct.mu.Unlock()
	return d.direct.controlled
}
