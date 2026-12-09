package daemon

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/netip"
	"slices"
	"strings"
	"sync"
	"syscall"
	"time"
)

// LAN address hygiene (docs/design/pen-lan-off.md "LAN addresses"): in lan mode a node tells phones and LAN peers
// where to dial it (the service.invite answer, the addrs stream, mDNS). Only private IPv4 addresses on interfaces that
// carry a real network qualify: never loopback, link-local (169.254/16: no DHCP lease), an interface without a link,
// a point-to-point tunnel, or a container, hypervisor or VPN adapter (Docker, WSL and Hyper-V vEthernet, VMware,
// VirtualBox, WireGuard, OpenVPN, another VPN's utun). The default route's interface goes first, and an address is
// handed out only once this node's own listener answered on it (the self-probe).

// Direct error codes (contract "Direct listener", v1.19): directErrorCode beside directError, so a program can act on
// the reason without parsing its text. Absent when no code applies.
const (
	// DirectErrWindowsRelayOnly: lan on Windows, which never listens beyond loopback (rule 3).
	DirectErrWindowsRelayOnly = "windows_relay_only"
	// DirectErrPortInUse: another program (or another GOAT channel) holds the port.
	DirectErrPortInUse = "port_in_use"
	// DirectErrPortForbidden: the OS refused the port (on Windows often a range reserved for Hyper-V, WSL or Docker).
	DirectErrPortForbidden = "port_forbidden"
	// DirectErrAddressUnavailable: the configured address is not on this machine (any more).
	DirectErrAddressUnavailable = "address_unavailable"
	// DirectErrListenFailed: any other listen error.
	DirectErrListenFailed = "listen_failed"
	// DirectErrNoTailnet: tailnet mode with no Tailscale address on this machine.
	DirectErrNoTailnet = "no_tailnet"
	// DirectErrLANNoAddress: lan mode listens, but this machine has no Wi-Fi or Ethernet address on a private network.
	DirectErrLANNoAddress = "lan_no_address"
	// DirectErrLANUnreachable: lan mode listens, but the listener answered on none of this machine's LAN addresses.
	DirectErrLANUnreachable = "lan_unreachable"
)

// Windows socket errors (winerror.h), which the syscall package names only on Windows.
const (
	wsaeacces        = syscall.Errno(10013)
	wsaeaddrinuse    = syscall.Errno(10048)
	wsaeaddrnotavail = syscall.Errno(10049)
)

// listenFailure explains a listen error on addr as directError text and its code: the error itself, with what the
// person can do about the common causes.
func listenFailure(addr string, err error) (msg, code string) {
	_, port, _ := net.SplitHostPort(addr)
	var errno syscall.Errno
	if !errors.As(err, &errno) {
		return err.Error(), DirectErrListenFailed
	}
	switch errno {
	case syscall.EADDRINUSE, wsaeaddrinuse:
		return fmt.Sprintf("%v; port %s is already used on this machine by another program or another GOAT channel", err, port), DirectErrPortInUse
	case syscall.EACCES, wsaeacces:
		msg = fmt.Sprintf("%v; this machine does not allow listening on port %s", err, port)
		if goos == "windows" {
			msg += " (Windows reserves port ranges for Hyper-V, WSL and Docker; \"netsh interface ipv4 show excludedportrange protocol=tcp\" lists them)"
		}
		return msg, DirectErrPortForbidden
	case syscall.EADDRNOTAVAIL, wsaeaddrnotavail:
		return fmt.Sprintf("%v; that address is not on this machine (the network changed?)", err), DirectErrAddressUnavailable
	}
	return err.Error(), DirectErrListenFailed
}

