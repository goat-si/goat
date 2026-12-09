package daemon

import (
	"context"
	"net"
	"net/netip"
	"slices"
	"strings"
	"sync/atomic"

	"github.com/goat-si/goat/apps/pen/internal/mesh"
)

// Only stable addresses go into the signed addrs record (owner decision 2026-11-30): a lineage keeps a fixed number of
// records, so an address that changes with the network would push names and host keys out. Tailscale's IPv6 range is
// its own; its IPv4 range is the shared 100.64.0.0/10, so an IPv4 address counts only on a Tailscale interface.
var (
	tailscaleV4 = netip.MustParsePrefix("100.64.0.0/10")
	tailscaleV6 = netip.MustParsePrefix("fd7a:115c:a1e0::/48")
)

// IfaceAddr is one interface address: the interface's name and MTU, the address, and what the interface's flags say
// about it. Loopback and PointToPoint are the flags of the same names; NoCarrier is an interface that is up but not
// running (an Ethernet cable out, Wi-Fi off, a bridge with no member), so nobody can reach its address. The zero value
// of each is an ordinary interface with a link, as tests write them.
type IfaceAddr struct {
	Name string
	MTU  int
	Addr netip.Addr

	Loopback, PointToPoint, NoCarrier bool
}

// sysIface is one interface as the OS lists it: its name, MTU, flags and address prefixes.
type sysIface struct {
	Name     string
	MTU      int
	Flags    net.Flags
	Prefixes []netip.Prefix
}

// interfaceAddrs lists this machine's interface addresses, or Options.InterfaceAddrs' (tests).
func (d *Daemon) interfaceAddrs() []IfaceAddr {
	if d.opt.InterfaceAddrs != nil {
		return d.opt.InterfaceAddrs()
	}
	ifaces, err := net.Interfaces()
	if err != nil {
		return nil
	}
	var sys []sysIface
	for _, ifc := range ifaces {
		addrs, err := ifc.Addrs()
		if err != nil {
			continue
		}
		s := sysIface{Name: ifc.Name, MTU: ifc.MTU, Flags: ifc.Flags}
		for _, a := range addrs {
			if p, err := netip.ParsePrefix(a.String()); err == nil {
				s.Prefixes = append(s.Prefixes, p)
			}
		}
		sys = append(sys, s)
	}
	return collectIfaceAddrs(sys)
}

// collectIfaceAddrs turns the OS's interface list into interface addresses: an interface that is down gives none, and
// each address carries its interface's loopback, point-to-point and no-carrier flags (FlagRunning unset on an
// interface that is up). On Windows the name is the adapter's friendly name ("Wi-Fi", "vEthernet (WSL)").
func collectIfaceAddrs(ifaces []sysIface) []IfaceAddr {
	var out []IfaceAddr
	for _, ifc := range ifaces {
		if ifc.Flags&net.FlagUp == 0 {
			continue
		}
		for _, p := range ifc.Prefixes {
			out = append(out, IfaceAddr{Name: ifc.Name, MTU: ifc.MTU, Addr: p.Addr().Unmap(),
				Loopback: ifc.Flags&net.FlagLoopback != 0, PointToPoint: ifc.Flags&net.FlagPointToPoint != 0,
				NoCarrier: ifc.Flags&net.FlagRunning == 0})
		}
	}
	return out
}

// tailscaleIface reports an interface Tailscale makes: tailscale0 (Linux), Tailscale (Windows), or on macOS a utunN with
// Tailscale's MTU of 1280 (other VPNs on macOS use utun too, with other MTUs; seen on mac-studio: utun10, MTU 1280).
func tailscaleIface(name string, mtu int) bool {
	n := strings.ToLower(name)
	return strings.HasPrefix(n, "tailscale") || strings.HasPrefix(n, "utun") && mtu == 1280
}

// tailscaleAddr reports a Tailscale address: in Tailscale's IPv6 range on a Tailscale interface (tailscaleIface), or in
// the shared IPv4 range on an interface named tailscale* or on a macOS utun with Tailscale's MTU that also holds a
// Tailscale IPv6 address (v6, by name). Neither range alone is enough: another VPN, a WSL or Hyper-V adapter or an
// ordinary NIC can hold an address in it without being reachable over the tailnet (fail closed).
func tailscaleAddr(a IfaceAddr, v6 map[string]bool) bool {
	if tailscaleV6.Contains(a.Addr) {
		return tailscaleIface(a.Name, a.MTU)
	}
	if !tailscaleV4.Contains(a.Addr) {
		return false
	}
	n := strings.ToLower(a.Name)
	return strings.HasPrefix(n, "tailscale") || tailscaleIface(a.Name, a.MTU) && v6[a.Name]
}

