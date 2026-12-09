package daemon

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"net"
	"net/netip"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strconv"
	"strings"
	"time"
)

// The Windows tailnet backend (contract "Direct listener", v1.17 "Tailscale serve"): Windows never listens beyond
// loopback (rule 3, so Windows Defender Firewall never asks), so in tailnet mode the node listens on 127.0.0.1 at the
// direct port and asks Tailscale to forward that TCP port on its Tailscale addresses to it ("tailscale serve --tcp").
// tailscaled already holds the tailnet, so nothing new listens on a public or LAN interface.
//
// Protect existing, reject new: GOAT adds its route only to a port where Tailscale serves nothing, never changes or
// removes a route it did not add, and when the port already carries anything else (a TCP forward elsewhere, HTTPS or
// HTTP on that port, a Funnel, a foreground serve) it adds nothing, closes its loopback listener and reports why. The
// route GOAT added is named in tailscale-serve.json before it is added, so a node that stopped without removing it
// knows it as its own on the next start; it is removed when the mode leaves tailnet and when the run ends, and only
// while Tailscale still holds exactly that route.

// serveOwnerFile names the route this node added (serveOwner), from just before it is added until it is gone.
const serveOwnerFile = "tailscale-serve.json"

// serveCommandTimeout bounds one tailscale CLI call.
const serveCommandTimeout = 10 * time.Second

// serveRecheck is how often the tailnet watcher reads Tailscale's serve config again while a route fronts the node.
const serveRecheck = time.Minute

// serveOutputCap bounds what one tailscale CLI call may print.
const serveOutputCap = 1 << 20

type serveOwner struct {
	Port   int    `json:"port"`
	Target string `json:"target"`
}

// serveTCPHandler is one TCP port's handler in Tailscale's serve config (ipn.TCPPortHandler).
type serveTCPHandler struct {
	HTTPS        bool   `json:"HTTPS,omitempty"`
	HTTP         bool   `json:"HTTP,omitempty"`
	TCPForward   string `json:"TCPForward,omitempty"`
	TerminateTLS string `json:"TerminateTLS,omitempty"`
	// ProxyProtocol is the PROXY protocol version Tailscale writes before the stream; GOAT's route sends none.
	ProxyProtocol int `json:"ProxyProtocol,omitempty"`
}

// serveConfig is the part of "tailscale serve status --json" (ipn.ServeConfig) that decides whether a port is free.
type serveConfig struct {
	TCP         map[string]*serveTCPHandler `json:"TCP,omitempty"`
	Web         map[string]json.RawMessage  `json:"Web,omitempty"`
	AllowFunnel map[string]bool             `json:"AllowFunnel,omitempty"`
	Foreground  map[string]*serveConfig     `json:"Foreground,omitempty"`
}

// servePort is what Tailscale serves on one port.
type servePort int

const (
	// servePortFree: nothing.
	servePortFree servePort = iota
	// servePortGOAT: exactly GOAT's route, a plain TCP forward to the loopback backend.
	servePortGOAT
	// servePortTaken: anything else, which GOAT leaves as it is.
	servePortTaken
)

// hostPortOn reports a serve config key ("host:port", Web and AllowFunnel) on port.
func hostPortOn(key string, port int) bool {
	_, p, err := net.SplitHostPort(key)
	return err == nil && p == strconv.Itoa(port)
}

// portState is what c serves on port: free, exactly GOAT's forward to target, or taken by anything else (another
// forward, TLS termination, HTTP or HTTPS, a web handler or Funnel on that port, or a foreground serve session).
func (c *serveConfig) portState(port int, target string) servePort {
	if c == nil {
		return servePortFree
	}
	for _, fg := range c.Foreground {
		if fg.portState(port, "") != servePortFree {
			return servePortTaken
		}
	}
	for key := range c.Web {
		if hostPortOn(key, port) {
			return servePortTaken
		}
	}
	for key, on := range c.AllowFunnel {
		if on && hostPortOn(key, port) {
			return servePortTaken
		}
	}
	h, ok := c.TCP[strconv.Itoa(port)]
	switch {
	case !ok || h == nil:
		return servePortFree
	case target != "" && *h == (serveTCPHandler{TCPForward: target}):
		return servePortGOAT
	}
	return servePortTaken
}

// serveRoute is the route that fronts the loopback backend while tailnet mode is in force on Windows.
type serveRoute struct {
	port   int
	target string
	// owned: this node added it (serveOwnerFile names it), so it removes it again. A matching route someone else added
	// is used as it is and never removed.
	owned bool
}

// tailscaleCLI runs one tailscale command and returns what it printed (Options.TailscaleCLI in tests).
type tailscaleCLI func(ctx context.Context, args ...string) ([]byte, error)

