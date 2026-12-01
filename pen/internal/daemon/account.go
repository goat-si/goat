package daemon

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"runtime"
	"slices"
	"sort"
	"strings"
	"sync"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/login"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/session"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// MaxAccountSessions caps concurrent kind 0x04 sessions on a member.
const MaxAccountSessions = 4

// accountRefreshTimeout bounds the sync with the other members before a Google admit is decided; the
// joiner waits for the answer meanwhile.
const accountRefreshTimeout = 5 * time.Second

// acctSlot is one running kind 0x04 session; asserted ones are no longer evictable.
type acctSlot struct {
	conn     relay.Conn
	asserted bool
}

var errCaps = &relay.CloseError{Code: wire.CodeCaps}

// reserveAccount counts a kind 0x04 session; a fifth evicts the oldest that sent no assertion (4429).
func (d *Daemon) reserveAccount(c relay.Conn) (*acctSlot, error) {
	d.mu.Lock()
	var victim *acctSlot
	if len(d.acct) >= MaxAccountSessions {
		for i, s := range d.acct {
			if !s.asserted {
				victim = s
				d.acct = append(d.acct[:i:i], d.acct[i+1:]...)
				break
			}
		}
		if victim == nil {
			d.mu.Unlock()
			return nil, errCaps
		}
	}
	slot := &acctSlot{conn: c}
	d.acct = append(d.acct, slot)
	d.mu.Unlock()
	if victim != nil {
		victim.conn.Close(wire.CodeCaps)
	}
	return slot, nil
}

func (d *Daemon) releaseAccount(slot *acctSlot) {
	d.mu.Lock()
	defer d.mu.Unlock()
	for i, s := range d.acct {
		if s == slot {
			d.acct = append(d.acct[:i:i], d.acct[i+1:]...)
			return
		}
	}
}

// binding is the view's account binding in login form.
func binding(v *mesh.View) (login.Binding, bool) {
	if v.Account == nil {
		return login.Binding{}, false
	}
	a := v.Account
	return login.Binding{LoginURL: a.LoginURL, Key: login.Key{Kid: a.LoginKey.Kid, Pub: a.LoginKey.Pub}, Sub: a.Sub}, true
}

// checkAssertion is a member's decision on an account joiner's assertion (contract "Account join").
func (d *Daemon) checkAssertion(raw json.RawMessage, v *mesh.View) (mesh.Claim, error) {
	if d.accountDeleting.Load() {
		return mesh.Claim{}, errors.New("account deletion is in progress")
	}
	b, ok := binding(v)
	if !ok {
		return mesh.Claim{}, errors.New("this mesh is not bound to a Google account")
	}
	var a login.Assertion
	if err := json.Unmarshal(raw, &a); err != nil {
		return mesh.Claim{}, errors.New("malformed assertion")
	}
	if err := a.Check(b, d.now()); err != nil {
		return mesh.Claim{}, err
	}
	if _, gone := v.Revoked[a.A.SignPub]; gone {
		return mesh.Claim{}, errors.New("this key was revoked")
	}
	if d.pending.isDenied(a.A.SignPub, d.now()) {
		return mesh.Claim{}, errors.New("a member denied this machine; it may ask again after 24 hours")
	}
	return mesh.Claim{SignPub: a.A.SignPub, NoisePub: a.A.NoisePub, Email: a.A.Email, Sub: a.A.Sub, Hash: a.Hash(), Kid: b.Key.Kid, Issuer: b.LoginURL}, nil
}

// queueRequest keeps an account join while the mesh is locked.
func (d *Daemon) queueRequest(card *mesh.Card, c mesh.Claim) (string, error) {
	noise, err := ident.DecodeKey(card.C.NoisePub)
	if err != nil {
		return "", err
	}
	fp := ident.Fingerprint(noise)
	p := Pending{ID: fp[:9], Fingerprint: fp, Name: card.C.Name, NodeID: card.C.NodeID, SignPub: card.C.SignPub,
		Email: c.Email, Sub: c.Sub, Kid: c.Kid, Issuer: c.Issuer, Assertion: c.Hash, At: d.now().UnixMilli(), Card: card}
	if err := d.pending.add(p, d.now()); err != nil {
		return "", err
	}
	d.opt.Logf("queued %s (%s, %s); approve with: goat2-pen approve '%s'", p.Name, p.Email, fp, fp)
	return p.ID, nil
}

