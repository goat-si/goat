package daemon

import (
	"net/netip"
	"slices"

	"github.com/goat-si/goat/apps/pen/internal/directaddrs"
	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/relays"
	"github.com/goat-si/goat/apps/pen/internal/session"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// addrsAdmission is what an addrs handshake was admitted under: the goat2 registration whose list named the key, and
// the phone slot it holds until its session ends.
type addrsAdmission struct {
	reg  *serviceReg
	slot *phoneSlot
}

// admitAddrs decides on a kind 0x01 addrs stream before message 2 (contract "Direct addresses", v1.5): only a key the
// current goat2 registration lists, that is not a member or a revoked member, and only with a free phone slot. A
// member, an unlisted key or any other caller gets 4401, as from a node older than 1.5, so it learns nothing; a listed
// key that finds no free slot gets 4429 and asks again later.
func (d *Daemon) admitAddrs(remote []byte, conn relay.Conn) (addrsAdmission, error) {
	key := ident.B64.EncodeToString(remote)
	if memberOrRevoked(d.view(), key) {
		return addrsAdmission{}, errNotAdmitted
	}
	d.svc.mu.Lock()
	defer d.svc.mu.Unlock()
	reg := d.svc.byName[clientsService]
	if reg == nil || reg.ended {
		return addrsAdmission{}, errNotAdmitted
	}
	if _, listed := reg.clients[key]; !listed {
		return addrsAdmission{}, errNotAdmitted
	}
	slot, ok := d.svc.reservePhoneLocked(conn, key)
	if !ok {
		return addrsAdmission{}, errNoPhoneSlot
	}
	return addrsAdmission{reg: reg, slot: slot}, nil
}

// addrsStillListed checks again after the key confirmation: the registration that admitted the key is still the
// current one, still lists it, and the key is still neither a member nor a revoked member.
func (d *Daemon) addrsStillListed(a addrsAdmission, key string) bool {
	if memberOrRevoked(d.view(), key) {
		return false
	}
	d.svc.mu.Lock()
	defer d.svc.mu.Unlock()
	if a.reg.ended || d.svc.byName[a.reg.name] != a.reg {
		return false
	}
	_, listed := a.reg.clients[key]
	return listed
}

// serveAddrs answers a confirmed addrs session with this node's direct candidates in one record and closes it with
// 1000; the session's phone slot is returned by the caller.
func (d *Daemon) serveAddrs(sec *session.Secure, a addrsAdmission) {
	if !d.addrsStillListed(a, ident.B64.EncodeToString(sec.RemoteStatic)) {
		sec.Close(wire.CodeNotAdmitted)
		return
	}
	rec, err := directaddrs.EncodeWithRelays(d.directCandidates(), relays.Allowed(d.relayPlan().mesh()))
	if err != nil {
		d.opt.Logf("addrs: %v", err)
		sec.Close(wire.CodeOffline)
		return
	}
	if err := sec.Send(rec); err != nil {
		return
	}
	sec.Close(wire.CodeNormal)
}

// directCandidates is what a paired phone may dial this node on: the addrs record's addresses (Tailscale and
// Options.DirectAddrs) and this machine's private-network addresses as the mDNS advertisement picks them, without
// link-local ones (a candidate carries no zone), each with the direct listener's port; canonical, sorted, at most
// directaddrs.MaxAddrs. None when no listener runs, and a listener bound to one IP gives only that IP.
func (d *Daemon) directCandidates() []string {
	ap, err := netip.ParseAddrPort(d.DirectAddr())
	if err != nil || ap.Port() == 0 {
		return nil
	}
	bound := ap.Addr().Unmap()
	seen := map[string]bool{}
	var out []string
	add := func(s string) {
		if directaddrs.ValidAddr(s) && !seen[s] {
			seen[s] = true
			out = append(out, s)
		}
	}
	for _, s := range d.stableAddrs() {
		add(s)
	}
	for _, a := range d.interfaceAddrs() {
		ip := a.Addr.WithZone("").Unmap()
		if !mdnsPrivateAddr(ip) || ip.IsLinkLocalUnicast() || !bound.IsUnspecified() && ip != bound {
			continue
		}
		add(netip.AddrPortFrom(ip, ap.Port()).String())
	}
	slices.Sort(out)
	if len(out) > directaddrs.MaxAddrs {
		out = out[:directaddrs.MaxAddrs]
	}
	return out
}
