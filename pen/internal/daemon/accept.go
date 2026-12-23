package daemon

import (
	"context"
	"errors"
	"net"
	"strconv"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/directaddrs"
	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/session"
	"github.com/goat-si/goat/apps/pen/internal/stream"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

const meshSessionTimeout = 2 * time.Minute

var errNotAdmitted = &relay.CloseError{Code: wire.CodeNotAdmitted}

// errUnlisted refuses a key the current goat2 registration's applied list does not name: 4401, explained in message 2
// to a phone that asks (contract "Service clients", v1.8).
var errUnlisted = &session.Refusal{Reason: session.RefusedUnlisted}

// errUnregistered refuses a client of the goat2 service while no goat2 registration is live (GOAT quit, crashed, is
// updating or restarting): 4401, explained in message 2 to a phone that asks as passing (contract "Service clients",
// v1.15), so the phone retries instead of offering to pair again.
var errUnregistered = &session.Refusal{Reason: session.RefusedUnregistered}

func (d *Daemon) acceptLoop(ctx context.Context) {
	for {
		var c relay.Conn
		select {
		case c = <-d.accept:
		case <-ctx.Done():
			return
		}
		d.spawn(func() { d.handleOpen(ctx, c) })
	}
}

// admit is the responder's decision after message 1 (contract "Admission").
func (d *Daemon) admit(kind byte, remote []byte, p session.Payload) ([]byte, error) {
	if d.joiningOut.Load() != 0 && (kind == session.KindJoin || kind == session.KindAccount) {
		// An outgoing code join is replacing this node's one-member mesh: nobody joins the old one meanwhile.
		return nil, errNotAdmitted
	}
	switch kind {
	case session.KindSession:
		m, ok := d.view().MemberByNoise(remote)
		if !ok {
			return nil, errNotAdmitted
		}
		if d.revocations != nil && d.revocations.IsRevoked("", "", m.NodeID, time.Time{}) {
			return nil, errNotAdmitted
		}
		switch p.Stream {
		case "tcp":
			if p.Port < 1 || p.Port > 65535 {
				return nil, errNotAdmitted
			}
		case "mesh", accountRoomKeyStream:
		case "service":
			if !ValidServiceName(p.Name) {
				return nil, errNotAdmitted
			}
		default:
			return nil, errNotAdmitted
		}
		return nil, nil
	case session.KindJoin:
		if p.Stream != "join" {
			return nil, errNotAdmitted
		}
		inv, ok := d.inviteBook().Lookup(p.Invite, d.now())
		if !ok || !inv.Subject.AdmitsNoise(remote) {
			return nil, errNotAdmitted
		}
		return session.JoinPSK(inv.Secret, d.nodeID, d.id.NoisePub)
	case session.KindAccount:
		if p.Stream == "account" && ident.ValidName(p.Name) {
			return nil, nil
		}
		if p.Stream == "account-phone" && len(p.Name) <= 64 {
			return nil, nil
		}
		return nil, errNotAdmitted
	}
	return nil, errNotAdmitted
}

func (d *Daemon) handleOpen(ctx context.Context, c relay.Conn) {
	var slot *acctSlot
	var client *clientAdmission
	var addrs *addrsAdmission
	var codeJoin *codeJoinRequest
	admit := func(kind byte, remote []byte, p session.Payload) ([]byte, error) {
		if _, rdv := c.(rendezvousConn); rdv && (kind != session.KindSession || p.Stream != "join-code") {
			// A rendezvous carries code joins only (codejoin_relay.go).
			return nil, errNotAdmitted
		}
		if kind == session.KindSession && p.Stream == "join-code" {
			var err error
			codeJoin, err = d.reserveCodeJoin(remote, p.Name, c)
			return nil, err
		}
		if kind == session.KindJoin && p.Stream == "service-pair" {
			a, psk, err := d.admitPairing(remote, p, c)
			if err == nil {
				client = &a
			}
			return psk, err
		}
		if kind == session.KindSession && p.Stream == directaddrs.Stream {
			a, err := d.admitAddrs(remote, c)
			if err == nil {
				addrs = &a
			}
			return nil, err
		}
		if _, member := d.view().MemberByNoise(remote); kind == session.KindSession && !member {
			a, err := d.admitClient(remote, p, c)
			if err == nil {
				client = &a
			}
			return nil, err
		}
		if kind == session.KindAccount && p.Stream == "account" && d.svc.listedAnywhere(ident.B64.EncodeToString(remote)) {
			return nil, errNotAdmitted
		}
		psk, err := d.admit(kind, remote, p)
		if err != nil || kind != session.KindAccount || p.Stream != "account" {
			return psk, err
		}
		slot, err = d.reserveAccount(c)
		return nil, err
	}
	hctx := ctx
	if d.opt.HandshakeContext != nil {
		hctx = d.opt.HandshakeContext(ctx)
	}
	sec, err := session.Respond(hctx, c, d.id, d.nodeID, admit)
	if err == nil {
		defer d.trackSession(sec)()
	}
	if codeJoin != nil {
		defer d.removeCodeJoin(codeJoin)
		if err == nil {
			d.serveCodeJoin(ctx, sec, codeJoin)
		}
		return
	}
	if addrs != nil {
		// Taken before message 2 and held until the answer is sent (or the handshake failed).
		defer d.svc.releasePhone(addrs.slot)
		if err == nil {
			// A listed client's key, admitted on this node's terms: a direct listener gives the token back.
			if a, ok := c.(interface{ Authenticated() }); ok {
				a.Authenticated()
			}
			d.serveAddrs(sec, *addrs)
		}
		return
	}
	if client != nil {
		// Tracked on its registration until serveClient registers or refuses its session, or, for a handshake that
		// fails, until this goroutine is done with it (deferred first, so it runs last).
		defer d.svc.leaveHandshake(client.reg, client.hs)
		if err == nil {
			d.svc.confirmHandshake(client.hs)
			if d.opt.ClientConfirmed != nil {
				d.opt.ClientConfirmed()
			}
			if client.roam && !d.roamPhone(client.slot) {
				// Confirmed past the key's cap and no older session of the key is left on another path: busy, like
				// any handshake over the cap.
				sec.Close(wire.CodeCaps)
				err = errNoPhoneSlot
			}
		}
	}
	if err != nil && client != nil && client.slot != nil {
		// Taken before message 2; a handshake that did not confirm returns it here. A confirmed session's slot is
		// returned by serveClient or by the owner of its close.
		d.svc.releasePhone(client.slot)
	}
	if slot != nil {
		defer d.releaseAccount(slot)
	}
	if err != nil {
		return
	}
	if slot == nil {
		// Confirmed, and not an account session (which any key may open): its key is one this node admits, so a
		// direct listener gives the socket's handshake token back (relay.directConn.Authenticated).
		if a, ok := c.(interface{ Authenticated() }); ok {
			a.Authenticated()
		}
	}
	if client != nil {
		if d.opt.ClientEnded != nil {
			defer d.opt.ClientEnded()
		}
		d.serveClient(ctx, sec, *client)
		return
	}
	switch sec.Payload.Stream {
	case "tcp", "mesh", "service", accountRoomKeyStream:
		// The peer may have been revoked between message 1 and its confirmation.
		l := &live{remote: ident.B64.EncodeToString(sec.RemoteStatic), sec: sec}
		k, ok := d.register(l)
		if !ok {
			sec.Close(wire.CodeNotAdmitted)
			return
		}
		defer d.unregister(k)
		d.offline.ForgetPeer(l.remote)
		d.markSeen(sec.RemoteStatic, true, relayOf(c))
		d.noteMemberRelay(relayOf(c))
		switch sec.Payload.Stream {
		case "tcp":
			d.serveTCP(ctx, sec, relayOf(c))
		case "service":
			d.serveService(ctx, sec, relayOf(c))
		case accountRoomKeyStream:
			d.serveAccountRoomKey(ctx, sec)
		default:
			d.serveMesh(ctx, sec, l)
		}
	case "join":
		d.serveJoin(ctx, sec)
	case "account":
		d.serveAccount(ctx, sec, slot, observedRemoteAddr(c))
	case "account-phone":
		d.serveAccountPhone(ctx, sec)
	default:
		sec.Close(wire.CodeNotAdmitted)
	}
}

// relayOf is the relay whose uplink carried c.
func relayOf(c relay.Conn) string {
	if r, ok := c.(interface{ Relay() string }); ok {
		return r.Relay()
	}
	return ""
}

func observedRemoteAddr(c relay.Conn) string {
	if ra, ok := c.(interface{ RemoteAddr() net.Addr }); ok {
		if addr := ra.RemoteAddr(); addr != nil {
			if s := sanitizeIPRegion(addr.String()); s != "" {
				return s
			}
		}
	}
	if r := relayOf(c); r != "" {
		return sanitizeIPRegion(r)
	}
	return ""
}

func (d *Daemon) serveTCP(ctx context.Context, sec *session.Secure, relayURL string) {
	var dialer net.Dialer
	dctx, cancel := context.WithTimeout(ctx, 10*time.Second)
	conn, err := dialer.DialContext(dctx, "tcp", net.JoinHostPort("127.0.0.1", strconv.Itoa(sec.Payload.Port)))
	cancel()
	if err != nil {
		sec.Close(wire.CodeOffline)
		return
	}
	tc := conn.(*net.TCPConn)
	defer tc.Close()
	if err := stream.Splice(ctx, d.meterAccepted(sec, relayURL), tc, tc, tc.CloseWrite); err != nil && !stream.Delivered(err) {
		// The peer's stream stopped short of its FIN: the service reads a reset, not a clean end.
		tc.SetLinger(0)
	}
}

func (d *Daemon) serveMesh(ctx context.Context, sec *session.Secure, l *live) {
	ctx, cancel := context.WithTimeout(ctx, meshSessionTimeout)
	defer cancel()
	merged := func(added []*mesh.Record) error {
		// Records on this session that remove its own peer: keep it open until our done so the
		// peer learns its push was taken. Every other session of a revoked key closes at once.
		if d.carriesPeerRevoke(sec.RemoteStatic, added) {
			d.mu.Lock()
			l.deferred = true
			d.mu.Unlock()
		}
		return d.onMerged(added)
	}
	if err := mesh.SyncRespondAs(ctx, sec, d.mesh(), merged, d.helloFrom(sec.RemoteStatic), d.announce()); err != nil {
		if relay.CodeOf(err) == 0 {
			sec.Close(wire.CodeTimeout)
		}
		return
	}
	code := wire.CodeNormal
	if _, ok := d.view().MemberByNoise(sec.RemoteStatic); !ok {
		code = wire.CodeNotAdmitted
	}
	sec.Close(code)
}

// serveJoinLink wraps the link a join is served on; tests make it fail after the admit.
var serveJoinLink = func(l mesh.Link) mesh.Link { return l }

func (d *Daemon) serveJoin(ctx context.Context, sec *session.Secure) {
	if d.isAccountDeleting() {
		sec.Close(wire.CodeNotAdmitted)
		return
	}
	// This node is leaving its one-member mesh for another one (code join): nobody joins the old one. The flag is read
	// before waiting on admitMu, so an admission never waits on a joiner that itself waits on a peer (two nodes joining
	// each other both refuse at once instead of waiting on each other).
	if d.joiningOut.Load() != 0 {
		sec.Close(wire.CodeNotAdmitted)
		return
	}
	d.admitMu.Lock()
	defer d.admitMu.Unlock()
	if d.joiningOut.Load() != 0 {
		sec.Close(wire.CodeNotAdmitted)
		return
	}
	ctx, cancel := context.WithTimeout(ctx, meshSessionTimeout)
	defer cancel()
	inviteID := sec.Payload.Invite
	joiner := ident.B64.EncodeToString(sec.RemoteStatic)
	member, err := mesh.ServeJoin(ctx, serveJoinLink(sec), sec.RemoteStatic, mesh.Admission{
		ID: d.id, Store: d.mesh(), Invites: d.inviteBook(), InviteID: inviteID, Now: d.now,
		// The other members hear of the joiner before its join returns.
		OnAdmit: func(*mesh.Record) {
			d.viewChanged()
			var others []mesh.Member
			for _, m := range d.view().SortedMembers() {
				if m.NoisePub != joiner {
					others = append(others, m)
				}
			}
			d.pushTo(ctx, others)
		},
	})
	var burned *mesh.BurnedError
	switch {
	case err == nil:
		d.opt.Logf("admitted %s (%s)", member.Name, member.NodeID)
		d.tellWaiter(inviteID, joinOutcome{member: member, delivered: true})
		sec.Close(wire.CodeNormal)
	case errors.As(err, &burned):
		// The invite is used up: its waiter hears whom it admitted, or that it admitted nobody, never that it expired.
		d.opt.Logf("join: %v", err)
		d.tellWaiter(inviteID, joinOutcome{member: burned.Member})
	default:
		d.opt.Logf("join: %v", err)
	}
}

// joinOutcome is what a join tells the caller waiting on its invite: delivered when the joiner got the set; otherwise
// the invite was burned and member, when not nil, was admitted all the same.
type joinOutcome struct {
	member    *mesh.Member
	delivered bool
}

func (d *Daemon) tellWaiter(inviteID string, o joinOutcome) {
	d.mu.Lock()
	defer d.mu.Unlock()
	if ch := d.inviteWait[inviteID]; ch != nil {
		select {
		case ch <- o:
		default:
		}
		delete(d.inviteWait, inviteID)
	}
}

// carriesPeerRevoke reports whether a batch merged on a peer's own session holds that peer's revoke:
// a revoke naming it, or a compromised revoke after which it is no longer a member. A revoke that
// arrived on another session does not count, so this session still closes at once.
func (d *Daemon) carriesPeerRevoke(peerNoise []byte, added []*mesh.Record) bool {
	v := d.view()
	if _, member := v.MemberByNoise(peerNoise); member {
		return false
	}
	peer := ""
	noise := ident.B64.EncodeToString(peerNoise)
	for k, m := range v.Revoked {
		if m.NoisePub == noise {
			peer = k
		}
	}
	for _, r := range added {
		if r.B.Type != mesh.TypeRevoke {
			continue
		}
		if r.B.Compromised != nil && *r.B.Compromised {
			return true
		}
		for _, s := range r.B.Subjects {
			if s == peer {
				return true
			}
		}
	}
	return false
}