// servedBackend reports whether tailnet mode runs behind tailscale serve here: on Windows, which never listens beyond
// loopback (rule 3).
func servedBackend() bool { return goos == "windows" }

func (d *Daemon) tailscale(ctx context.Context, args ...string) ([]byte, error) {
	ctx, cancel := context.WithTimeout(ctx, serveCommandTimeout)
	defer cancel()
	if d.opt.TailscaleCLI != nil {
		return d.opt.TailscaleCLI(ctx, args...)
	}
	return runTailscale(ctx, args...)
}

// tailscaleBinary is Tailscale's CLI: on Windows its install folder first, then PATH.
func tailscaleBinary() string {
	if runtime.GOOS == "windows" {
		if pf := os.Getenv("ProgramFiles"); pf != "" {
			p := filepath.Join(pf, "Tailscale", "tailscale.exe")
			if _, err := os.Stat(p); err == nil {
				return p
			}
		}
	}
	if p, err := exec.LookPath("tailscale"); err == nil {
		return p
	}
	return "tailscale"
}

// cappedBuffer keeps at most serveOutputCap bytes.
type cappedBuffer struct{ bytes.Buffer }

func (b *cappedBuffer) Write(p []byte) (int, error) {
	if room := serveOutputCap - b.Len(); room > 0 {
		b.Buffer.Write(p[:min(len(p), room)])
	}
	return len(p), nil
}

// runTailscale runs Tailscale's CLI without a console window and returns its output; a failure carries the first
// line it printed on stderr.
func runTailscale(ctx context.Context, args ...string) ([]byte, error) {
	cmd := exec.CommandContext(ctx, tailscaleBinary(), args...)
	hideWindow(cmd)
	var out, errOut cappedBuffer
	cmd.Stdout, cmd.Stderr = &out, &errOut
	if err := cmd.Run(); err != nil {
		line, _, _ := strings.Cut(strings.TrimSpace(errOut.String()), "\n")
		if line != "" {
			return nil, fmt.Errorf("%v: %s", err, printable(line, 200))
		}
		return nil, err
	}
	return out.Bytes(), nil
}

// printable keeps the first n printable characters of s.
func printable(s string, n int) string {
	var b strings.Builder
	for _, r := range s {
		if b.Len() >= n {
			break
		}
		if r >= 0x20 && r != 0x7f {
			b.WriteRune(r)
		}
	}
	return b.String()
}

// serveStatus reads Tailscale's serve config.
func (d *Daemon) serveStatus(ctx context.Context) (*serveConfig, error) {
	out, err := d.tailscale(ctx, "serve", "status", "--json")
	if err != nil {
		return nil, err
	}
	var c serveConfig
	if len(bytes.TrimSpace(out)) == 0 {
		return &c, nil
	}
	if err := json.Unmarshal(out, &c); err != nil {
		return nil, errors.New("tailscale serve status printed something GOAT cannot read")
	}
	return &c, nil
}

func (d *Daemon) readServeOwner() *serveOwner {
	var o serveOwner
	found, err := d.st.ReadJSON(serveOwnerFile, &o)
	if err != nil || !found || o.Port < 1 || o.Port > 65535 || o.Target == "" {
		return nil
	}
	return &o
}

func (d *Daemon) forgetServeOwner() {
	if err := os.Remove(d.st.Path(serveOwnerFile)); err != nil && !errors.Is(err, os.ErrNotExist) {
		d.opt.Logf("serve: %v", err)
	}
}

// errServeTaken is the diagnostic for a port Tailscale already serves something else on.
func errServeTaken(port int) error {
	return fmt.Errorf("tailscale serve already has a handler on TCP port %d that GOAT did not set up; GOAT left it as it is and this machine uses its relays", port)
}

// errServeUnavailable is the diagnostic when Tailscale's serve config cannot be read or changed.
func errServeUnavailable(err error) error {
	return fmt.Errorf("tailscale serve is not available (%v); this machine uses its relays", err)
}