// virtualOrTunnelIface reports an interface whose addresses no phone or computer on the LAN can reach: everything
// virtualIface names (container and VM bridges, veth pairs, macOS peer-to-peer links), VPN and tunnel interfaces
// (Tailscale's included: its addresses are handled as Tailscale addresses, never as LAN ones), and Windows' virtual
// adapters by their friendly names.
func virtualOrTunnelIface(name string) bool {
	if virtualIface(name) {
		return true
	}
	n := strings.ToLower(name)
	for _, p := range []string{"utun", "tun", "tap", "wg", "ppp", "ipsec", "gif", "stf", "zt", "tailscale", "nordlynx",
		"vnet", "vmenet", "feth", "dummy", "kube", "tunl", "sit", "ip6tnl", "gre", "incusbr", "nebula", "ham", "vxlan",
		"geneve", "macvtap", "cbr", "weave", "ipip", "vti", "proton", "cilium", "wwan", "wwp", "rmnet"} {
		if strings.HasPrefix(n, p) {
			return true
		}
	}
	for _, s := range []string{"vethernet", "hyper-v", "wsl", "virtualbox", "vmware", "vpn", "tailscale", "zerotier",
		"wireguard", "openvpn", "tap-windows", "docker", "npcap", "bluetooth", "loopback", "pseudo-interface", "teredo",
		"isatap", "hamachi", "local area connection*"} {
		if strings.Contains(n, s) {
			return true
		}
	}
	return false
}

// physicalIfaceName reports a name Wi-Fi and Ethernet adapters carry: en*/eth*/wl* (macOS, Linux) and Windows'
// "Ethernet", "Wi-Fi" and "WLAN".
func physicalIfaceName(name string) bool {
	n := strings.ToLower(name)
	for _, p := range []string{"en", "eth", "wl", "wi-fi", "wifi", "wireless"} {
		if strings.HasPrefix(n, p) {
			return true
		}
	}
	return false
}

// lanSkip says why an interface address is never a LAN candidate, or "" for one that is: a private IPv4 address
// (RFC 1918) on an interface with a link that is not loopback, a point-to-point tunnel or a virtual adapter.
func lanSkip(a IfaceAddr) string {
	ip := a.Addr.WithZone("").Unmap()
	switch {
	case a.Loopback || ip.IsLoopback():
		return "loopback"
	case !ip.Is4():
		return "not IPv4"
	case linkLocalV4.Contains(ip):
		return "link-local, no DHCP lease"
	case !ip.IsPrivate():
		return "not a private address"
	case a.NoCarrier:
		return "no link"
	case a.PointToPoint:
		return "tunnel"
	case virtualOrTunnelIface(a.Name):
		return "virtual adapter"
	}
	return ""
}

// defaultRouteAddr is the IPv4 address this machine would send from toward the internet, when it has a default
// route: connecting a UDP socket picks the route and sends nothing (192.0.2.1 is a documentation address).
func defaultRouteAddr() (netip.Addr, bool) {
	c, err := net.DialUDP("udp4", nil, &net.UDPAddr{IP: net.IPv4(192, 0, 2, 1), Port: 9})
	if err != nil {
		return netip.Addr{}, false
	}
	defer c.Close()
	ap := c.LocalAddr().(*net.UDPAddr).AddrPort()
	return ap.Addr().Unmap(), ap.Addr().IsValid() && !ap.Addr().IsUnspecified()
}

// defaultRoute is defaultRouteAddr, or Options.DefaultRouteAddr's (tests).
func (d *Daemon) defaultRoute() (netip.Addr, bool) {
	if d.opt.DefaultRouteAddr != nil {
		return d.opt.DefaultRouteAddr()
	}
	return defaultRouteAddr()
}