// advertisedEndpoints is what this node's addrs record should hold: its Tailscale addresses and Options.DirectAddrs
// that a backend listener serves (backendListeners), or on Windows that the tailscale serve route in front of the
// loopback backend covers (reachable, serve.go), each with that port, canonical and sorted, at most 8; none when
// nothing serves. A wildcard listener serves every address; a listener bound to one IP (a tailnet listener, a
// configured address) serves that IP only, so an address no listener serves is never advertised.
func (d *Daemon) advertisedEndpoints() []string {
	listeners := d.reachable()
	if len(listeners) == 0 {
		return nil
	}
	seen := map[string]bool{}
	var out []string
	add := func(ip netip.Addr) {
		ap, ok := serving(listeners, ip)
		if !ok {
			return
		}
		s := ap.String()
		if mesh.ValidAddr(s) && !seen[s] {
			seen[s] = true
			out = append(out, s)
		}
	}
	for _, s := range d.opt.DirectAddrs {
		if ip, err := netip.ParseAddr(s); err == nil {
			add(ip)
		}
	}
	// The settled Tailscale addresses (tailnetBindIPs as the tailnet watcher last applied them): never one on a
	// container or VM bridge, a veth pair or another VPN's interface, and never a passing interface read.
	for _, ip := range d.settledTailnet() {
		add(ip)
	}
	slices.Sort(out)
	if len(out) > 8 {
		out = out[:8]
	}
	return out
}

// stableAddrs is advertisedEndpoints: the stable addresses the addrs record holds.
func (d *Daemon) stableAddrs() []string { return d.advertisedEndpoints() }

// addrsFile keeps the list this node last signed and the mesh it signed it in, so a record a lineage's share evicted is
// not signed again for an unchanged list (the view no longer shows it), and a node that joined another mesh signs
// its list there.
const addrsFile = "addrs.json"

type signedAddrs struct {
	Mesh  string   `json:"mesh"`
	Addrs []string `json:"addrs"`
	// N is the signer counter of the record that carried Addrs, and Key its signer (a new key in the same mesh, after
	// a leave and a rejoin, starts afresh).
	N   uint64 `json:"n"`
	Key string `json:"key"`
}

func (d *Daemon) addrsLoop(ctx context.Context) {
	d.checkAddrs(ctx)
	d.every(ctx, d.opt.HostKeysEvery, func() { d.checkAddrs(ctx) })
}

// recordedAddrs is the list this node recorded as signed in mesh meshID (memory, else addrs.json), and whether that
// record is on file.
func (d *Daemon) recordedAddrs(meshID string) (rec signedAddrs, ok, onFile bool) {
	if m := d.addrsSigned; m != nil && m.Mesh == meshID && m.Key == d.selfKey() {
		return *m, true, d.addrsOnFile
	}
	var f signedAddrs
	if found, err := d.st.ReadJSON(addrsFile, &f); err == nil && found && f.Mesh == meshID && f.Key == d.selfKey() {
		d.addrsSigned, d.addrsOnFile = &f, true
		return f, true, true
	}
	return signedAddrs{}, false, false
}

// noteSignedAddrs remembers addrs as signed in meshID, in memory first, so a failed write cannot make a later check sign
// the same list again; a failed write is retried at the next check.
func (d *Daemon) noteSignedAddrs(meshID string, addrs []string, n uint64) {
	d.addrsSigned = &signedAddrs{Mesh: meshID, Addrs: append([]string{}, addrs...), N: n, Key: d.selfKey()}
	d.addrsOnFile = d.st.WriteJSON(addrsFile, *d.addrsSigned, 0o600) == nil
	if !d.addrsOnFile {
		d.opt.Logf("addrs: could not record the signed list; retrying at the next check")
	}
}

func sameAddrs(a, b []string) bool { return slices.Equal(a, b) || len(a) == 0 && len(b) == 0 }

// addrsPublished is the addrs record a node published, as its list and signer counter (counter 0: none): the view's
// latest, unless the record it recorded as signed (ok) is newer, which happens when the lineage's share evicted the
// newest record or all of them.
func addrsPublished(self mesh.Member, rec signedAddrs, ok bool) ([]string, uint64) {
	if ok && rec.N > self.AddrsN {
		return rec.Addrs, rec.N
	}
	return self.Addrs, self.AddrsN
}

