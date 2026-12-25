package daemon

import (
	"context"
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"net"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/login"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/session"
	"github.com/goat-si/goat/apps/pen/internal/stream"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// Client and pairing sessions (contract "Service clients") are closed by exactly one owner. Under d.mu the first party
// to find a session not closing claims it; only that owner closes the relay session and the local connection and then
// signals closed. Everyone else that needs the session gone waits on closed with no lock held. The commit and the
// identity line are written under the session's gate, which the owner takes before it closes, so no identity line is
// written after an owner finished. Lock order: l.gate, then d.mu, then serviceBook.mu; d.mu may read the view
// (meshMu, the store's mutex).

// clientAdmission is what message 1 of a session from a key that is not a member was admitted under: the registration
// whose list named the key.
type clientAdmission struct {
	reg  *serviceReg
	slot *phoneSlot
	hs   *handshake
	// inv is set for a service-pair handshake: the invite instance that answered its message 1.
	inv *serviceInvite
	// roam is set when slot was taken past phoneSlotsPerKey (reservePhoneOrRoamLocked): roamPhone settles it once the
	// handshake is confirmed.
	roam bool
	// accountVerified marks a same-account browser client admitted via a verified login.Assertion in message 1.
	accountVerified bool
	clientID        string
	// tempWeb marks an ephemeral temporary web session admitted via a verified TempWebGrantV1 in message 1.
	tempWeb *TempWebSession
}

// handshake is an admitted client or pairing handshake of a registration, tracked from before message 2 until its
// session is registered or refused, or its handshake fails (done closes then), so the registration's end and a list
// drop also close the ones whose key confirmation has not arrived and wait for the confirmed ones not yet registered.
// confirmed is guarded by serviceBook.mu.
type handshake struct {
	conn      relay.Conn
	key       string
	pairing   bool
	confirmed bool
	done      chan struct{}
}

// trackLocked records an admitted handshake on reg; serviceBook.mu is held.
func (reg *serviceReg) trackLocked(conn relay.Conn, key string, pairing bool) *handshake {
	hs := &handshake{conn: conn, key: key, pairing: pairing, done: make(chan struct{})}
	if reg.handshakes == nil {
		reg.handshakes = map[*handshake]struct{}{}
	}
	reg.handshakes[hs] = struct{}{}
	return hs
}

// handshakesLocked returns the connections of the matching handshakes that are not confirmed yet, to close, and the
// done signals of all matching ones, to wait for; serviceBook.mu is held.
func (reg *serviceReg) handshakesLocked(match func(*handshake) bool) (unconfirmed []relay.Conn, done []chan struct{}) {
	for hs := range reg.handshakes {
		if match(hs) {
			if !hs.confirmed {
				unconfirmed = append(unconfirmed, hs.conn)
			}
			done = append(done, hs.done)
		}
	}
	return unconfirmed, done
}

// confirmHandshake marks hs confirmed: from now on its session's own checks and close owner handle it.
func (b *serviceBook) confirmHandshake(hs *handshake) {
	b.mu.Lock()
	hs.confirmed = true
	b.mu.Unlock()
}

// leaveHandshake ends tracking hs: when its session is registered or refused (from then on the session's own close
// covers it), or when the goroutine that accepted it is done with it. A second call does nothing.
func (b *serviceBook) leaveHandshake(reg *serviceReg, hs *handshake) {
	b.mu.Lock()
	if _, tracked := reg.handshakes[hs]; !tracked {
		b.mu.Unlock()
		return
	}
	delete(reg.handshakes, hs)
	b.mu.Unlock()
	close(hs.done)
}

// closeHandshakes closes unconfirmed handshakes 4401 and waits until every handshake in done is finished.
func closeHandshakes(unconfirmed []relay.Conn, done []chan struct{}) {
	for _, c := range unconfirmed {
		c.Close(wire.CodeNotAdmitted)
	}
	for _, w := range done {
		<-w
	}
}

// memberOrRevoked reports a key that is, or was, a member of v: such a key is never a client.
func memberOrRevoked(v *mesh.View, key string) bool {
	if pub, err := ident.DecodeKey(key); err == nil {
		if _, member := v.MemberByNoise(pub); member {
			return true
		}
	}
	for _, m := range v.Revoked {
		if m.NoisePub == key {
			return true
		}
	}
	return false
}

// webAccountClientID derives the deterministic client id for a same-account verified browser Noise static key.
func webAccountClientID(remote []byte) string {
	sum := sha256.Sum256(remote)
	return "web-acct:" + hex.EncodeToString(sum[:8])
}

// verifySameAccountClientAssertion checks that a is a valid, unexpired login assertion signed by this mesh's
// bound account LoginKey, matching the bound account, binding remote's Noise static key, and not revoked.
func (d *Daemon) verifySameAccountClientAssertion(remote []byte, a *login.Assertion) (string, bool) {
	if a == nil || d.isAccountDeleting() {
		return "", false
	}
	v := d.view()
	b, ok := binding(v)
	if !ok {
		return "", false
	}
	if err := a.Check(b, d.now()); err != nil {
		return "", false
	}
	key := ident.B64.EncodeToString(remote)
	if a.A.NoisePub != key || memberOrRevoked(v, key) {
		return "", false
	}
	if _, revoked := v.Revoked[a.A.SignPub]; revoked {
		return "", false
	}
	if d.pending != nil && d.pending.isDenied(a.A.SignPub, d.now()) {
		return "", false
	}
	return webAccountClientID(remote), true
}

// admitClient decides on a kind 0x01 service stream from a key that is not a member, before message 2.
func (d *Daemon) admitClient(remote []byte, p session.Payload, conn relay.Conn) (clientAdmission, error) {
	// Mutually exclusive wire discriminator: NEVER accept both Assertion and TempWebGrant (C4 T6).
	if p.Assertion != nil && p.TempWebGrant != nil {
		return clientAdmission{}, errNotAdmitted
	}
	key := ident.B64.EncodeToString(remote)
	if p.Stream != "service" || !ValidServiceName(p.Name) || memberOrRevoked(d.view(), key) {
		return clientAdmission{}, errNotAdmitted
	}
	d.svc.mu.Lock()
	reg := d.svc.byName[p.Name]
	if reg == nil || reg.ended || reg.name != clientsService {
		d.svc.mu.Unlock()
		if p.Name == clientsService && (reg == nil || reg.ended) {
			// No live goat2 registration: GOAT on this machine is not running its Pen run right now. Passing, and
			// explained as such to a phone that asks (contract v1.15), never as "unlisted": the list ended with the
			// registration, so the node cannot say whether this key was on it.
			return clientAdmission{}, errUnregistered
		}
		return clientAdmission{}, errNotAdmitted
	}
	if _, listed := reg.clients[key]; listed {
		if p.TempWebGrant != nil {
			d.svc.mu.Unlock()
			return clientAdmission{}, errNotAdmitted
		}
		slot, ok := d.svc.reservePhoneOrRoamLocked(conn, key, d.phoneNow())
		if !ok {
			d.svc.mu.Unlock()
			return clientAdmission{}, errNoPhoneSlot
		}
		adm := clientAdmission{reg: reg, slot: slot, hs: reg.trackLocked(conn, key, false), roam: slot.over}
		d.svc.mu.Unlock()
		return adm, nil
	}
	if p.TempWebGrant != nil {
		d.svc.mu.Unlock()
		sess, ok := d.admitTempWeb(remote, p.TempWebGrant)
		if !ok {
			return clientAdmission{}, errNotAdmitted
		}
		d.svc.mu.Lock()
		defer d.svc.mu.Unlock()
		reg = d.svc.byName[p.Name]
		if reg == nil || reg.ended || reg.name != clientsService || memberOrRevoked(d.view(), key) {
			return clientAdmission{}, errNotAdmitted
		}
		slot, ok := d.svc.reservePhoneOrRoamLocked(conn, key, d.phoneNow())
		if !ok {
			return clientAdmission{}, errNoPhoneSlot
		}
		return clientAdmission{
			reg:     reg,
			slot:    slot,
			hs:      reg.trackLocked(conn, key, false),
			roam:    slot.over,
			tempWeb: &sess,
		}, nil
	}
	if p.Assertion == nil {
		if reg.gen > 0 && reg.vouched == reg.gen {
			// The program applied a list on this registration and vouched for it, and it does not name the key:
			// definite, explained to a phone that asks (contract v1.8). Before the first list (gen 0) the key may still
			// be on it; a list nobody vouched for may not be the program's own (an older program, or one that cannot
			// read its list of phones).
			d.svc.mu.Unlock()
			return clientAdmission{}, errUnlisted
		}
		d.svc.mu.Unlock()
		return clientAdmission{}, errNotAdmitted
	}
	d.svc.mu.Unlock()

	// Verify the same-account login assertion outside serviceBook.mu.
	clientID, ok := d.verifySameAccountClientAssertion(remote, p.Assertion)
	if !ok {
		return clientAdmission{}, errNotAdmitted
	}

	d.svc.mu.Lock()
	defer d.svc.mu.Unlock()
	reg = d.svc.byName[p.Name]
	if reg == nil || reg.ended || reg.name != clientsService || memberOrRevoked(d.view(), key) {
		return clientAdmission{}, errNotAdmitted
	}
	slot, ok := d.svc.reservePhoneOrRoamLocked(conn, key, d.phoneNow())
	if !ok {
		return clientAdmission{}, errNoPhoneSlot
	}
	return clientAdmission{
		reg:             reg,
		slot:            slot,
		hs:              reg.trackLocked(conn, key, false),
		roam:            slot.over,
		accountVerified: true,
		clientID:        clientID,
	}, nil
}

// admitPairing decides on a kind 0x03 service-pair handshake before message 2 (contract "Service invites"): the
// invite must be the live one of the registration holding the name, with budget left, and a phone slot must be free.
// It spends one answer of the budget with the slot and returns the invite's psk.
func (d *Daemon) admitPairing(remote []byte, p session.Payload, conn relay.Conn) (clientAdmission, []byte, error) {
	if !ValidServiceName(p.Name) || !validInviteID(p.Invite) {
		return clientAdmission{}, nil, errNotAdmitted
	}
	d.svc.mu.Lock()
	defer d.svc.mu.Unlock()
	now := d.now() // read under the lock, right before the expiry decision
	reg := d.svc.byName[p.Name]
	if reg == nil || reg.ended || reg.name != clientsService {
		return clientAdmission{}, nil, errNotAdmitted
	}
	inv := reg.invite
	if inv == nil || inv.id != p.Invite || inv.burned || !now.Before(inv.expires) || inv.budget < 1 {
		return clientAdmission{}, nil, errNotAdmitted
	}
	key := ident.B64.EncodeToString(remote)
	slot, ok := d.svc.reservePhoneLocked(conn, key)
	if !ok {
		return clientAdmission{}, nil, errNoPhoneSlot
	}
	if inv.budget--; inv.budget == 0 {
		reg.out.push(jsonLine(map[string]any{"t": "invite-exhausted", "id": inv.id}))
	}
	return clientAdmission{reg: reg, slot: slot, inv: inv, hs: reg.trackLocked(conn, key, true)}, inv.psk, nil
}

// listedAnywhere reports a key on any registration's list; such a key may not open an account session.
func (b *serviceBook) listedAnywhere(key string) bool {
	b.mu.Lock()
	defer b.mu.Unlock()
	for _, reg := range b.byName {
		if _, ok := reg.clients[key]; ok {
			return true
		}
	}
	return false
}

// registerClient records a confirmed client session if its registration is still current, still lists its key and
// the key is not a member or a revoked member.
func (d *Daemon) registerClient(l *live) bool {
	d.mu.Lock()
	defer d.mu.Unlock()
	if d.opt.ClientRegistering != nil {
		d.opt.ClientRegistering()
	}
	if l.inv == nil && memberOrRevoked(d.view(), l.remote) {
		return false
	}
	d.svc.mu.Lock()
	now := d.now() // read under the lock, right before the burn's expiry decision
	ok := !l.reg.ended && d.svc.byName[l.reg.name] == l.reg
	if l.inv == nil {
		if l.tempWeb != nil {
			ok = ok && !d.isAccountDeleting() && d.view().Account != nil &&
				d.tempWeb.isActive(l.tempWeb.SessionID, l.remote, now)
		} else if l.accountVerified {
			ok = ok && !d.isAccountDeleting() && d.view().Account != nil
		} else {
			_, listed := l.reg.clients[l.remote]
			ok = ok && listed
		}
	} else if inv := l.inv; ok && l.reg.invite == inv && !inv.burned && now.Before(inv.expires) {
		// The burn: one atomic step under serviceBook.mu (contract "Service invites").
		inv.burned = true
		l.reg.out.push(jsonLine(map[string]any{"t": "invite-burned", "id": inv.id}))
	} else {
		ok = false
	}
	if !ok {
		d.svc.mu.Unlock()
		return false
	}
	d.nextLive++
	l.k = d.nextLive
	// Published with its number under serviceBook.mu: a roaming handshake of the same key reads both there.
	d.svc.ownPhoneLocked(l.slot, l)
	d.svc.mu.Unlock()
	d.sessions[l.k] = l
	return true
}

// roamPhone settles the over-cap slot of a confirmed client handshake (reservePhoneOrRoamLocked): while the caps have no
// room for it, it closes a session of the key (4409, replaced by the phone's newer one) and the slot takes that one's
// place. Only a confirmed handshake gets here, so only the key's owner, never a replay of its message 1, closes one of
// its sessions. false (nothing closed): no session may make way any more, and the handshake is refused 4429 like any
// other over the caps.
func (d *Daemon) roamPhone(s *phoneSlot) bool {
	d.mu.Lock()
	d.svc.mu.Lock()
	settled := d.svc.settleOverLocked(s)
	var victim *live
	if !settled && !s.released {
		if victim = d.svc.roamVictimLocked(s, true, d.phoneNow()); victim != nil {
			claimLocked(victim)
			d.svc.replacesLocked(s, victim.slot)
		}
	}
	d.svc.mu.Unlock()
	d.mu.Unlock()
	if victim == nil {
		return settled
	}
	d.opt.Logf("phone slots: closing an older session of a listed phone for its new session")
	d.closeOwned(victim, wire.CodeReplaced)
	d.svc.mu.Lock()
	defer d.svc.mu.Unlock()
	return !s.over && !s.released
}

// claimLocked makes the caller the owner of l's close if nobody is; d.mu is held.
func claimLocked(l *live) bool {
	if l.closing {
		return false
	}
	l.closing = true
	return true
}

// closeOwned closes what an owner claimed: the local connection and the relay session, after any commit and identity
// line in progress; then it returns the session's phone slot and signals closed. The slot is held until here, so a
// session still closing keeps counting against the caps.
func (d *Daemon) closeOwned(l *live, code uint16) {
	if d.opt.ClientClosing != nil {
		d.opt.ClientClosing()
	}
	l.gate.Lock()
	if l.conn != nil {
		l.conn.Close()
	}
	l.sec.Close(code)
	l.gate.Unlock()
	if l.slot != nil {
		d.svc.releasePhone(l.slot)
	}
	if d.opt.ClientClosed != nil {
		d.opt.ClientClosed()
	}
	// The entry leaves d.sessions and closed is signalled in one step: a selector holding d.mu either finds the
	// session and waits on closed, or finds it gone after everything above finished.
	d.mu.Lock()
	delete(d.sessions, l.k)
	close(l.closed)
	d.mu.Unlock()
}

// closeLive closes l with code unless another owner already is (then that owner's code stands).
func (d *Daemon) closeLive(l *live, code uint16) {
	d.mu.Lock()
	won := claimLocked(l)
	d.mu.Unlock()
	if won {
		d.closeOwned(l, code)
	}
}

// closeAndWait closes the sessions mine claimed with 4401, then waits for every session in waits to be closed.
func (d *Daemon) closeAndWait(mine []*live, waits []chan struct{}) {
	for _, l := range mine {
		d.closeOwned(l, wire.CodeNotAdmitted)
	}
	for _, w := range waits {
		<-w
	}
}

// selectLocked claims the client sessions that match and collects every match's closed signal; d.mu is held.
func (d *Daemon) selectLocked(match func(*live) bool) (mine []*live, waits []chan struct{}) {
	for _, l := range d.sessions {
		if l.client && match(l) {
			if claimLocked(l) {
				mine = append(mine, l)
			}
			waits = append(waits, l.closed)
		}
	}
	return mine, waits
}

// endRegistration closes the client and pairing sessions admitted under reg with 4401 and the connections delivered
// to it, and returns once all of them are closed.
// It runs once, by whoever calls it first (the registration's own end or its replacement); every other caller waits
// for it, so every caller returns only once it finished. reg must have ended.
func (d *Daemon) endRegistration(reg *serviceReg) {
	d.svc.mu.Lock()
	first := !reg.endStarted
	reg.endStarted = true
	conns := reg.endConns
	var unconfirmed []relay.Conn
	var handshakes []chan struct{}
	if first {
		reg.endConns = nil
		// No handshake joins an ended registration, so this is all of them.
		unconfirmed, handshakes = reg.handshakesLocked(func(*handshake) bool { return true })
	}
	d.svc.mu.Unlock()
	if !first {
		if d.opt.RegistrationJoining != nil {
			d.opt.RegistrationJoining(reg.id)
		}
		<-reg.endDone
		return
	}
	if d.opt.RegistrationEnding != nil {
		d.opt.RegistrationEnding()
	}
	d.mu.Lock()
	mine, waits := d.selectLocked(func(l *live) bool { return l.reg == reg })
	d.mu.Unlock()
	for _, l := range mine {
		d.closeOwned(l, wire.CodeNotAdmitted)
	}
	closeAll(conns)
	for _, w := range waits {
		<-w
	}
	closeHandshakes(unconfirmed, handshakes)
	close(reg.endDone)
}

// liveLink is a client session as a stream link: its closes go through the session's single owner. When Splice's
// close wins the claim, it closes the relay session and leaves the local connection to serveClient, which knows
// from Splice's result whether the phone's stream reached the program whole.
type liveLink struct {
	d     *Daemon
	l     *live
	owned bool   // Splice's close won the claim; written and read on serveClient's goroutine only
	code  uint16 // the code it closed with
}

func (k *liveLink) Send(p []byte) error { return k.l.sec.Send(p) }
func (k *liveLink) Recv(ctx context.Context) ([]byte, error) {
	p, err := k.l.sec.Recv(ctx)
	if err == nil {
		k.l.activity.record()
	}
	return p, err
}
func (k *liveLink) Close(code uint16) error {
	k.d.mu.Lock()
	won := claimLocked(k.l)
	k.d.mu.Unlock()
	if won {
		k.owned, k.code = true, code
		k.l.sec.Close(code)
	}
	return nil
}

// serveClient delivers a confirmed client session to the program of the registration that admitted it.
func (d *Daemon) serveClient(ctx context.Context, sec *session.Secure, a clientAdmission) {
	l := &live{remote: ident.B64.EncodeToString(sec.RemoteStatic), sec: sec, client: true, reg: a.reg, inv: a.inv,
		slot: a.slot, accountVerified: a.accountVerified, clientID: a.clientID, tempWeb: a.tempWeb, closed: make(chan struct{}),
		activity: newClientActivity(d.phoneNow)}
	if !d.registerClient(l) {
		sec.Close(wire.CodeNotAdmitted)
		if a.slot != nil {
			d.svc.releasePhone(a.slot)
		}
		d.svc.leaveHandshake(a.reg, a.hs)
		return
	}
	// Registered: a list drop or registration end now finds the session itself and waits for its close.
	d.svc.leaveHandshake(a.reg, a.hs)
	defer d.closeLive(l, wire.CodeNormal)
	if !d.svc.acquire() {
		d.closeLive(l, wire.CodeCaps)
		return
	}
	held := true
	releaseSlot := func() {
		if held {
			held = false
			d.svc.release()
		}
	}
	defer releaseSlot()
	conn, err := d.deliverTo(ctx, l.reg, sec.RemoteStatic, l)
	if err != nil {
		d.logDelivery(l.reg, err)
		d.closeLive(l, wire.CodeOffline)
		return
	}
	defer conn.Close()
	defer d.svc.uncommit(l.reg, conn)
	releaseSlot()
	link := &liveLink{d: d, l: l}
	var spliceLink stream.Link = link
	if l.tempWeb != nil {
		spliceDone := make(chan struct{})
		defer close(spliceDone)
		d.spawn(func() { d.watchTempWebDeadline(ctx, l, spliceDone) })
		spliceLink = &tempWebLink{liveLink: link}
	}
	served := make(chan struct{})
	defer close(served)
	d.spawn(func() { d.watchGonePhone(l, served) })
	err = stream.Splice(ctx, spliceLink, programReader{conn, l.activity}, conn, conn.CloseWrite)
	if err == nil || stream.Delivered(err) {
		// The phone's stream reached the program up to its FIN: it may end normally (commitClient set a reset).
		conn.SetLinger(-1)
	}
	if link.owned {
		d.closeOwned(l, link.code)
	}
}

// commitClient commits a client delivery to l's registration and renders its identity line. It runs with l.gate held
// (the caller writes line 3 before releasing it) and fails once l is closing, the registration ended or was
// replaced, or the key is no longer listed or is now a member or a revoked member.
func (d *Daemon) commitClient(reg *serviceReg, tc net.Conn, l *live) ([]byte, error) {
	// Until Splice shows the phone's stream reached the program whole, every close of tc, by any owner or by the
	// registration's end, is a reset: the program never reads a cut stream as a complete one.
	if t, ok := tc.(*net.TCPConn); ok {
		t.SetLinger(0)
	}
	d.mu.Lock()
	defer d.mu.Unlock()
	if l.closing {
		return nil, failed(causeReplaced, errors.New("the client session is closing"))
	}
	v := d.view()
	if l.inv == nil && memberOrRevoked(v, l.remote) {
		return nil, failed(causeReplaced, errors.New("the client key is now a member's"))
	}
	d.svc.mu.Lock()
	var id string
	var listed bool
	if l.inv != nil {
		listed = true // a pairing session belongs to its burned invite, never to the list
	} else if l.tempWeb != nil {
		listed = !d.isAccountDeleting() && v.Account != nil &&
			d.tempWeb.isActive(l.tempWeb.SessionID, l.remote, d.now())
	} else if l.accountVerified {
		id = l.clientID
		listed = !d.isAccountDeleting() && v.Account != nil
	} else {
		var entry serviceClientEntry
		entry, listed = reg.clients[l.remote]
		id = entry.ID
	}
	current := !reg.ended && d.svc.byName[reg.name] == reg
	if listed && current {
		if reg.conns == nil {
			reg.conns = map[net.Conn]struct{}{}
		}
		reg.conns[tc] = struct{}{}
	}
	d.svc.mu.Unlock()
	if !listed || !current {
		return nil, failed(causeReplaced, errors.New("the client is no longer listed by a current registration"))
	}
	var j []byte
	var err error
	if l.inv != nil {
		sas := ident.B64.EncodeToString(session.PairSAS(l.sec.HandshakeHash))
		j, err = pairingIdentityLine(v.MeshID, d.nodeID, l.inv.id, l.remote, sas, reg.name)
	} else if l.tempWeb != nil {
		j, err = tempWebIdentityLine(v.MeshID, d.nodeID, l.tempWeb.SessionID, l.remote, l.tempWeb.Origin,
			l.tempWeb.ExpiresAtMs, l.tempWeb.IdleTimeoutMs, l.tempWeb.ApproverPhoneID, reg.name)
	} else {
		j, err = clientIdentityLine(v.MeshID, d.nodeID, id, l.remote, reg.name, l.accountVerified)
	}
	if err != nil {
		d.svc.uncommit(reg, tc)
		return nil, failed(causeMalformed, err)
	}
	l.conn = tc
	return j, nil
}

// dropClientsLocked claims the client sessions of reg whose keys list no longer names; d.mu is held.
func (d *Daemon) dropClientsLocked(reg *serviceReg, list map[string]serviceClientEntry) ([]*live, []chan struct{}) {
	return d.selectLocked(func(l *live) bool {
		if l.accountVerified {
			return false
		}
		if l.tempWeb != nil {
			if l.reg != reg {
				return false
			}
			for _, entry := range list {
				if entry.ID == l.tempWeb.ApproverPhoneID {
					return false
				}
			}
			return true
		}
		_, kept := list[l.remote]
		return l.reg == reg && l.inv == nil && !kept
	})
}

// closeAccountVerifiedClients closes every live same-account browser client session with 4401 (used on unbind).
func (d *Daemon) closeAccountVerifiedClients() {
	d.mu.Lock()
	mine, waits := d.selectLocked(func(l *live) bool { return l.accountVerified })
	d.mu.Unlock()
	d.closeAndWait(mine, waits)
}

// closeTempWebClients closes every live temporary web session matching match (or all when match is nil) with 4401.
func (d *Daemon) closeTempWebClients(match func(*TempWebSession) bool) int {
	d.mu.Lock()
	mine, waits := d.selectLocked(func(l *live) bool {
		if l.tempWeb == nil {
			return false
		}
		if match == nil {
			return true
		}
		return match(l.tempWeb)
	})
	d.mu.Unlock()
	d.closeAndWait(mine, waits)
	return len(waits)
}