func (d *Daemon) serveAccount(ctx context.Context, sec *session.Secure, slot *acctSlot) {
	ctx, cancel := context.WithTimeout(ctx, meshSessionTimeout)
	defer cancel()
	joiner := ident.B64.EncodeToString(sec.RemoteStatic)
	res, err := mesh.ServeAccount(ctx, sec, sec.RemoteStatic, mesh.AccountAdmission{
		ID: d.id, Store: d.mesh(), Now: d.now, Wait: d.opt.AccountWait,
		Asserted: func() {
			d.mu.Lock()
			slot.asserted = true
			d.mu.Unlock()
		},
		Check: d.checkAssertion,
		Queue: d.queueRequest,
		Refresh: func() {
			rctx, cancel := context.WithTimeout(ctx, accountRefreshTimeout)
			defer cancel()
			var others []mesh.Member
			for _, m := range d.view().SortedMembers() {
				if m.NoisePub != joiner {
					others = append(others, m)
				}
			}
			d.pushTo(rctx, others)
			d.viewChanged()
		},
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
	if err != nil {
		d.opt.Logf("account join: %v", err)
		return
	}
	if res.Admitted != nil {
		d.opt.Logf("admitted %s (%s) via Google %s", res.Admitted.Name, res.Admitted.NodeID, res.Admitted.Email)
		sec.Close(wire.CodeNormal)
	}
}

// ApproveResult is what approve answers.
type ApproveResult struct {
	Member  mesh.Member  `json:"member"`
	Results []PushResult `json:"results"`
}

var beforeAccountAdmit func()

// approve admits a queued request (by full fingerprint, or an id one request matches).
func (d *Daemon) approve(ctx context.Context, arg string) (ApproveResult, error) {
	p, err := d.pending.find(arg, d.now())
	if err != nil {
		return ApproveResult{}, err
	}
	if p.Issuer == "" || p.Kid == "" {
		return ApproveResult{}, errors.New("this request was queued by an older pen and does not say which login service and key it signed in with; on the new machine run goat2-pen login again, then approve the new request")
	}
	sameBinding := func(v *mesh.View) error {
		a := v.Account
		if a == nil || a.Sub != p.Sub || a.LoginURL != p.Issuer || a.LoginKey.Kid != p.Kid {
			return errors.New("the mesh is no longer bound to the account, login service and key this request signed in with; on the new machine run goat2-pen login again")
		}
		return nil
	}
	v := d.view()
	if err := sameBinding(v); err != nil {
		return ApproveResult{}, err
	}
	if _, gone := v.Revoked[p.SignPub]; gone {
		return ApproveResult{}, errors.New("this key was revoked")
	}
	if beforeAccountAdmit != nil {
		beforeAccountAdmit()
	}
	// The binding is checked again with the signature, under the store's lock: an unbind or a
	// rebind to another account, login service or key merged since the request was queued refuses it.
	m, err := mesh.AdmitAccount(d.id, d.mesh(), p.Card, mesh.Claim{SignPub: p.SignPub, NoisePub: p.Card.C.NoisePub, Email: p.Email, Hash: p.Assertion}, d.now(), func(v *mesh.View) error {
		if err := sameBinding(v); err != nil {
			return err
		}
		if _, gone := v.Revoked[p.SignPub]; gone {
			return errors.New("this key was revoked")
		}
		return nil
	})
	if errors.Is(err, mesh.ErrNotMember) {
		return ApproveResult{}, errors.New("this machine is not a member of the mesh, so its approval would not count; approve on a current member (goat2-pen ls there shows the request once the joiner asks it)")
	}
	if err != nil {
		return ApproveResult{}, err
	}
	if err := d.pending.remove(p, false, d.now()); err != nil {
		return ApproveResult{}, err
	}
	d.viewChanged()
	return ApproveResult{Member: m.Member, Results: d.pushAll(ctx)}, nil
}

// deny drops a queued request and refuses its key for 24 hours.
func (d *Daemon) deny(arg string) (Pending, error) {
	p, err := d.pending.find(arg, d.now())
	if err != nil {
		return Pending{}, err
	}
	return p, d.pending.remove(p, true, d.now())
}

// requireV11 syncs with every member and refuses unless each announced pen 1.1 in its latest hello
// (kept in versions.json; a member that came back older announces that and counts as older).
// Contract "Mesh records": v1.0 nodes reject account and lock records and would stall.
func (d *Daemon) requireV11(ctx context.Context, what string) error {
	d.pushAll(ctx)
	v := d.view()
	d.mu.Lock()
	var missing []string
	for _, m := range v.SortedMembers() {
		if v := d.versions[m.NoisePub]; m.NodeID != d.nodeID && v != mesh.Version && v != mesh.VersionShared {
			missing = append(missing, m.Name)
		}
	}
	d.mu.Unlock()
	if len(missing) > 0 {
		return fmt.Errorf("every member must run pen 1.1 before %s; these have not announced 1.1 (older, or never online since joining): %s", what, strings.Join(missing, ", "))
	}
	return nil
}

// bindAccount signs an account record (nil unbinds) and pushes it, once every member runs pen 1.1.
func (d *Daemon) bindAccount(ctx context.Context, acct *mesh.Account) ([]PushResult, error) {
	cur := d.view().Account
	if acct == nil && cur == nil || acct != nil && cur != nil && *acct == *cur {
		return nil, nil
	}
	if err := d.requireV11(ctx, "the mesh's account binding changes"); err != nil {
		return nil, err
	}
	if _, err := d.mesh().Append(d.id, mesh.TypeAccount, d.now().UnixMilli(), mesh.Fields{Bind: acct}); err != nil {
		return nil, err
	}
	d.viewChanged()
	return d.pushAll(ctx), nil
}

// setLock signs a lock record and pushes it, once every member runs pen 1.1.
func (d *Daemon) setLock(ctx context.Context, on bool) ([]PushResult, error) {
	if d.view().Locked == on {
		return nil, nil
	}
	if err := d.requireV11(ctx, "lock mode changes"); err != nil {
		return nil, err
	}
	if _, err := d.mesh().Append(d.id, mesh.TypeLock, d.now().UnixMilli(), mesh.Fields{On: on}); err != nil {
		return nil, err
	}
	d.viewChanged()
	if d.view().Locked != on {
		return nil, errors.New("the lock record had no effect (a lock signed elsewhere is not in its past yet; sync and try again)")
	}
	return d.pushAll(ctx), nil
}

// forgetRevoked tells the login service to drop keys this view revokes (contract "Login service").
// A compromised revoke of the binding's signer drops the binding itself, so the old one is used.
func (d *Daemon) forgetRevoked(old, v *mesh.View) {
	if old == nil {
		return
	}
	b, ok := binding(v)
	if !ok {
		b, ok = binding(old)
	}
	if !ok {
		return
	}
	var gone []string
	for k, m := range v.Revoked {
		// This node's own revoke is a leave, which forgets it in line before the keys go.
		if _, was := old.Revoked[k]; !was && m.NodeID != "" && m.NodeID != d.nodeID {
			gone = append(gone, m.NodeID)
		}
	}
	if len(gone) == 0 {
		return
	}
	var fs []PendingForget
	for _, nodeID := range gone {
		fs = append(fs, PendingForget{NodeID: nodeID, LoginURL: b.LoginURL})
	}
	if err := d.forgets.add(fs); err != nil {
		d.opt.Logf("forgets.json: %v", err)
	}
}

// ErrNoMemberOnline means none of the offered members answered.
var ErrNoMemberOnline = errors.New("no member online yet")

// AccountJoin races the offered members for a kind 0x04 session and runs the join on the first
// that answers. A machine that refuses as not a member of its mesh (still listed, but revoked or
// never admitted) is left out and the race runs again among the rest. It returns the outcome and
// the member that served it.
func AccountJoin(ctx context.Context, relays []string, id *ident.Identity, name string, a *login.Assertion, members []login.OfferedMember) (mesh.AccountOutcome, login.OfferedMember, error) {
	left := slices.Clone(members)
	var skipped []string
	for {
		out, by, err := accountJoinOnce(ctx, relays, id, name, a, left)
		var refused *mesh.RefusedError
		if !errors.As(err, &refused) || !refused.NotMember {
			return out, by, err
		}
		skipped = append(skipped, by.Name)
		left = slices.DeleteFunc(left, func(m login.OfferedMember) bool { return m.NodeID == by.NodeID })
		if len(left) == 0 {
			return out, by, fmt.Errorf("every listed machine that answered (%s) is not a member of the mesh; sign in on a current member, or reset the account's machine list on the sign-in page", strings.Join(skipped, ", "))
		}
	}
}

// raceHooks, when set, run around each machine's dial in an account join race (tests).
var raceHooks struct{ before, after func(nodeID string) }

func accountJoinOnce(ctx context.Context, relays []string, id *ident.Identity, name string, a *login.Assertion, members []login.OfferedMember) (mesh.AccountOutcome, login.OfferedMember, error) {
	raw, err := json.Marshal(a)
	if err != nil {
		return mesh.AccountOutcome{}, login.OfferedMember{}, err
	}
	type won struct {
		sec *session.Secure
		m   login.OfferedMember
		err error
	}
	rctx, cancel := context.WithCancel(ctx)
	defer cancel()
	results := make(chan won, len(members))
	before, after := raceHooks.before, raceHooks.after
	n := 0
	for _, m := range members {
		noise, err := ident.DecodeKey(m.NoisePub)
		if err != nil || m.NodeID == id.NodeID() || !ident.ValidNodeID(m.NodeID) {
			continue
		}
		n++
		go func() {
			if before != nil {
				before(m.NodeID)
			}
			sec, err := OpenAny(rctx, relays, m.NodeID, func(conn relay.Conn) (*session.Secure, error) {
				return session.Initiate(rctx, conn, session.KindAccount, m.NodeID, noise, id, nil, session.Payload{V: 1, Stream: "account", Name: name})
			})
			results <- won{sec, m, err}
			if after != nil {
				after(m.NodeID)
			}
		}()
	}
	var first *won
	var errs []error
	var wg sync.WaitGroup
	for range n {
		r := <-results
		if r.err != nil {
			errs = append(errs, r.err)
			continue
		}
		if first == nil {
			first = &r
			cancel()
			continue
		}
		wg.Add(1)
		go func() { defer wg.Done(); r.sec.Close(wire.CodeNormal) }()
	}
	wg.Wait()
	if first == nil {
		for _, err := range errs {
			if relay.CodeOf(err) != wire.CodeOffline {
				return mesh.AccountOutcome{}, login.OfferedMember{}, joinError(err)
			}
		}
		return mesh.AccountOutcome{}, login.OfferedMember{}, ErrNoMemberOnline
	}
	defer first.sec.Close(wire.CodeNormal)
	out, err := mesh.AccountJoin(ctx, first.sec, id, name, raw)
	return out, first.m, err
}

// ErrNotApproved means the member still refuses this key (not approved yet, or denied).
var ErrNotApproved = errors.New("not approved yet")

// SyncApproved fetches the mesh from member with a kind 0x01 sync once a locked mesh admitted this
// node, applying the join checks (contract "Account join").
func SyncApproved(ctx context.Context, relays []string, id *ident.Identity, member login.OfferedMember, meshID string) (*mesh.Store, error) {
	noise, err := ident.DecodeKey(member.NoisePub)
	if err != nil {
		return nil, err
	}
	sec, err := openMember(ctx, relays, id, member.NodeID, noise, session.Payload{V: 1, Stream: "mesh"})
	if relay.CodeOf(err) == wire.CodeNotAdmitted {
		return nil, ErrNotApproved
	}
	if err != nil {
		return nil, err
	}
	defer sec.Close(wire.CodeNormal)
	s := mesh.NewStore(nil, meshID)
	if err := mesh.SyncInitiate(ctx, sec, s, nil, nil); err != nil {
		if relay.CodeOf(err) == wire.CodeNotAdmitted {
			return nil, ErrNotApproved
		}
		return nil, err
	}
	return mesh.CheckJoined(nil, id, meshID, s.Records())
}

// SyncWith syncs s with every other member it lists (kind 0x01 mesh) and reports how many of the
// others took part (contract "Account join": a joiner syncs before it serves tcp streams).
func SyncWith(ctx context.Context, relays []string, id *ident.Identity, s *mesh.Store) (taken, others int) {
	taken, _, others = syncWith(ctx, relays, id, s)
	return taken, others
}

// syncWith also counts the members that refused this node (4401).
func syncWith(ctx context.Context, relays []string, id *ident.Identity, s *mesh.Store) (taken, refused, others int) {
	var mu sync.Mutex
	var wg sync.WaitGroup
	for _, m := range s.View().SortedMembers() {
		if m.NodeID == id.NodeID() {
			continue
		}
		others++
		noise, err := ident.DecodeKey(m.NoisePub)
		if err != nil {
			continue
		}
		wg.Add(1)
		go func() {
			defer wg.Done()
			pctx, cancel := context.WithTimeout(ctx, pushTimeout)
			defer cancel()
			sec, used, err := openMemberPathsVia(pctx, directURLs(m), relays, id, m.NodeID, noise, session.Payload{V: 1, Stream: "mesh"})
			var dpe *directPathError
			if errors.As(err, &dpe) {
				used = relay.DirectLabel
			}
			if err == nil {
				// The handshake raced the relays already; only a sync on a direct path is held to half the time,
				// so a direct path that stalls after its handshake leaves the relays the other half. The session is
				// closed when that time is up, which also ends a stalled write.
				sctx, scancel := pctx, context.CancelFunc(func() {})
				stop := func() bool { return false }
				if used == relay.DirectLabel {
					// Half of what is left, whatever the caller's deadline, so the relay retry keeps the other half.
					half := pushTimeout / 2
					if dl, ok := pctx.Deadline(); ok {
						half = time.Until(dl) / 2
					}
					sctx, scancel = context.WithTimeout(pctx, half)
					direct := sec // the retry below reuses sec: the callback closes only this session
					stop = context.AfterFunc(sctx, func() { direct.Close(wire.CodeTimeout) })
				}
				err = directClose(used, mesh.SyncInitiate(sctx, sec, s, nil, nil))
				stop() // before the cancel below, which would otherwise close a finished session 4408
				scancel()
				// Closed in the background: a retry does not wait for a direct socket to finish closing.
				go sec.Close(wire.CodeNormal)
			}
			if err != nil && used == relay.DirectLabel {
				// The direct path won the handshake but failed after it: the relays may still sync, or carry the
				// member's own refusal.
				if sec, _, err = openMemberPathsVia(pctx, nil, relays, id, m.NodeID, noise, session.Payload{V: 1, Stream: "mesh"}); err == nil {
					err = mesh.SyncInitiate(pctx, sec, s, nil, nil)
					sec.Close(wire.CodeNormal)
				}
			}
			mu.Lock()
			defer mu.Unlock()
			switch {
			case err == nil:
				taken++
			case relay.CodeOf(err) == wire.CodeNotAdmitted:
				refused++
			}
		}()
	}
	wg.Wait()
	return taken, refused, others
}

// FinishJoin syncs a freshly joined set with every reachable member, as a joiner must before it
// serves tcp streams, and reports how many took part. It fails when a member refuses this node
// (4401: it holds a revoke the admitting member had not heard of) or the synced view no longer
// makes it a member. as is the joiner's assertion (nil for an invite join).
func FinishJoin(ctx context.Context, relays []string, id *ident.Identity, s *mesh.Store, listed []login.OfferedMember, as *login.Assertion) (taken, others int, err error) {
	taken, refused, others := syncWith(ctx, relays, id, s)
	if refused > 0 {
		return taken, others, fmt.Errorf("%d member(s) refuse this machine (revoked, or they have not heard of its admission yet); nothing was changed here, run goat2-pen login again later", refused)
	}
	// The admitting member chose which records to serve. Every machine the login service lists but
	// the served view does not call a member is asked too. One that refuses this machine is asked
	// again with the assertion to check these records against its own; if it still refuses, it
	// holds records the admitting member left out (a revoke of it, typically), so this copy cannot
	// be trusted. One that takes them hands over its records, which may still revoke this machine.
	if names := refusedByListed(ctx, relays, id, s, listed, as); len(names) > 0 {
		return taken, others, fmt.Errorf("%s, listed for this account but not a member in the copy of the mesh this machine was given, refuse(s) this machine. Nothing was changed here. Run goat2-pen login again; if it keeps failing, the machine that admitted this one is not a member of the mesh (its own admission lost to a revoke): on a current member check goat2-pen ls, join that machine again with an invite or goat2-pen login through a current member, then sign in here again. If goat2-pen ls on a member you trust shows a machine you do not know, or the machine that admitted this one was lost or stolen, revoke it with goat2-pen revoke --compromised and reset the account's machine list on the sign-in page", strings.Join(names, ", "))
	}
	if _, ok := s.View().Members[ident.B64.EncodeToString(id.SignPub)]; !ok {
		return taken, others, errors.New("after syncing with the other members this machine is not a member (revoked); nothing was changed here")
	}
	return taken, others, nil
}

// refusedByListed syncs with each listed machine that s does not count as a member and names those
// that refuse this node (4401), after a check with the assertion when there is one. One that
// accepts merges its records into s.
func refusedByListed(ctx context.Context, relays []string, id *ident.Identity, s *mesh.Store, listed []login.OfferedMember, as *login.Assertion) []string {
	var raw json.RawMessage
	if as != nil {
		b, err := json.Marshal(as)
		if err != nil {
			return []string{err.Error()}
		}
		raw = b
	}
	self := s.View().Members[ident.B64.EncodeToString(id.SignPub)].Name
	var mu sync.Mutex
	var wg sync.WaitGroup
	var names []string
	members := s.View().Members
	for _, m := range listed {
		if m.NodeID == id.NodeID() {
			continue
		}
		if _, ok := members[m.SignPub]; ok {
			continue
		}
		noise, err := ident.DecodeKey(m.NoisePub)
		if err != nil {
			continue
		}
		wg.Add(1)
		go func() {
			defer wg.Done()
			pctx, cancel := context.WithTimeout(ctx, pushTimeout)
			defer cancel()
			sec, used, err := openMemberPathsVia(pctx, nil, relays, id, m.NodeID, noise, session.Payload{V: 1, Stream: "mesh"})
			if err == nil {
				defer sec.Close(wire.CodeNormal)
				err = directClose(used, mesh.SyncInitiate(pctx, sec, s, nil, nil))
			}
			// A refusal stands unless the check completes: a member that times out, is older than
			// the check or breaks the session leaves it in place.
			refused := relay.CodeOf(err) == wire.CodeNotAdmitted
			if refused && raw != nil {
				refused = checkListed(pctx, relays, id, m, noise, self, s, raw) != nil
			}
			if refused {
				mu.Lock()
				names = append(names, m.Name)
				mu.Unlock()
			}
		}()
	}
	wg.Wait()
	sort.Strings(names)
	return names
}

// checkListed asks m over kind 0x04 whether the records s holds make this node a member there.
func checkListed(ctx context.Context, relays []string, id *ident.Identity, m login.OfferedMember, noise []byte, name string, s *mesh.Store, raw json.RawMessage) error {
	sec, err := OpenAny(ctx, relays, m.NodeID, func(conn relay.Conn) (*session.Secure, error) {
		return session.Initiate(ctx, conn, session.KindAccount, m.NodeID, noise, id, nil, session.Payload{V: 1, Stream: "account", Name: name})
	})
	if err != nil {
		return err
	}
	defer sec.Close(wire.CodeNormal)
	return mesh.CheckWith(ctx, sec, s, raw)
}

// LocalAccountState caches canonical account metadata, linked identities, registered push devices,
// and sensitive in-memory credential/key copies owned by the daemon.
type LocalAccountState struct {
	AccountID      string                  `json:"accountId,omitempty"`
	LoginURL       string                  `json:"loginUrl,omitempty"`
	Provider       string                  `json:"provider,omitempty"`
	Identities     []login.AccountIdentity `json:"account_identities,omitempty"`
	PushDeviceIDs  []string                `json:"pushDeviceIds,omitempty"`
	EntitlementRaw []byte                  `json:"-"`
	RoomKey        []byte                  `json:"-"`
}

func zeroSecretBytes(b []byte) {
	if len(b) == 0 {
		return
	}
	clear(b)
	runtime.KeepAlive(b)
}

// SetLocalAccountState replaces the daemon's cached local account state, explicitly zeroing any
// previously cached secret buffers.
func (d *Daemon) SetLocalAccountState(st *LocalAccountState) {
	d.mu.Lock()
	defer d.mu.Unlock()
	if prev := d.localAcct; prev != nil {
		zeroSecretBytes(prev.EntitlementRaw)
		zeroSecretBytes(prev.RoomKey)
	}
	d.localAcct = st
}

// AccountStatus summarizes the daemon's current account binding and local account state.
type AccountStatus struct {
	Bound       bool                    `json:"bound"`
	AccountID   string                  `json:"accountId,omitempty"`
	Sub         string                  `json:"sub,omitempty"`
	LoginURL    string                  `json:"loginUrl,omitempty"`
	Provider    string                  `json:"provider,omitempty"`
	Deleting    bool                    `json:"deleting"`
	Identities  []login.AccountIdentity `json:"account_identities,omitempty"`
	PushDevices []string                `json:"pushDeviceIds,omitempty"`
	Uplink      string                  `json:"uplink"`
}

// AccountStatus returns the daemon's current account status snapshot.
func (d *Daemon) AccountStatus() AccountStatus {
	v := d.view()
	out := AccountStatus{
		Deleting: d.accountDeleting.Load(),
		Uplink:   d.uplinkState(),
	}
	if v.Account != nil {
		out.Bound = true
		out.Sub = v.Account.Sub
		out.AccountID = v.Account.Sub
		out.LoginURL = v.Account.LoginURL
	}
	d.mu.Lock()
	if st := d.localAcct; st != nil {
		if st.AccountID != "" {
			out.AccountID = st.AccountID
		}
		if out.LoginURL == "" {
			out.LoginURL = st.LoginURL
		}
		out.Provider = st.Provider
		out.Identities = slices.Clone(st.Identities)
		out.PushDevices = slices.Clone(st.PushDeviceIDs)
	}
	d.mu.Unlock()
	return out
}

// DeleteAccountOptions configures the 6-step DELETE /v1/account cascade.
type DeleteAccountOptions struct {
	AccountID       string   `json:"accountId,omitempty"`
	LoginURL        string   `json:"loginUrl,omitempty"`
	DisconnectRelay bool     `json:"disconnectRelay,omitempty"`
	PushDeviceIDs   []string `json:"pushDeviceIds,omitempty"`
}

// DeleteAccountStep records the outcome of one named step in DeleteAccountCascade.
type DeleteAccountStep struct {
	Step   string `json:"step"`
	Status string `json:"status"` // "ok", "skipped", "failed"
	Detail string `json:"detail,omitempty"`
}

// DeleteAccountResult is the deterministic 6-step result of DeleteAccountCascade.
type DeleteAccountResult struct {
	AccountID string              `json:"accountId,omitempty"`
	Completed bool                `json:"completed"`
	Steps     []DeleteAccountStep `json:"steps"`
}

// DeleteAccountCascade runs the deterministic 6-step account deletion cascade:
//  1. freeze_admissions: block new account joins, close live kind 0x04 sessions, clear pending requests and active invites
//  2. revoke_devices_and_push: revoke listed phone/service clients and clear/unregister push devices
//  3. unbind_mesh_account: unbind the mesh account record and push to peers
//  4. delete_remote_account: invoke signed DELETE /v1/account when loginURL and accountID are present
//  5. clear_local_state: clear cached identities/forgets/pending and explicitly zero secret buffers
//  6. disconnect_account_uplinks: disconnect relay uplinks in zero-relay mode or reconcile account uplinks
func (d *Daemon) DeleteAccountCascade(ctx context.Context, opts DeleteAccountOptions) (DeleteAccountResult, error) {
	if !d.accountDeleting.CompareAndSwap(false, true) {
		return DeleteAccountResult{}, login.ErrAccountDeleting
	}
	defer d.accountDeleting.Store(false)

	v := d.view()
	accountID := opts.AccountID
	loginURL := opts.LoginURL
	pushDevices := slices.Clone(opts.PushDeviceIDs)

	d.mu.Lock()
	if st := d.localAcct; st != nil {
		if accountID == "" {
			accountID = st.AccountID
		}
		if loginURL == "" {
			loginURL = st.LoginURL
		}
		for _, dev := range st.PushDeviceIDs {
			if !slices.Contains(pushDevices, dev) {
				pushDevices = append(pushDevices, dev)
			}
		}
	}
	d.mu.Unlock()
	if v.Account != nil {
		if accountID == "" {
			accountID = v.Account.Sub
		}
		if loginURL == "" {
			loginURL = v.Account.LoginURL
		}
	}

	res := DeleteAccountResult{
		AccountID: accountID,
		Steps:     make([]DeleteAccountStep, 0, 6),
	}
	var firstErr error
	recordErr := func(err error) {
		if firstErr == nil && err != nil {
			firstErr = err
		}
	}

	// Step 1: freeze_admissions
	closedAcct := d.closeAllAccountSessions()
	clearedPending, pendErr := d.pending.clearAll()
	cancelledInvites, invErr := d.inviteBook().CancelAllLive(d.now())
	clearedSvcInvites := d.clearServiceInvites()
	if err := errors.Join(pendErr, invErr); err != nil {
		recordErr(err)
		res.Steps = append(res.Steps, DeleteAccountStep{
			Step:   "freeze_admissions",
			Status: "failed",
			Detail: err.Error(),
		})
	} else {
		res.Steps = append(res.Steps, DeleteAccountStep{
			Step:   "freeze_admissions",
			Status: "ok",
			Detail: fmt.Sprintf("closed=%d pending=%d invites=%d serviceInvites=%d", closedAcct, clearedPending, cancelledInvites, clearedSvcInvites),
		})
	}

	// Step 2: revoke_devices_and_push
	revokedClients, closedClientSessions := d.revokeAllServiceClients()
	var pushErr error
	if len(pushDevices) > 0 && d.opt.OnPushRevoke != nil {
		pushErr = d.opt.OnPushRevoke(ctx, accountID, pushDevices)
	}
	d.mu.Lock()
	if d.localAcct != nil {
		d.localAcct.PushDeviceIDs = nil
	}
	d.mu.Unlock()
	if pushErr != nil {
		recordErr(pushErr)
		res.Steps = append(res.Steps, DeleteAccountStep{
			Step:   "revoke_devices_and_push",
			Status: "failed",
			Detail: pushErr.Error(),
		})
	} else {
		res.Steps = append(res.Steps, DeleteAccountStep{
			Step:   "revoke_devices_and_push",
			Status: "ok",
			Detail: fmt.Sprintf("clients=%d sessions=%d pushDevices=%d", revokedClients, closedClientSessions, len(pushDevices)),
		})
	}

	// Step 3: unbind_mesh_account
	if d.view().Account == nil {
		res.Steps = append(res.Steps, DeleteAccountStep{
			Step:   "unbind_mesh_account",
			Status: "skipped",
			Detail: "mesh already unbound",
		})
	} else if _, err := d.bindAccount(ctx, nil); err != nil {
		recordErr(err)
		res.Steps = append(res.Steps, DeleteAccountStep{
			Step:   "unbind_mesh_account",
			Status: "failed",
			Detail: err.Error(),
		})
	} else {
		res.Steps = append(res.Steps, DeleteAccountStep{
			Step:   "unbind_mesh_account",
			Status: "ok",
			Detail: "mesh account unbound",
		})
	}

	// Step 4: delete_remote_account
	if loginURL == "" || accountID == "" {
		res.Steps = append(res.Steps, DeleteAccountStep{
			Step:   "delete_remote_account",
			Status: "skipped",
			Detail: "no login service or account id configured",
		})
	} else {
		resp, err := login.New(loginURL).DeleteAccount(ctx, d.id, accountID, d.now())
		if err != nil {
			recordErr(err)
			res.Steps = append(res.Steps, DeleteAccountStep{
				Step:   "delete_remote_account",
				Status: "failed",
				Detail: err.Error(),
			})
		} else if resp.Already {
			res.Steps = append(res.Steps, DeleteAccountStep{
				Step:   "delete_remote_account",
				Status: "ok",
				Detail: "already deleted remotely (404)",
			})
		} else {
			res.Steps = append(res.Steps, DeleteAccountStep{
				Step:   "delete_remote_account",
				Status: "ok",
				Detail: "deleted remotely",
			})
		}
	}

	// Step 5: clear_local_state
	clearedForgets, forgetErr := d.forgets.clearAll()
	_, pendErr2 := d.pending.clearAll()
	d.mu.Lock()
	if st := d.localAcct; st != nil {
		zeroSecretBytes(st.EntitlementRaw)
		zeroSecretBytes(st.RoomKey)
		st.Identities = nil
		st.PushDeviceIDs = nil
		d.localAcct = nil
	}
	d.mu.Unlock()
	if err := errors.Join(forgetErr, pendErr2); err != nil {
		recordErr(err)
		res.Steps = append(res.Steps, DeleteAccountStep{
			Step:   "clear_local_state",
			Status: "failed",
			Detail: err.Error(),
		})
	} else {
		res.Steps = append(res.Steps, DeleteAccountStep{
			Step:   "clear_local_state",
			Status: "ok",
			Detail: fmt.Sprintf("forgets=%d secretsZeroed=true", clearedForgets),
		})
	}

	// Step 6: disconnect_account_uplinks
	d.closeAllAccountSessions()
	if opts.DisconnectRelay || d.opt.ZeroRelayAnonymous {
		d.relaysMu.Lock()
		d.stopUplinks("account-deleted")
		d.publishRelaysLocked()
		d.relaysMu.Unlock()
		res.Steps = append(res.Steps, DeleteAccountStep{
			Step:   "disconnect_account_uplinks",
			Status: "ok",
			Detail: "disconnected relay uplinks (zero-relay mode)",
		})
	} else {
		res.Steps = append(res.Steps, DeleteAccountStep{
			Step:   "disconnect_account_uplinks",
			Status: "ok",
			Detail: "reconciled account uplinks",
		})
	}

	res.Completed = firstErr == nil
	return res, firstErr
}

func (d *Daemon) closeAllAccountSessions() int {
	d.mu.Lock()
	slots := d.acct
	d.acct = nil
	d.mu.Unlock()
	for _, sl := range slots {
		if sl != nil && sl.conn != nil {
			sl.conn.Close(wire.CodeNotAdmitted)
		}
	}
	return len(slots)
}

func (d *Daemon) clearServiceInvites() int {
	d.svc.mu.Lock()
	defer d.svc.mu.Unlock()
	cleared := 0
	for _, reg := range d.svc.byName {
		if reg.invite != nil {
			zeroSecretBytes(reg.invite.psk)
			reg.invite = nil
			cleared++
		}
	}
	return cleared
}

func (d *Daemon) revokeAllServiceClients() (clientsRevoked, sessionsClosed int) {
	d.mu.Lock()
	d.svc.mu.Lock()
	var unconfirmed []relay.Conn
	var handshakes []chan struct{}
	for _, reg := range d.svc.byName {
		clientsRevoked += len(reg.clients)
		reg.clients = nil
		u, h := reg.handshakesLocked(func(hs *handshake) bool { return true })
		unconfirmed = append(unconfirmed, u...)
		handshakes = append(handshakes, h...)
	}
	d.svc.mu.Unlock()
	mine, waits := d.selectLocked(func(l *live) bool { return l.client })
	d.mu.Unlock()

	d.closeAndWait(mine, waits)
	closeHandshakes(unconfirmed, handshakes)
	return clientsRevoked, len(waits)
}