// lanAddrs are this machine's LAN candidates among ifaces (lanSkip), each once and without zone: first the addresses
// on the interface that holds the default route, then those on Wi-Fi and Ethernet by name, then the rest, each group in
// interface order.
func (d *Daemon) lanAddrs(ifaces []IfaceAddr) []netip.Addr {
	defIface := ""
	if ip, ok := d.defaultRoute(); ok {
		for _, a := range ifaces {
			if a.Addr.WithZone("").Unmap() == ip && lanSkip(a) == "" {
				defIface = a.Name
				break
			}
		}
	}
	rank := func(a IfaceAddr) int {
		switch {
		case defIface != "" && a.Name == defIface:
			return 0
		case physicalIfaceName(a.Name):
			return 1
		}
		return 2
	}
	var picked []IfaceAddr
	for _, a := range ifaces {
		if lanSkip(a) == "" {
			picked = append(picked, a)
		}
	}
	slices.SortStableFunc(picked, func(x, y IfaceAddr) int { return rank(x) - rank(y) })
	var out []netip.Addr
	for _, a := range picked {
		if ip := a.Addr.WithZone("").Unmap(); !slices.Contains(out, ip) {
			out = append(out, ip)
		}
	}
	return out
}

// skippedLAN names, for a diagnosis, the addresses a node would have advertised on the LAN before the hygiene rules
// (private or link-local IPv4 that is not loopback) that lanSkip now leaves out, with the reason: at most 4.
func skippedLAN(ifaces []IfaceAddr) []string {
	var out []string
	for _, a := range ifaces {
		ip := a.Addr.WithZone("").Unmap()
		why := lanSkip(a)
		if why == "" || !ip.Is4() || a.Loopback || ip.IsLoopback() || !ip.IsPrivate() && !linkLocalV4.Contains(ip) {
			continue
		}
		if tailscaleIface(a.Name, a.MTU) {
			continue // a Tailscale address is served as one (tailnetBindIPs), not a skipped LAN address
		}
		if len(out) == 4 {
			out = append(out, "...")
			break
		}
		out = append(out, fmt.Sprintf("%s %s (%s)", a.Name, ip, why))
	}
	return out
}

// The self-probe: before a LAN address is handed out, this node asks its own listener for /v1/node on it and expects
// its own node id. It proves the listener serves that address (another program bound to the same address and port,
// as BSD sockets allow beside a wildcard listener, or an address that left the machine, fails it); it cannot prove an
// inbound firewall lets other machines in, since a machine's traffic to its own address never crosses it.
const (
	lanProbeTimeout = time.Second
	lanProbeTTL     = 45 * time.Second
)

// lanProbes caches self-probe verdicts per address and port. epoch grows whenever the cache is dropped (a listener
// closed), so a probe that was under way then cannot store its verdict about the old listener for a new one.
type lanProbes struct {
	mu    sync.Mutex
	m     map[netip.AddrPort]lanProbe
	epoch uint64
}

type lanProbe struct {
	err error
	at  time.Time
}

// probeNode asks the direct listener at ap for /v1/node (no proxy, no redirect) and checks it answers nodeID.
func probeNode(ctx context.Context, ap netip.AddrPort, nodeID string) error {
	ctx, cancel := context.WithTimeout(ctx, lanProbeTimeout)
	defer cancel()
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, "http://"+ap.String()+"/v1/node", nil)
	if err != nil {
		return err
	}
	client := &http.Client{
		Transport:     &http.Transport{Proxy: nil, DisableKeepAlives: true},
		CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse },
	}
	resp, err := client.Do(req)
	if err != nil {
		return err
	}
	defer resp.Body.Close()
	if resp.StatusCode != http.StatusOK {
		return fmt.Errorf("another program answered HTTP %d", resp.StatusCode)
	}
	var body struct {
		Node string `json:"node"`
	}
	if err := json.NewDecoder(io.LimitReader(resp.Body, 4096)).Decode(&body); err != nil || body.Node == "" {
		return errors.New("another program answered")
	}
	if body.Node != nodeID {
		return errors.New("another Pen node answered")
	}
	return nil
}

// clock is d.now when the daemon has a clock (bare test daemons have none).
func (d *Daemon) clock() time.Time {
	if d.opt.Now != nil {
		return d.opt.Now()
	}
	return time.Now()
}

// fresh reports a verdict younger than lanProbeTTL at now.
func (p lanProbe) fresh(now time.Time) bool { return now.Sub(p.at) < lanProbeTTL && !p.at.After(now) }