// takeServeRoute puts GOAT's route in front of the loopback backend on port, under the protect-existing, reject-new
// rule: a free port gets the route (named in serveOwnerFile first), exactly GOAT's route is used as it is (and owned
// when serveOwnerFile names it), anything else is refused with errServeTaken and changes nothing in Tailscale.
func (d *Daemon) takeServeRoute(ctx context.Context, port int) (*serveRoute, error) {
	target := netip.AddrPortFrom(netip.MustParseAddr("127.0.0.1"), uint16(port)).String()
	if old := d.readServeOwner(); old != nil && (old.Port != port || old.Target != target) {
		// A route this node added for another port (the port changed): removed while it is still exactly that.
		d.dropServeOwned(ctx, old)
	}
	cfg, err := d.serveStatus(ctx)
	if err != nil {
		return nil, errServeUnavailable(err)
	}
	owner := d.readServeOwner()
	switch cfg.portState(port, target) {
	case servePortGOAT:
		return &serveRoute{port: port, target: target, owned: owner != nil}, nil
	case servePortTaken:
		if owner != nil {
			// The route this node added was replaced: it is someone else's now.
			d.forgetServeOwner()
		}
		return nil, errServeTaken(port)
	}
	if err := d.st.WriteJSON(serveOwnerFile, serveOwner{Port: port, Target: target}, 0o600); err != nil {
		return nil, fmt.Errorf("cannot record the tailscale serve route: %v", err)
	}
	if _, err := d.tailscale(ctx, "serve", "--bg", "--tcp="+strconv.Itoa(port), "tcp://"+target); err != nil {
		d.settleServeOwner(ctx, port, target)
		return nil, errServeUnavailable(err)
	}
	cfg, err = d.serveStatus(ctx)
	if err != nil {
		return nil, errServeUnavailable(err)
	}
	switch cfg.portState(port, target) {
	case servePortGOAT:
		return &serveRoute{port: port, target: target, owned: true}, nil
	case servePortTaken:
		// Something else took the port between the read and the add: it is not this node's.
		d.forgetServeOwner()
		return nil, errServeTaken(port)
	}
	d.forgetServeOwner()
	return nil, errServeUnavailable(errors.New("the route did not appear in tailscale serve status"))
}

// settleServeOwner keeps serveOwnerFile only while Tailscale holds exactly the route it names (an add that failed
// may still have taken effect).
func (d *Daemon) settleServeOwner(ctx context.Context, port int, target string) {
	cfg, err := d.serveStatus(ctx)
	if err == nil && cfg.portState(port, target) != servePortGOAT {
		d.forgetServeOwner()
	}
}

// dropServeOwned removes the route o names when Tailscale still holds exactly it, then forgets it; a route someone
// changed since is left as it is and forgotten. When Tailscale cannot be read or the removal fails, the file stays,
// so a later run tries again.
func (d *Daemon) dropServeOwned(ctx context.Context, o *serveOwner) {
	cfg, err := d.serveStatus(ctx)
	if err != nil {
		d.opt.Logf("serve: cannot read tailscale serve status to remove port %d: %v", o.Port, err)
		return
	}
	if cfg.portState(o.Port, o.Target) == servePortGOAT {
		if _, err := d.tailscale(ctx, "serve", "--tcp="+strconv.Itoa(o.Port), "off"); err != nil {
			d.opt.Logf("serve: cannot remove the tailscale serve route on port %d: %v", o.Port, err)
			return
		}
		d.opt.Logf("serve: removed the tailscale serve route on port %d", o.Port)
	}
	d.forgetServeOwner()
}

// releaseServeLocked ends the route in front of the backend: removed when this node added it. d.direct.op is held.
func (d *Daemon) releaseServeLocked() {
	d.direct.mu.Lock()
	route := d.direct.serve
	d.direct.serve, d.direct.front = nil, nil
	d.direct.mu.Unlock()
	if route == nil || !route.owned {
		return
	}
	ctx, cancel := context.WithTimeout(context.Background(), 2*serveCommandTimeout)
	defer cancel()
	d.dropServeOwned(ctx, &serveOwner{Port: route.port, Target: route.target})
}

// dropStaleServe removes a route an earlier run added and did not remove (it stopped first), at startup when the node
// does not front its backend with one now.
func (d *Daemon) dropStaleServe() {
	o := d.readServeOwner()
	if o == nil {
		return
	}
	ctx, cancel := context.WithTimeout(context.Background(), 2*serveCommandTimeout)
	defer cancel()
	d.dropServeOwned(ctx, o)
}