// checkAddrs signs an addrs record when this node's stable addresses differ from what it published in this mesh, and
// pushes it. What it published is its latest addrs record: the view's, or the one it recorded as signed in this mesh
// when that is newer than the view's (the lineage's share evicted it, all of them or only the newest). Records are
// compared by their signer counter, so an empty record (a withdrawal) is told apart from none. A record is recorded
// on file only once mesh.json saved it, so one lost with an unsaved set is signed again after a restart; a recording
// whose write failed is retried here.
func (d *Daemon) checkAddrs(ctx context.Context) {
	if d.signAddrs() {
		d.viewChanged()
		d.refreshMDNS()
		d.pushAll(ctx)
	}
}

// signAddrs is checkAddrs' decision and signature, under addrsMu (the push runs after it, outside the lock).
func (d *Daemon) signAddrs() bool {
	d.addrsMu.Lock()
	defer d.addrsMu.Unlock()
	st := d.mesh() // one store: a join that swaps it meanwhile gets its own check
	self, member := st.View().Members[d.selfKey()]
	if !member {
		return false
	}
	meshID := st.MeshID
	want := d.stableAddrs()
	if d.addrsUnsaved && st == d.mesh() && d.saveMesh() == nil {
		// mesh.json now holds the record that its first save missed: it may be recorded.
		d.addrsUnsaved = false
		d.addrsOnFile = false
	}
	rec, ok, onFile := d.recordedAddrs(meshID)
	if ok && !onFile && !d.addrsUnsaved {
		d.noteSignedAddrs(meshID, rec.Addrs, rec.N) // retry the recording that failed
	}
	published, publishedN := addrsPublished(self, rec, ok)
	if publishedN > 0 && sameAddrs(want, published) || publishedN == 0 && len(want) == 0 {
		return false
	}
	r, err := st.Append(d.id, mesh.TypeAddrs, d.now().UnixMilli(), mesh.Fields{Addrs: want})
	if r == nil {
		d.opt.Logf("addrs: %v", err)
		return false
	}
	if err != nil {
		// Signed and in the view, but mesh.json did not save it: remembered for this run only, never on file, so a
		// restart that lost it signs again.
		d.opt.Logf("addrs: %v", err)
		d.addrsSigned, d.addrsOnFile, d.addrsUnsaved = &signedAddrs{Mesh: meshID, Addrs: append([]string{}, want...), N: r.B.N, Key: d.selfKey()}, false, true
		return true
	}
	d.addrsUnsaved = false
	d.noteSignedAddrs(meshID, want, r.B.N)
	return true
}

// dialLoopback lets direct candidates on loopback be dialed (tests only: a member's record never sends this node to
// its own loopback).
var dialLoopback atomic.Bool

// dialable reports whether a published address may be dialed: never loopback, link-local, multicast or unspecified,
// which would send this node's request to itself or its own link rather than to the member (the Noise check comes only
// after the HTTP upgrade).
func dialable(ip netip.Addr) bool {
	if ip.IsLoopback() {
		return dialLoopback.Load()
	}
	return !ip.IsUnspecified() && !ip.IsLinkLocalUnicast() && !ip.IsLinkLocalMulticast() &&
		!ip.IsInterfaceLocalMulticast() && !ip.IsMulticast()
}

// directURLs are member m's direct candidates: the client URLs of the dialable addresses in its addrs record.
func directURLs(m mesh.Member) []string {
	var out []string
	for _, a := range m.Addrs {
		if !mesh.ValidAddr(a) {
			continue
		}
		if ap, err := netip.ParseAddrPort(a); err == nil && dialable(ap.Addr()) {
			out = append(out, "ws://"+a)
		}
	}
	return out
}

// DirectClass names the address class of a direct candidate's URL (`ws://<ip:port>`) for a pipe's path line (contract
// "Exact dial and the ready line"): `tailscale` for Tailscale's ranges, `lan` for private, link-local and loopback
// addresses, `other` for anything else (an address configured for the listener, or a URL that does not parse).
func DirectClass(u string) string {
	ap, err := netip.ParseAddrPort(strings.TrimPrefix(u, "ws://"))
	if err != nil {
		return "other"
	}
	ip := ap.Addr().Unmap()
	switch {
	case tailscaleV4.Contains(ip) || tailscaleV6.Contains(ip):
		return "tailscale"
	case ip.IsPrivate() || ip.IsLinkLocalUnicast() || ip.IsLoopback():
		return "lan"
	}
	return "other"
}