// probeLAN returns the self-probe verdict for each of aps, in order: a cached one younger than lanProbeTTL, else a
// fresh probe (all fresh probes run at once, each bounded by lanProbeTimeout and ctx). Fresh verdicts are cached
// only while ctx is live and no listener closed meanwhile (epoch). Options.DirectProbe replaces the probe (tests).
func (d *Daemon) probeLAN(ctx context.Context, aps []netip.AddrPort) []error {
	out := make([]error, len(aps))
	now := d.clock()
	var todo []int
	d.lanProbes.mu.Lock()
	epoch := d.lanProbes.epoch
	for i, ap := range aps {
		if p, ok := d.lanProbes.m[ap]; ok && p.fresh(now) {
			out[i] = p.err
		} else {
			todo = append(todo, i)
		}
	}
	d.lanProbes.mu.Unlock()
	if len(todo) == 0 {
		return out
	}
	probe := d.opt.DirectProbe
	if probe == nil {
		probe = func(ctx context.Context, ap netip.AddrPort) error { return probeNode(ctx, ap, d.nodeID) }
	}
	var wg sync.WaitGroup
	for _, i := range todo {
		wg.Add(1)
		go func() {
			defer wg.Done()
			out[i] = probe(ctx, aps[i])
		}()
	}
	wg.Wait()
	d.lanProbes.mu.Lock()
	defer d.lanProbes.mu.Unlock()
	if ctx.Err() != nil || d.lanProbes.epoch != epoch {
		return out
	}
	if d.lanProbes.m == nil {
		d.lanProbes.m = map[netip.AddrPort]lanProbe{}
	}
	for _, i := range todo {
		d.lanProbes.m[aps[i]] = lanProbe{err: out[i], at: now}
	}
	return out
}

// lanProbeFailed reports a cached failed self-probe for ap that is still fresh (mDNS leaves those addresses out
// without probing itself).
func (d *Daemon) lanProbeFailed(ap netip.AddrPort) bool {
	d.lanProbes.mu.Lock()
	defer d.lanProbes.mu.Unlock()
	p, ok := d.lanProbes.m[ap]
	return ok && p.err != nil && p.fresh(d.clock())
}

// forgetLANProbes drops every cached verdict and every probe under way (a listener closed: the next one is probed
// afresh).
func (d *Daemon) forgetLANProbes() {
	d.lanProbes.mu.Lock()
	d.lanProbes.m = nil
	d.lanProbes.epoch++
	d.lanProbes.mu.Unlock()
}

// verifiedLAN are the LAN candidates (lanAddrs) a listener serves, with its port, that passed the self-probe, in
// lanAddrs' order and at most max; failed are the ones that did not, with why.
func (d *Daemon) verifiedLAN(ctx context.Context, listeners []netip.AddrPort, ifaces []IfaceAddr, max int) (ok []netip.AddrPort, failed []lanFailure) {
	var aps []netip.AddrPort
	for _, ip := range d.lanAddrs(ifaces) {
		if ap, serves := serving(listeners, ip); serves && len(aps) < max {
			aps = append(aps, ap)
		}
	}
	for i, err := range d.probeLAN(ctx, aps) {
		if err == nil {
			ok = append(ok, aps[i])
		} else {
			failed = append(failed, lanFailure{ap: aps[i], err: err})
		}
	}
	return ok, failed
}

type lanFailure struct {
	ap  netip.AddrPort
	err error
}

// lanIssue is lan mode's diagnosis while its listener runs: a directError text and code, or none.
type lanIssue struct{ msg, code string }

// firewallHint is what to check on this OS when this machine's own listener does not answer on its LAN address.
func firewallHint(port uint16) string {
	switch goos {
	case "darwin":
		return "; check System Settings › Network › Firewall allows goat2-pen"
	case "linux":
		return fmt.Sprintf("; check the firewall (ufw, firewalld or nftables) accepts TCP %d", port)
	}
	return ""
}