// reconcileServedLocked is tailnet mode on Windows: one loopback backend listener at the direct port, fronted by
// GOAT's tailscale serve route on the Tailscale addresses (the frontends); with no Tailscale address the route and
// listener stay and nothing is advertised. A refused or failed route closes the listener (nothing could reach it) and
// reports why. Reports whether the frontends or the listener changed. d.direct.op is held.
func (d *Daemon) reconcileServedLocked(ctx context.Context, port string) bool {
	want := tailnetBindIPs(d.interfaceAddrs())
	d.direct.mu.Lock()
	running := len(d.direct.listeners) > 0
	route := d.direct.serve
	before := append([]netip.Addr{}, d.direct.front...)
	d.direct.mu.Unlock()
	changed := false
	if !running {
		if !d.openDirectLocked(ctx, net.JoinHostPort("127.0.0.1", port), true) {
			return false
		}
		changed = true
	}
	backend := d.backendListeners()
	if len(backend) == 0 {
		return changed
	}
	if route == nil {
		r, err := d.takeServeRoute(ctx, int(backend[0].Port()))
		if err != nil {
			d.opt.Logf("direct: %v", err)
			d.closeDirectLocked()
			d.direct.mu.Lock()
			d.direct.failed = err.Error()
			d.direct.serveChecked = d.now()
			d.direct.mu.Unlock()
			return true
		}
		route = r
		d.opt.Logf("direct: tailscale serve forwards TCP port %d to %s", r.port, r.target)
		d.direct.mu.Lock()
		d.direct.serve = route
		d.direct.serveChecked = d.now()
		d.direct.mu.Unlock()
	}
	d.direct.mu.Lock()
	d.direct.front = want
	if len(want) == 0 {
		d.direct.failed = errNoTailnet
	} else {
		d.direct.failed = ""
	}
	d.direct.mu.Unlock()
	return changed || !equalAddrs(before, want)
}

// recheckServeLocked reads Tailscale's serve config again (the tailnet watcher, every serveRecheck): a route someone
// removed or replaced since is dropped (never removed here) and the backend is reconciled again, so a replaced route
// ends in errServeTaken and a removed one is added again. Reports whether anything changed. d.direct.op is held.
func (d *Daemon) recheckServeLocked(ctx context.Context) bool {
	d.direct.mu.Lock()
	route := d.direct.serve
	due := route != nil && d.now().Sub(d.direct.serveChecked) >= serveRecheck
	if due {
		d.direct.serveChecked = d.now()
	}
	d.direct.mu.Unlock()
	if !due {
		return false
	}
	cfg, err := d.serveStatus(ctx)
	if err != nil || cfg.portState(route.port, route.target) == servePortGOAT {
		return false
	}
	d.opt.Logf("direct: the tailscale serve route on port %d changed outside GOAT", route.port)
	if route.owned {
		d.forgetServeOwner()
	}
	d.direct.mu.Lock()
	d.direct.serve, d.direct.front = nil, nil
	d.direct.mu.Unlock()
	port, _ := d.directPort()
	d.reconcileServedLocked(ctx, port)
	return true
}

func equalAddrs(a, b []netip.Addr) bool {
	if len(a) != len(b) {
		return false
	}
	for i := range a {
		if a[i] != b[i] {
			return false
		}
	}
	return true
}

// tailnetServeStep is the tailnet watcher's tailscale serve pass on Windows: while a route fronts the backend it reads
// it again every serveRecheck (recheckServeLocked); after a refused route it holds the watcher for serveRecheck, so a
// port someone else serves is not asked for every few seconds. True when this pass ends the step.
func (d *Daemon) tailnetServeStep(ctx context.Context) bool {
	d.direct.op.Lock()
	d.direct.mu.Lock()
	runCtx, stopping, mode := d.direct.runCtx, d.direct.stopping, d.direct.mode
	route, checked := d.direct.serve, d.direct.serveChecked
	d.direct.mu.Unlock()
	if ctx.Err() != nil || runCtx == nil || stopping || mode != DirectModeTailnet {
		d.direct.op.Unlock()
		return true
	}
	if route == nil {
		d.direct.op.Unlock()
		return !checked.IsZero() && d.now().Sub(checked) < serveRecheck
	}
	changed := d.recheckServeLocked(runCtx)
	if changed {
		d.kickAddrsLocked(runCtx)
	}
	d.direct.op.Unlock()
	if changed {
		d.mu.Lock()
		d.publishSnapshotLocked()
		d.mu.Unlock()
	}
	return changed
}

// frontends are the Tailscale addresses GOAT's tailscale serve route makes reach the loopback backend, each with the
// route's port; none while no route runs.
func (d *Daemon) frontends() []netip.AddrPort {
	d.direct.mu.Lock()
	defer d.direct.mu.Unlock()
	if d.direct.serve == nil {
		return nil
	}
	out := make([]netip.AddrPort, 0, len(d.direct.front))
	for _, ip := range d.direct.front {
		out = append(out, netip.AddrPortFrom(ip, uint16(d.direct.serve.port)))
	}
	return out
}

// reachable are the addresses a direct session can reach this node on: the frontends while a tailscale serve route
// fronts the loopback backend (which nobody outside this machine reaches), else the backend listeners.
func (d *Daemon) reachable() []netip.AddrPort {
	d.direct.mu.Lock()
	served := d.direct.serve != nil
	d.direct.mu.Unlock()
	if served {
		return d.frontends()
	}
	return d.backendListeners()
}