// diagnoseLAN is lan mode's diagnosis for status and snapshots: none unless lan mode runs a wildcard listener; else
// lan_no_address when this machine has no LAN candidate at all (naming what it skipped), lan_unreachable when the
// listener answered on none of them, and none when at least one passed.
func (d *Daemon) diagnoseLAN(ctx context.Context) lanIssue {
	if d.DirectMode() != DirectModeLAN {
		return lanIssue{}
	}
	listeners := d.backendListeners()
	var wild netip.AddrPort
	for _, l := range listeners {
		if l.Addr().IsUnspecified() {
			wild = l
		}
	}
	if !wild.IsValid() {
		return lanIssue{}
	}
	ifaces := d.interfaceAddrs()
	ok, failed := d.verifiedLAN(ctx, listeners, ifaces, maxLANProbes)
	switch {
	case len(ok) > 0:
		return lanIssue{}
	case len(failed) == 0:
		msg := "no Wi-Fi or Ethernet address on a private network, so phones and computers on this network cannot reach this machine directly and use its relays"
		if s := skippedLAN(ifaces); len(s) > 0 {
			msg += "; skipped " + strings.Join(s, ", ")
		}
		return lanIssue{msg: msg, code: DirectErrLANNoAddress}
	}
	f := failed[0]
	return lanIssue{
		msg: fmt.Sprintf("this machine's listener on port %d does not answer on %s (%v): another program may hold that address, or a firewall on this machine blocks it%s",
			f.ap.Port(), f.ap.Addr(), f.err, firewallHint(f.ap.Port())),
		code: DirectErrLANUnreachable,
	}
}

// maxLANProbes bounds the LAN addresses one diagnosis or answer probes.
const maxLANProbes = 16

// defaultLANCheckEvery is how often lan mode diagnoses its LAN addresses again (Options.LANCheckEvery).
const defaultLANCheckEvery = 30 * time.Second

// startLANWatchLocked runs lan mode's diagnosis now and then every Options.LANCheckEvery while the listener runs;
// d.direct.op is held.
func (d *Daemon) startLANWatchLocked(ctx context.Context) {
	if d.direct.lanStop != nil {
		return
	}
	wctx, stop := context.WithCancel(ctx)
	d.direct.lanStop = stop
	d.direct.mu.Lock()
	d.direct.lanGen++
	gen := d.direct.lanGen
	d.direct.mu.Unlock()
	every := d.opt.LANCheckEvery
	if every <= 0 {
		every = defaultLANCheckEvery
	}
	d.spawn(func() {
		d.lanCheckStep(wctx, gen)
		d.every(wctx, every, func() { d.lanCheckStep(wctx, gen) })
	})
}

// stopLANWatchLocked ends lan mode's diagnosis and clears it; d.direct.op is held. A step under way changes nothing
// once its generation is gone.
func (d *Daemon) stopLANWatchLocked() {
	if d.direct.lanStop != nil {
		d.direct.lanStop()
		d.direct.lanStop = nil
	}
	d.direct.mu.Lock()
	d.direct.lanGen++
	d.direct.lan = lanIssue{}
	d.direct.mu.Unlock()
	d.forgetLANProbes()
}

// lanCheckStep diagnoses once and, when the diagnosis changed, logs it and tells snapshot watchers.
func (d *Daemon) lanCheckStep(ctx context.Context, gen uint64) {
	issue := d.diagnoseLAN(ctx)
	if ctx.Err() != nil {
		return
	}
	d.direct.mu.Lock()
	changed := d.direct.lanGen == gen && d.direct.lan != issue
	if changed {
		d.direct.lan = issue
	}
	d.direct.mu.Unlock()
	if !changed {
		return
	}
	if issue.code != "" {
		d.opt.Logf("direct: %s: %s", issue.code, issue.msg)
	} else {
		d.opt.Logf("direct: this machine's listener answers on its LAN address")
	}
	d.mu.Lock()
	d.publishSnapshotLocked()
	d.mu.Unlock()
}
