package daemon

import (
	"bytes"
	"context"
	"crypto/ed25519"
	"encoding/base64"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/url"
	"os"
	"runtime"
	"slices"
	"sort"
	"strconv"
	"strings"
	"sync"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/login"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/session"
	"github.com/goat-si/goat/apps/pen/internal/state"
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
	return login.Binding{
		LoginURL:  a.LoginURL,
		Key:       login.Key{Kid: a.LoginKey.Kid, Pub: a.LoginKey.Pub},
		Sub:       a.Sub,
		AccountID: a.AccountID,
		Provider:  a.Provider,
	}, true
}

func (d *Daemon) isAccountDeleting() bool {
	return d.accountDeleting.Load()
}

// checkAssertion is a member's decision on an account joiner's assertion (contract "Account join").
func (d *Daemon) checkAssertion(raw json.RawMessage, v *mesh.View) (mesh.Claim, error) {
	if d.isAccountDeleting() {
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
	if until := d.pending.deniedUntil(a.A.SignPub, d.now()); until != 0 {
		return mesh.Claim{}, &mesh.DeniedError{Reason: deniedReason, NoisePub: a.A.NoisePub, UntilMs: until}
	}
	return mesh.Claim{SignPub: a.A.SignPub, NoisePub: a.A.NoisePub, Email: a.A.Email, Sub: a.A.Sub, AccountID: a.A.AccountID, Hash: a.Hash(), Kid: b.Key.Kid, Issuer: b.LoginURL}, nil
}

// queueRequest keeps an account join while the mesh is locked.
func (d *Daemon) queueRequest(card *mesh.Card, c mesh.Claim) (string, error) {
	noise, err := ident.DecodeKey(card.C.NoisePub)
	if err != nil {
		return "", err
	}
	fp := ident.Fingerprint(noise)
	p := Pending{ID: fp[:9], Fingerprint: fp, Name: card.C.Name, NodeID: card.C.NodeID, SignPub: card.C.SignPub,
		Email: c.Email, Sub: c.Sub, AccountID: c.AccountID, Kid: c.Kid, Issuer: c.Issuer, Assertion: c.Hash, At: d.now().UnixMilli(), Card: card}
	if err := d.pending.add(p, d.now()); err != nil {
		return "", err
	}
	d.opt.Logf("queued %s (%s, %s); approve with: goat2-pen approve '%s'", p.Name, accountName(p.Email), fp, fp)
	return p.ID, nil
}

func (d *Daemon) serveAccount(ctx context.Context, sec *session.Secure, slot *acctSlot, observedAddr string) {
	// Counted before the second read of joiningOut, so an outgoing join that starts meanwhile waits for this session.
	if d.joiningOut.Load() != 0 {
		sec.Close(wire.CodeNotAdmitted)
		return
	}
	d.accountAdmissions.Add(1)
	defer d.accountAdmissions.Add(-1)
	if d.joiningOut.Load() != 0 {
		sec.Close(wire.CodeNotAdmitted)
		return
	}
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
		QueueWithQR: func(card *mesh.Card, c mesh.Claim, deviceOS string) (mesh.QueuedQR, error) {
			return d.queueRequestWithQR(card, c, deviceOS, observedAddr)
		},
		RefreshQR: d.refreshPendingQR,
		// No acctSave here: the approvals hold it before the mesh store's lock.
		PendingStatus: func(remoteNoisePub string) (mesh.PendingStatus, bool) {
			return d.pending.status(remoteNoisePub, d.acctGenAtomic.Load(), d.now())
		},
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
		d.opt.Logf("admitted %s (%s) via %s", res.Admitted.Name, res.Admitted.NodeID, accountName(res.Admitted.Email))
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
	if d.isAccountDeleting() {
		return ApproveResult{}, errors.New("account deletion is in progress")
	}
	// An approval admits: never while an outgoing join runs, and counted so one that starts meanwhile waits for it.
	if d.joiningOut.Load() != 0 {
		return ApproveResult{}, errors.New("this node is joining another mesh; approve after that ends")
	}
	d.accountAdmissions.Add(1)
	defer d.accountAdmissions.Add(-1)
	if d.joiningOut.Load() != 0 {
		return ApproveResult{}, errors.New("this node is joining another mesh; approve after that ends")
	}
	p, err := d.pending.find(arg, d.now())
	if err != nil {
		return ApproveResult{}, err
	}
	if p.Issuer == "" || p.Kid == "" {
		return ApproveResult{}, errors.New("this request was queued by an older pen and does not say which login service and key it signed in with; on the new machine run goat2-pen login again, then approve the new request")
	}
	sameBinding := func(v *mesh.View) error {
		a := v.Account
		if a == nil || a.LoginURL != p.Issuer || a.LoginKey.Kid != p.Kid {
			return errors.New("the mesh is no longer bound to the account, login service and key this request signed in with; on the new machine run goat2-pen login again")
		}
		if a.AccountID != "" {
			if p.AccountID == "" || a.AccountID != p.AccountID {
				return errors.New("the mesh is no longer bound to the account, login service and key this request signed in with; on the new machine run goat2-pen login again")
			}
			return nil
		}
		if a.Sub != p.Sub {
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
		if d.isAccountDeleting() {
			return errors.New("account deletion is in progress")
		}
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

// deny drops a queued request and refuses its key for a while, longer each time within a day (denyTTL).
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
	return d.bindAccountAndApply(ctx, acct, nil)
}

// bindAccountAndApply is bindAccount that applies localState atomically in place of
// syncLocalAccountFromBinding so uplinks start with the new entitlement token on the first dial.
func (d *Daemon) bindAccountAndApply(ctx context.Context, acct *mesh.Account, localState *LocalAccountState) ([]PushResult, error) {
	cur := d.view().Account
	if acct == nil && cur == nil || acct != nil && cur != nil && *acct == *cur {
		if localState != nil {
			if err := d.setLocalAccountState(ctx, localState); err != nil {
				return nil, err
			}
		} else if acct != nil {
			d.syncLocalAccountFromBinding(acct)
		}
		return nil, nil
	}
	if err := d.requireV11(ctx, "the mesh's account binding changes"); err != nil {
		return nil, err
	}
	// A binding lets account joins in: never while an outgoing code join may replace this mesh, and never between its
	// last solo check and its adoption (admitMu; the record is signed locally).
	if d.joiningOut.Load() != 0 {
		return nil, errors.New("this node is joining another mesh; bind after that ends")
	}
	d.admitMu.Lock()
	if d.joiningOut.Load() != 0 {
		d.admitMu.Unlock()
		return nil, errors.New("this node is joining another mesh; bind after that ends")
	}
	_, err := d.mesh().Append(d.id, mesh.TypeAccount, d.now().UnixMilli(), mesh.Fields{Bind: acct})
	d.admitMu.Unlock()
	if err != nil {
		return nil, err
	}
	if localState != nil {
		if err := d.setLocalAccountState(ctx, localState); err != nil {
			return nil, err
		}
	} else if acct != nil {
		d.syncLocalAccountFromBinding(acct)
	}
	if acct == nil || (cur != nil && (cur.AccountID != acct.AccountID || cur.Sub != acct.Sub)) {
		d.acctSave.Lock()
		d.bumpAcctGenLocked()
		_ = d.pending.clearQRChallenges()
		if d.tempWeb != nil {
			if _, err := d.tempWeb.revokeAll(d.now()); err != nil {
				d.opt.Logf("bindAccount revoke temp web sessions: %v", err)
			}
		}
		d.acctSave.Unlock()
		d.closeAccountVerifiedClients()
		d.closeTempWebClients(nil)
		if cur != nil && cur.Sub != "" && (acct == nil || cur.Sub != acct.Sub) {
			d.ownerGuard.ForceReleaseOwnerLineage(cur.Sub)
		}
	}
	d.viewChanged()
	return d.pushAll(ctx), nil
}

// setLock signs a lock record and pushes it, once every member runs pen 1.1.
func (d *Daemon) setLock(ctx context.Context, on bool) ([]PushResult, error) {
	v := d.view()
	if !on && !v.Locked {
		return nil, nil
	}
	if on && v.Locked && v.ExplicitLock {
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
	// Phones and this machine's own entry admit nobody: left in, they would keep "every machine refused" from being seen.
	left := slices.DeleteFunc(slices.Clone(members), func(m login.OfferedMember) bool { return !m.IsHost() || m.NodeID == id.NodeID() })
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
			return out, by, &joinRefusal{code: refusalNotMember, msg: fmt.Sprintf("every listed machine that answered (%s) is not a member of the mesh; sign in on a current member so the account lists it, then sign in here again", strings.Join(skipped, ", "))}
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
		if err != nil || !m.IsHost() || m.NodeID == id.NodeID() || !ident.ValidNodeID(m.NodeID) {
			continue // a phone admits nobody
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
				// As it is: its close code says whether trying again can help (judgeJoin).
				return mesh.AccountOutcome{}, login.OfferedMember{}, err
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
	taken, _, others = syncWith(ctx, relays, id, s, nil)
	return taken, others
}

// syncWith also counts the members that refused this node (4401).
func syncWith(ctx context.Context, relays []string, id *ident.Identity, s *mesh.Store, refusers *refuserSet) (taken, refused, others int) {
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
				refusers.accepted(m.NodeID)
			case relay.CodeOf(err) == wire.CodeNotAdmitted:
				refused++
				refusers.add(m.NodeID, m.Name)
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
	return finishJoin(ctx, relays, id, s, listed, as, nil)
}

// finishJoin is FinishJoin for a flow that tries again: refusers carries the machines that refused an earlier attempt,
// and the join does not finish while one of them has not taken part since. Only a synced view without this machine is a
// *joinRefusal; a machine that refuses may just not have heard of the admission yet.
func finishJoin(ctx context.Context, relays []string, id *ident.Identity, s *mesh.Store, listed []login.OfferedMember, as *login.Assertion, refusers *refuserSet) (taken, others int, err error) {
	taken, refused, others := syncWith(ctx, relays, id, s, refusers)
	if refused > 0 {
		return taken, others, fmt.Errorf("%d member(s) refuse this machine (revoked, or they have not heard of its admission yet); nothing was changed here, run goat2-pen login again later", refused)
	}
	// The admitting member chose which records to serve. Every machine the login service lists but
	// the served view does not call a member is asked too. One that refuses this machine is asked
	// again with the assertion to check these records against its own; if it still refuses, it
	// holds records the admitting member left out (a revoke of it, typically), so this copy cannot
	// be trusted. One that takes them hands over its records, which may still revoke this machine.
	if names := refusedByListed(ctx, relays, id, s, listed, as, refusers); len(names) > 0 {
		return taken, others, fmt.Errorf("%s, listed for this account but not a member in the copy of the mesh this machine was given, refuse(s) this machine. Nothing was changed here. Run goat2-pen login again; if it keeps failing, the machine that admitted this one is not a member of the mesh (its own admission lost to a revoke): on a current member check goat2-pen ls, join that machine again with an invite or goat2-pen login through a current member, then sign in here again. If goat2-pen ls on a member you trust shows a machine you do not know, or the machine that admitted this one was lost or stolen, revoke it with goat2-pen revoke --compromised; the machines registered with the account then make the login service forget it", strings.Join(names, ", "))
	}
	if _, ok := s.View().Members[ident.B64.EncodeToString(id.SignPub)]; !ok {
		return taken, others, &joinRefusal{code: refusalRevoked, msg: "after syncing with the other members this machine is not a member (revoked); nothing was changed here"}
	}
	if names := refusers.names(); len(names) > 0 {
		return taken, others, fmt.Errorf("%s refused this machine and has not answered since; nothing was changed here", strings.Join(names, ", "))
	}
	return taken, others, nil
}

// refusedByListed syncs with each listed machine that s does not count as a member and names those
// that refuse this node (4401), after a check with the assertion when there is one. One that
// accepts merges its records into s.
func refusedByListed(ctx context.Context, relays []string, id *ident.Identity, s *mesh.Store, listed []login.OfferedMember, as *login.Assertion, refusers *refuserSet) []string {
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
		if m.NodeID == id.NodeID() || !m.IsHost() {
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
				refusers.add(m.NodeID, m.Name)
				mu.Lock()
				names = append(names, m.Name)
				mu.Unlock()
			} else if err == nil || relay.CodeOf(err) == wire.CodeNotAdmitted {
				refusers.accepted(m.NodeID) // it synced, or it refused and then the check passed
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

const (
	accountStateFile     = "account_state.json"
	entitlementTokenFile = "entitlement.token"
	deleteIntentFile     = "delete_intent.json"
	pushRevokeTimeout    = 15 * time.Second
	// DeleteAccountConfirmPhrase is the exact phrase required alongside Confirm=true to run account deletion.
	DeleteAccountConfirmPhrase = "DELETE ACCOUNT"
)

type deleteIntent struct {
	AccountID     string `json:"accountId,omitempty"`
	LoginURL      string `json:"loginUrl,omitempty"`
	StartedAtMs   int64  `json:"startedAtMs"`
	RemoteDeleted bool   `json:"remoteDeleted"`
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
	MeshVouched    bool                    `json:"meshVouched,omitempty"`
}

func zeroSecretBytes(b []byte) {
	if len(b) == 0 {
		return
	}
	clear(b)
	runtime.KeepAlive(b)
}

// sharesBytes reports whether a and b start at the same backing byte, as a LocalAccountState and the daemon's copy of
// it do.
func sharesBytes(a, b []byte) bool {
	return len(a) > 0 && len(b) > 0 && &a[0] == &b[0]
}

func (d *Daemon) loadLocalAccountState() {
	var st LocalAccountState
	ok, err := d.st.ReadJSON(accountStateFile, &st)
	if err != nil {
		d.opt.Logf("%s: %v", accountStateFile, err)
	} else if ok {
		d.localAcct = &st
	}
	raw, tokOK, err := d.st.ReadBytes(entitlementTokenFile)
	if err != nil {
		d.opt.Logf("%s: %v", entitlementTokenFile, err)
		return
	}
	if !tokOK {
		return
	}
	trimmed := bytes.TrimSpace(raw)
	if len(trimmed) == 0 {
		zeroSecretBytes(raw)
		return
	}
	entCopy := slices.Clone(trimmed)
	zeroSecretBytes(raw)
	if d.localAcct == nil {
		d.localAcct = &LocalAccountState{}
	}
	d.localAcct.EntitlementRaw = entCopy
}

func (d *Daemon) persistLocalAccountState(st *LocalAccountState) error {
	if st == nil {
		if err := os.Remove(d.st.Path(accountStateFile)); err != nil && !errors.Is(err, os.ErrNotExist) {
			return err
		}
		return nil
	}
	return d.st.WriteJSON(accountStateFile, st, 0o600)
}

func (d *Daemon) persistEntitlementToken(raw []byte) error {
	trimmed := bytes.TrimSpace(raw)
	if len(trimmed) == 0 {
		if err := os.Remove(d.st.Path(entitlementTokenFile)); err != nil && !errors.Is(err, os.ErrNotExist) {
			return err
		}
		return nil
	}
	return d.st.WriteAtomic(entitlementTokenFile, trimmed, 0o600)
}

func (d *Daemon) loadDeleteIntent() (*deleteIntent, bool, error) {
	var in deleteIntent
	ok, err := d.st.ReadJSON(deleteIntentFile, &in)
	if err != nil || !ok {
		return nil, ok, err
	}
	return &in, true, nil
}

func (d *Daemon) saveDeleteIntent(in deleteIntent) error {
	return d.st.WriteJSON(deleteIntentFile, in, 0o600)
}

func (d *Daemon) removeDeleteIntent() error {
	if err := os.Remove(d.st.Path(deleteIntentFile)); err != nil && !errors.Is(err, os.ErrNotExist) {
		return err
	}
	return nil
}

func (d *Daemon) syncLocalAccountFromBinding(acct *mesh.Account) {
	if acct == nil {
		return
	}
	d.acctSave.Lock()
	d.mu.Lock()
	var next LocalAccountState
	var prevAccountID string
	var hadEnt bool
	if d.localAcct != nil {
		prevAccountID = d.localAcct.AccountID
		hadEnt = len(bytes.TrimSpace(d.localAcct.EntitlementRaw)) > 0
		next = *d.localAcct
	}
	resolvedID := acct.AccountID
	if resolvedID == "" {
		resolvedID = acct.Sub
	}
	accountSwitched := prevAccountID != "" && resolvedID != "" && prevAccountID != resolvedID
	if accountSwitched {
		d.clearEntitlementCountsLocked()
	}
	if accountSwitched && hadEnt {
		zeroSecretBytes(d.localAcct.EntitlementRaw)
		next.EntitlementRaw = nil
	}
	if acct.AccountID != "" {
		next.AccountID = acct.AccountID
	} else if next.AccountID == "" {
		next.AccountID = acct.Sub
	}
	if acct.LoginURL != "" {
		next.LoginURL = acct.LoginURL
	}
	if acct.Provider != "" {
		next.Provider = acct.Provider
	}
	d.localAcct = &next
	snapshot := next
	snapshot.EntitlementRaw = nil
	d.mu.Unlock()
	if accountSwitched {
		d.clearVouchesLocked()
	}
	if err := d.persistLocalAccountState(&snapshot); err != nil {
		d.opt.Logf("%s: %v", accountStateFile, err)
	}
	if accountSwitched && hadEnt {
		if err := d.persistEntitlementToken(nil); err != nil {
			d.opt.Logf("%s: %v", entitlementTokenFile, err)
		}
	}
	d.setSignedOutMarker(false)
	d.signInEndsRequestLocked()
	d.acctSave.Unlock()
	d.liftDeletionHold() // this node's own bind: a sign-in
	d.reconcileAccountUplinks(accountSwitched && hadEnt)
}

// entitlementToken returns the current in-memory signed entitlement JWT, or "" when none is set.
func (d *Daemon) entitlementToken() string {
	d.mu.Lock()
	defer d.mu.Unlock()
	if d.localAcct == nil || len(d.localAcct.EntitlementRaw) == 0 {
		return ""
	}
	return strings.TrimSpace(string(d.localAcct.EntitlementRaw))
}

// withEntitlement attaches the daemon's current signed entitlement JWT to ctx when present so
// outbound relay client and tunnel dials authenticate identically to uplinks.
func (d *Daemon) withEntitlement(ctx context.Context) context.Context {
	return relay.WithEntitlement(ctx, d.entitlementToken())
}

// LoadEntitlementToken reads the persisted entitlement.token from st (if present) for standalone
// dialers such as goat2-pen pipe. Missing or empty files return "".
func LoadEntitlementToken(st *state.Store) string {
	if st == nil {
		return ""
	}
	raw, err := os.ReadFile(st.Path(entitlementTokenFile))
	if err != nil {
		return ""
	}
	tok := strings.TrimSpace(string(raw))
	zeroSecretBytes(raw)
	return tok
}

// accountSignedOutFile marks an explicit local sign-out while mesh.json remains bound:
// AccountStatus reports SignedIn=false and entitlementRefreshLoop does not silently recreate localAcct.
const accountSignedOutFile = "account-signed-out"

func (d *Daemon) setSignedOutMarker(on bool) {
	if d.st == nil {
		return
	}
	if on {
		if err := d.st.WriteAtomic(accountSignedOutFile, []byte("1\n"), 0o600); err != nil {
			d.opt.Logf("%s: %v", accountSignedOutFile, err)
		}
		return
	}
	if err := os.Remove(d.st.Path(accountSignedOutFile)); err != nil && !errors.Is(err, os.ErrNotExist) {
		d.opt.Logf("%s: %v", accountSignedOutFile, err)
	}
}

func (d *Daemon) isSignedOutMarker() bool {
	if d.st == nil {
		return false
	}
	_, err := os.Stat(d.st.Path(accountSignedOutFile))
	return err == nil
}

// allowRelayUplinks reports whether the daemon is permitted to open relay uplinks.
// When ZeroRelayAnonymous is true, anonymous mode (no active local account or entitlement) holds
// zero relay uplinks at boot and after logout or account deletion, unless the node is meant to be
// reached (reach.go: another member in its mesh, or a live join invite).
// It answers whether the node is meant to have uplinks, not whether they may open now: an account
// deletion's hold (deletionHolds) is checked separately under relaysMu by startUplinks, which halts
// with "account-deleted", and redialUplinks never touches halted slots.
func (d *Daemon) allowRelayUplinks() bool {
	token := d.entitlementToken()
	if d.opt.StrictRelayEntitlement {
		return entitlementAllowsRelay(token)
	}
	if !d.opt.ZeroRelayAnonymous {
		return true
	}
	if EntitlementRefusesRelay(token) {
		return false
	}
	return d.signedIn() || d.meantToBeReached()
}

// signedIn reports an active local account or entitlement.
func (d *Daemon) signedIn() bool {
	d.mu.Lock()
	defer d.mu.Unlock()
	return d.localAcct != nil && (strings.TrimSpace(d.localAcct.AccountID) != "" || len(d.localAcct.EntitlementRaw) > 0)
}

// accountDeletedHoldFile marks a gated node whose account deletion disconnected its relay uplinks: they stay down,
// across logouts, rechecks and restarts, until a sign-in removes it.
const accountDeletedHoldFile = "account-deleted.hold"

// deletionHolds reports that account deletion keeps a gated node's uplinks down: a deletion is running, or one set the
// hold and no sign-in has lifted it since. It reads no halt label, which logouts and stops rewrite, and no "signed in"
// state: an account reloaded at startup after a deletion crashed before clearing it is not a sign-in.
func (d *Daemon) deletionHolds() bool {
	if !d.opt.ZeroRelayAnonymous {
		return false
	}
	return d.isAccountDeleting() || d.deletionHold.Load()
}

// setDeletionHold records or lifts the hold, in accountDeletedHoldFile and in memory. Both directions fail closed: a
// hold is on in memory only once its file is written, and a lift whose removal fails leaves the file, so a restart holds
// again (and a signed-in node lifts it again). Callers hold relaysMu, which orders a deletion's hold with every lift.
func (d *Daemon) setDeletionHold(on bool) error {
	if on {
		if err := d.st.WriteAtomic(accountDeletedHoldFile, []byte("1\n"), 0o600); err != nil {
			return fmt.Errorf("persist the relay hold: %w", err)
		}
		d.deletionHold.Store(true)
		// A relay seen up before the hold no longer counts for the advice (lanadvice.go); relaysMu is held.
		d.relayReachedUp.Store(false)
		d.relayLastUp.Store(0)
		return nil
	}
	d.deletionHold.Store(false)
	if err := os.Remove(d.st.Path(accountDeletedHoldFile)); err != nil && !errors.Is(err, os.ErrNotExist) {
		return fmt.Errorf("remove the relay hold: %w", err)
	}
	return nil
}

// beginAccountDeletion marks a deletion as running, or reports one already is. It takes relaysMu so the start lands
// wholly before or after a lanAdvice decision and its publication (slice 2a review r2), and clears the relay latch:
// a deletion keeps the uplinks down, so a relay seen up before it no longer counts.
func (d *Daemon) beginAccountDeletion() bool {
	d.relaysMu.Lock()
	defer d.relaysMu.Unlock()
	if !d.accountDeleting.CompareAndSwap(false, true) {
		return false
	}
	d.relayReachedUp.Store(false)
	d.relayLastUp.Store(0)
	return true
}

// liftDeletionHold lifts the hold on a sign-in on this node: SetLocalAccountState, SetEntitlementToken (non-empty) and
// this node's own account bind call it; startup and reach rechecks never do. It decides again under relaysMu: a lift
// that saw the account before a deletion ran finds the node signed out (or a deletion running) and leaves that
// deletion's hold alone.
func (d *Daemon) liftDeletionHold() {
	if !d.signedIn() {
		return
	}
	if !d.deletionHold.Load() {
		return
	}
	if h := d.testHooks.holdLift.Load(); h != nil {
		(*h)()
	}
	d.relaysMu.Lock()
	defer d.relaysMu.Unlock()
	if d.isAccountDeleting() || !d.signedIn() {
		return
	}
	if err := d.setDeletionHold(false); err != nil {
		d.opt.Logf("%v", err)
	}
}

// SetEntitlementToken replaces the daemon's signed entitlement JWT (zeroing any prior bytes),
// persists or removes entitlement.token (0600), and reconciles or redials relay uplinks immediately
// so the updated header takes effect.
func (d *Daemon) SetEntitlementToken(token string) {
	token = strings.TrimSpace(token)
	var entBytes []byte
	if token != "" {
		entBytes = []byte(token)
	}
	d.acctSave.Lock()
	d.mu.Lock()
	var prevTok string
	if d.localAcct != nil {
		prevTok = strings.TrimSpace(string(d.localAcct.EntitlementRaw))
		zeroSecretBytes(d.localAcct.EntitlementRaw)
		d.localAcct.EntitlementRaw = entBytes
	} else if len(entBytes) > 0 {
		d.localAcct = &LocalAccountState{EntitlementRaw: entBytes}
	}
	d.mu.Unlock()
	if err := d.persistEntitlementToken([]byte(token)); err != nil {
		d.opt.Logf("%s: %v", entitlementTokenFile, err)
	}
	if token != "" {
		d.setSignedOutMarker(false)
	}
	d.signInEndsRequestLocked()
	d.acctSave.Unlock()
	d.liftDeletionHold() // a non-empty entitlement is a sign-in (coordinator 2026-12-04); an empty one is not signed in
	d.reconcileAccountUplinks(prevTok != token)
	d.pokeEntitlementRefresh()
}

// SetLocalAccountState replaces the daemon's cached local account state, explicitly zeroing any
// previously cached secret buffers, persisting non-secret metadata to account_state.json (0600)
// and any entitlement token to entitlement.token (0600). When st omits EntitlementRaw for the same
// account (or when no prior account ID was set), an existing entitlement token is preserved.
// When the daemon is running, uplinks are reconciled or redialed immediately to reflect the change.
func (d *Daemon) SetLocalAccountState(st *LocalAccountState) {
	_ = d.setLocalAccountState(context.Background(), st)
}

// setLocalAccountState replaces the daemon's cached local account state atomically under acctSave.
// When ctx is cancelled (e.g. a login flight forgotten by a concurrent logout/deletion) or a
// deletion is in progress while writing non-nil state, it aborts under acctSave before mutating
// localAcct, clearing account-signed-out, or lifting account-deleted.hold.
func (d *Daemon) setLocalAccountState(ctx context.Context, st *LocalAccountState) error {
	return d.setLocalAccountStateGuarded(ctx, st, nil)
}

func (d *Daemon) setLocalAccountStateGuarded(ctx context.Context, st *LocalAccountState, guard func() error) error {
	d.acctSave.Lock()
	if st != nil {
		if ctx != nil && ctx.Err() != nil {
			d.acctSave.Unlock()
			return errLoginFlightForgotten
		}
		if d.isAccountDeleting() {
			d.acctSave.Unlock()
			return login.ErrAccountDeleting
		}
		if guard != nil {
			if err := guard(); err != nil {
				d.acctSave.Unlock()
				return err
			}
		}
	}
	d.mu.Lock()
	clearVouches := st == nil || (d.localAcct != nil && d.localAcct.AccountID != "" && d.localAcct.AccountID != st.AccountID)
	if st == nil || (d.countAccountID != "" && d.countAccountID != st.AccountID) {
		d.clearEntitlementCountsLocked()
	}
	var prevTok string
	var preservedEnt []byte
	var preservedPush []string
	if prev := d.localAcct; prev != nil {
		prevTok = strings.TrimSpace(string(prev.EntitlementRaw))
		if st != nil && len(bytes.TrimSpace(st.EntitlementRaw)) == 0 && len(bytes.TrimSpace(prev.EntitlementRaw)) > 0 {
			if prev.AccountID == "" || prev.AccountID == st.AccountID {
				preservedEnt = slices.Clone(prev.EntitlementRaw)
			}
		}
		if st != nil && len(st.PushDeviceIDs) == 0 && len(prev.PushDeviceIDs) > 0 {
			if prev.AccountID != "" && prev.AccountID == st.AccountID {
				preservedPush = slices.Clone(prev.PushDeviceIDs)
			}
		}
		// The daemon owns the buffers it was handed (account deletion zeroes them), so a re-applied state, the same
		// LocalAccountState passed again, shares them with prev: zeroing those would wipe the bytes being applied.
		if st == nil || !sharesBytes(prev.EntitlementRaw, st.EntitlementRaw) {
			zeroSecretBytes(prev.EntitlementRaw)
		}
	}
	var nextTok string
	var entToPersist []byte
	var snapshot *LocalAccountState
	if st == nil {
		d.localAcct = nil
	} else {
		next := *st
		if len(preservedEnt) > 0 {
			next.EntitlementRaw = preservedEnt
		}
		if len(preservedPush) > 0 {
			next.PushDeviceIDs = preservedPush
		}
		next.Identities = slices.Clone(next.Identities)
		next.PushDeviceIDs = slices.Clone(next.PushDeviceIDs)
		d.localAcct = &next
		nextTok = strings.TrimSpace(string(next.EntitlementRaw))
		if nextTok != "" {
			entToPersist = []byte(nextTok)
		}
		cp := next
		cp.EntitlementRaw = nil
		snapshot = &cp
	}
	d.mu.Unlock()
	if clearVouches {
		d.clearVouchesLocked()
	}
	if err := d.persistLocalAccountState(snapshot); err != nil {
		d.opt.Logf("%s: %v", accountStateFile, err)
	}
	if err := d.persistEntitlementToken(entToPersist); err != nil {
		d.opt.Logf("%s: %v", entitlementTokenFile, err)
	}
	if st != nil && (strings.TrimSpace(st.AccountID) != "" || len(bytes.TrimSpace(st.EntitlementRaw)) > 0) {
		d.setSignedOutMarker(false)
	}
	d.signInEndsRequestLocked()
	d.acctSave.Unlock()
	d.liftDeletionHold() // a sign-in; a nil or empty state is not signed in and lifts nothing
	d.reconcileAccountUplinks(prevTok != nextTok)
	d.pokeEntitlementRefresh()
	d.pokeVouch()
	return nil
}

// AccountEarlyAccess carries non-secret tier and relay-quota metadata decoded from the local
// entitlement JWT for AccountStatus callers. Raw JWT bytes are never returned.
type AccountEarlyAccess struct {
	Status          string `json:"status"`
	RelayAllowed    bool   `json:"relayAllowed"`
	Tier            string `json:"tier"`
	HostsUsed       *int   `json:"hostsUsed,omitempty"`
	MaxHosts        int    `json:"maxHosts,omitempty"`
	PhonesUsed      *int   `json:"phonesUsed,omitempty"`
	MaxPhones       int    `json:"maxPhones,omitempty"`
	AllowProxy      bool   `json:"allowProxy"`
	MonthlyCapBytes uint64 `json:"monthlyCapBytes,omitempty"`
}

// AccountStatus summarizes the daemon's current account binding and local account state.
type AccountStatus struct {
	Bound       bool                    `json:"bound"`
	SignedIn    bool                    `json:"signedIn"`
	MeshID      string                  `json:"meshId,omitempty"`
	AcctGen     uint64                  `json:"acctGen"`
	AccountID   string                  `json:"accountId,omitempty"`
	Sub         string                  `json:"sub,omitempty"`
	LoginURL    string                  `json:"loginUrl,omitempty"`
	Provider    string                  `json:"provider,omitempty"`
	Deleting    bool                    `json:"deleting"`
	Identities  []login.AccountIdentity `json:"account_identities,omitempty"`
	PushDevices []string                `json:"pushDeviceIds,omitempty"`
	Uplink      string                  `json:"uplink"`
	EarlyAccess *AccountEarlyAccess     `json:"earlyAccess,omitempty"`
	MeshJoin    *AccountMeshJoinStatus  `json:"meshJoin,omitempty"`
	MeshVouch   *MeshVouchStatus        `json:"meshVouch,omitempty"`
	// FleetResetDisplaced is set while a fleet reset on another machine keeps this one off the account.
	FleetResetDisplaced *FleetDisplaced `json:"fleetResetDisplaced,omitempty"`
}

func decodeEntitlementEarlyAccess(rawJWT string) *AccountEarlyAccess {
	tok := strings.TrimSpace(rawJWT)
	if tok == "" {
		return nil
	}
	parts := strings.Split(tok, ".")
	if len(parts) != 3 {
		return nil
	}
	payloadBytes, err := base64.RawURLEncoding.DecodeString(parts[1])
	if err != nil || len(payloadBytes) == 0 {
		return nil
	}
	var claims struct {
		Tier            string `json:"tier"`
		RelayAllowed    *bool  `json:"relayAllowed"`
		Status          string `json:"status"`
		HostsUsed       *int   `json:"hostsUsed"`
		MaxHosts        int    `json:"maxHosts"`
		PhonesUsed      *int   `json:"phonesUsed"`
		MaxPhones       int    `json:"maxPhones"`
		CapBytes        uint64 `json:"capBytes"`
		MonthlyCapBytes uint64 `json:"monthlyCapBytes"`
	}
	if err := json.Unmarshal(payloadBytes, &claims); err != nil {
		return nil
	}
	if claims.Tier == "" && claims.RelayAllowed == nil && claims.CapBytes == 0 && claims.MonthlyCapBytes == 0 {
		return nil
	}
	tier := strings.ToLower(strings.TrimSpace(claims.Tier))
	relayAllowed := true
	if claims.RelayAllowed != nil {
		relayAllowed = *claims.RelayAllowed
	} else if tier == "waitlist" {
		relayAllowed = false
	}
	if tier == "" {
		if relayAllowed {
			tier = "free"
		} else {
			tier = "waitlist"
		}
	}
	status := strings.TrimSpace(claims.Status)
	if !relayAllowed || tier == "waitlist" {
		status = "waitlist"
		relayAllowed = false
	} else if status == "" || status == "early_access" || status == "earlyAccess" {
		status = "earlyAccess"
	}
	maxHosts := claims.MaxHosts
	maxPhones := claims.MaxPhones
	capBytes := claims.MonthlyCapBytes
	if capBytes == 0 {
		capBytes = claims.CapBytes
	}
	if relayAllowed {
		switch tier {
		case "ultra":
			if maxHosts == 0 {
				maxHosts = 100
			}
			// ultra is unmetered by default (capBytes == 0)
		case "pro":
			if maxHosts == 0 {
				maxHosts = 15
			}
			if maxPhones == 0 {
				maxPhones = 5
			}
			if capBytes == 0 {
				capBytes = 1073741824000
			}
		case "free":
			if maxHosts == 0 {
				maxHosts = 3
			}
			if maxPhones == 0 {
				maxPhones = 2
			}
			if capBytes == 0 {
				capBytes = 214748364800
			}
		}
	}
	return &AccountEarlyAccess{
		Status:          status,
		RelayAllowed:    relayAllowed,
		Tier:            tier,
		HostsUsed:       claims.HostsUsed,
		MaxHosts:        maxHosts,
		PhonesUsed:      claims.PhonesUsed,
		MaxPhones:       maxPhones,
		AllowProxy:      false,
		MonthlyCapBytes: capBytes,
	}
}

// AccountStatus returns the daemon's current account status snapshot, resolving canonical
// AccountID from delete_intent.json -> localAcct -> mesh.Account without silently overwriting a
// canonical AccountID with a provider Sub.
func (d *Daemon) AccountStatus() AccountStatus {
	// Read mesh view, acctGen, localAcct, signedIn, and deletion/signout markers atomically under
	// acctSave (lock order: acctSave -> meshMu -> mu) so AccountStatus never mixes two epochs.
	d.acctSave.Lock()
	v := d.view()
	intent, hasIntent, _ := d.loadDeleteIntent()
	acctGen := d.acctGen
	deleting := d.isAccountDeleting() || hasIntent
	signedOutMarker := d.isSignedOutMarker()
	signedIn := d.signedIn()
	out := AccountStatus{
		MeshID:   v.MeshID,
		AcctGen:  acctGen,
		Deleting: deleting,
	}
	if hasIntent && intent != nil {
		if intent.AccountID != "" {
			out.AccountID = intent.AccountID
		}
		if intent.LoginURL != "" {
			out.LoginURL = intent.LoginURL
		}
	}
	d.mu.Lock()
	if st := d.localAcct; st != nil {
		if out.AccountID == "" && st.AccountID != "" {
			out.AccountID = st.AccountID
		}
		if out.LoginURL == "" && st.LoginURL != "" {
			out.LoginURL = st.LoginURL
		}
		out.Provider = st.Provider
		out.Identities = slices.Clone(st.Identities)
		out.PushDevices = slices.Clone(st.PushDeviceIDs)
	}
	d.mu.Unlock()
	if v.Account != nil {
		out.Bound = true
		out.Sub = v.Account.Sub
		if out.AccountID == "" {
			if v.Account.AccountID != "" {
				out.AccountID = v.Account.AccountID
			} else {
				out.AccountID = v.Account.Sub
			}
		}
		if out.LoginURL == "" {
			out.LoginURL = v.Account.LoginURL
		}
		if out.Provider == "" {
			out.Provider = v.Account.Provider
		}
	}
	if out.Bound || out.AccountID != "" {
		out.EarlyAccess = decodeEntitlementEarlyAccess(d.entitlementToken())
		if out.EarlyAccess != nil {
			d.mu.Lock()
			if d.countAccountID == out.AccountID && !signedOutMarker && !deleting {
				if d.activeHosts != nil {
					n := *d.activeHosts
					out.EarlyAccess.HostsUsed = &n
				}
				if d.activePhones != nil {
					n := *d.activePhones
					out.EarlyAccess.PhonesUsed = &n
				}
			}
			d.mu.Unlock()
		}
	}
	out.SignedIn = signedIn && !out.Deleting && !signedOutMarker
	d.acctSave.Unlock()
	out.Uplink = d.uplinkState()
	out.MeshJoin = d.accountJoinStatus()
	out.MeshVouch = d.meshVouchStatus(out.AccountID, v)
	out.FleetResetDisplaced = d.fleetDisplaced(out.AccountID, v.MeshID)
	return out
}

func (d *Daemon) nodeName() string {
	v := d.view()
	if m, ok := v.Members[ident.B64.EncodeToString(d.id.SignPub)]; ok && m.Name != "" {
		return m.Name
	}
	d.cfgMu.Lock()
	name := d.cfg.Name
	d.cfgMu.Unlock()
	if name != "" {
		return name
	}
	return "pen"
}

// AccountLoginResult is the reply for control ops "account.login" and "account.login.complete".
type AccountLoginResult struct {
	Provider        string `json:"provider"`
	LoginURL        string `json:"loginUrl"`
	VerificationURI string `json:"verificationUri,omitempty"`
	UserCode        string `json:"userCode,omitempty"`
	DeviceCode      string `json:"deviceCode,omitempty"`
	Interval        int    `json:"interval,omitempty"`
	ExpiresIn       int    `json:"expiresIn,omitempty"`
	ExpiresAt       int64  `json:"expiresAt,omitempty"`
	NativeRequired  bool   `json:"nativeRequired,omitempty"`
	// Intent echoes login.IntentFleetReset, so a caller knows that this pen kept the sign-in apart; absent otherwise.
	Intent      string                 `json:"intent,omitempty"`
	Message     string                 `json:"message,omitempty"`
	Account     AccountStatus          `json:"account"`
	EarlyAccess *AccountEarlyAccess    `json:"earlyAccess,omitempty"`
	MeshJoin    *AccountMeshJoinStatus `json:"meshJoin,omitempty"`
}

// AccountLogin validates provider/loginUrl and initiates a real device flow for Google/GitHub, or
// returns structured native-exchange guidance for Apple Sign-In. When wait is true (or when
// AccountLoginComplete is called), it completes Wait -> Register -> mesh bind -> local state persist.
func (d *Daemon) AccountLogin(ctx context.Context, provider, loginURL string) (AccountLoginResult, error) {
	return d.accountLogin(ctx, provider, loginURL, login.IntentLogin, false)
}

// AccountLoginFor is AccountLogin for a sign-in with intent (login.IntentFleetReset is finished by FleetResetComplete only).
func (d *Daemon) AccountLoginFor(ctx context.Context, provider, loginURL, intent string) (AccountLoginResult, error) {
	return d.accountLogin(ctx, provider, loginURL, intent, false)
}

// AccountLoginComplete runs the full device flow (Start -> Wait -> Register -> bindAccount) and
// persists canonical LocalAccountState when sign-in succeeds.
func (d *Daemon) AccountLoginComplete(ctx context.Context, provider, loginURL string) (AccountLoginResult, error) {
	return d.accountLogin(ctx, provider, loginURL, login.IntentLogin, true)
}

func resolveLoginURL(override, saved string) string {
	for _, candidate := range []string{
		override,
		saved,
		os.Getenv(state.Env("LOGIN")),
		login.DefaultURL,
	} {
		if u := strings.TrimRight(strings.TrimSpace(candidate), "/"); u != "" {
			return u
		}
	}
	return ""
}

// AccountRedeemEarlyAccessCode redeems a GOAT-XXXX-XXXX early-access invite code via the login
// service. When the service returns a fresh signed relay entitlement JWT, it is persisted and
// applied to relay uplinks immediately (without exposing the raw token in the reply).
func (d *Daemon) AccountRedeemEarlyAccessCode(ctx context.Context, code, loginURL string) (login.EarlyAccessStatus, error) {
	if d.isAccountDeleting() {
		return login.EarlyAccessStatus{}, login.ErrAccountDeleting
	}
	normalized := login.NormalizeEarlyAccessCode(code)
	if !login.ValidEarlyAccessCode(normalized) {
		return login.EarlyAccessStatus{}, login.ErrInvalidEarlyAccessCode
	}
	loginURL = resolveLoginURL(loginURL, d.AccountStatus().LoginURL)
	if loginURL == "" {
		return login.EarlyAccessStatus{}, errors.New(login.NoServiceYet)
	}
	validatedURL, err := validPushGatewayURL(loginURL)
	if err != nil {
		return login.EarlyAccessStatus{}, fmt.Errorf("daemon: invalid login url: %w", err)
	}
	acctID := strings.TrimSpace(d.AccountStatus().AccountID)
	bearer := d.entitlementToken()
	res, err := login.New(validatedURL).RedeemEarlyAccessCode(ctx, d.id, acctID, bearer, normalized, d.now())
	if err != nil {
		return login.EarlyAccessStatus{}, err
	}
	d.cacheEntitlementCounts(acctID, res.ActiveHosts, res.ActivePhones)
	if ent := strings.TrimSpace(res.Entitlement); ent != "" {
		d.SetEntitlementToken(ent)
	} else if res.RelayAllowed || res.Redeemed {
		if ref, rerr := d.refreshAccountEntitlement(ctx, login.New(validatedURL), acctID); rerr == nil && ref != nil && strings.TrimSpace(ref.Entitlement) != "" {
			d.cacheEntitlementCounts(acctID, ref.ActiveHosts, ref.ActivePhones)
			d.SetEntitlementToken(ref.Entitlement)
		} else {
			d.pokeEntitlementRefresh()
		}
	}
	// Never return raw secret JWT bytes back over the control reply.
	res.Entitlement = ""
	return res, nil
}

// AccountLoginCompleteDevice completes an already-started device flow (Wait -> Register/Join ->
// bindAccount -> SetLocalAccountState) so callers can display verificationUri/userCode from
// AccountLogin before blocking on token polling.
func (d *Daemon) AccountLoginCompleteDevice(ctx context.Context, provider, loginURL string, st login.Start) (AccountLoginResult, error) {
	return d.AccountLoginCompleteDeviceWithOptions(ctx, provider, loginURL, st, false)
}

// AccountLoginCompleteDeviceWithOptions is AccountLoginCompleteDevice carrying host-side solo-mesh hints
// (such as whether <data_dir>/mesh/phones.json already lists paired devices).
func (d *Daemon) AccountLoginCompleteDeviceWithOptions(ctx context.Context, provider, loginURL string, st login.Start, hasHostPhones bool) (AccountLoginResult, error) {
	if d.isAccountDeleting() {
		return AccountLoginResult{}, login.ErrAccountDeleting
	}
	provider = strings.ToLower(strings.TrimSpace(provider))
	if provider == "" {
		provider = strings.ToLower(strings.TrimSpace(st.Provider))
	}
	if provider == "" {
		provider = login.ProviderGoogle
	}
	if provider == login.ProviderApple {
		return AccountLoginResult{}, errors.New("apple sign-in requires a native identity token exchange, not device flow")
	}
	if !login.ValidProvider(provider) {
		return AccountLoginResult{}, fmt.Errorf("unsupported account provider %q", provider)
	}
	loginURL = resolveLoginURL(loginURL, d.AccountStatus().LoginURL)
	if loginURL == "" {
		return AccountLoginResult{}, errors.New(login.NoServiceYet)
	}
	validatedURL, err := validPushGatewayURL(loginURL)
	if err != nil {
		return AccountLoginResult{}, fmt.Errorf("daemon: invalid login url: %w", err)
	}
	loginURL = validatedURL
	st.DeviceCode = strings.TrimSpace(st.DeviceCode)
	if st.DeviceCode == "" {
		return AccountLoginResult{}, errors.New("deviceCode is required to complete device login")
	}
	if d.loginFlights.intentOf(loginStartKey(st.DeviceCode)) == login.IntentFleetReset {
		// Refused before the code is asked for: asking redeems it.
		return AccountLoginResult{}, coded(codeFleetResetBlocked, "this sign-in was started to reset the account's fleet and cannot sign in")
	}
	if st.Interval < 1 {
		st.Interval = 2
	}
	if st.ExpiresIn <= 0 {
		st.ExpiresIn = 600
	}
	prov := strings.ToLower(strings.TrimSpace(st.Provider))
	if prov == "" {
		prov = provider
	}
	var expiresAt int64
	if st.ExpiresIn > 0 {
		expiresAt = d.now().Add(time.Duration(st.ExpiresIn) * time.Second).UnixMilli()
	}
	res := AccountLoginResult{
		Provider:        prov,
		LoginURL:        loginURL,
		VerificationURI: st.VerificationURI,
		UserCode:        st.UserCode,
		DeviceCode:      st.DeviceCode,
		Interval:        st.Interval,
		ExpiresIn:       st.ExpiresIn,
		ExpiresAt:       expiresAt,
		Account:         d.AccountStatus(),
	}
	deadline := time.Now().Add(time.Duration(st.ExpiresIn) * time.Second)
	return d.completeDeviceOnce(ctx, deviceLoginKey(loginURL, prov, st.DeviceCode), loginStartKey(st.DeviceCode), res, deadline, func(flightCtx context.Context) (AccountLoginResult, bool, error) {
		return d.redeemDeviceCode(flightCtx, res, st, prov, loginURL, deadline, hasHostPhones)
	})
}

// redeemDeviceCode polls st's device code until the sign-in finishes or deadline passes, then registers and binds
// the account (or joins tok.Mesh when the account already owns another mesh). redeemed reports that the service
// handed the token out, so the code cannot be polled again.
func (d *Daemon) redeemDeviceCode(ctx context.Context, res AccountLoginResult, st login.Start, prov, loginURL string, deadline time.Time, hasHostPhones bool) (_ AccountLoginResult, redeemed bool, _ error) {
	waitCtx, cancel := context.WithDeadline(ctx, deadline)
	defer cancel()
	cl := login.New(loginURL)
	tok, err := cl.Wait(waitCtx, d.id, st)
	if err != nil {
		return res, false, err
	}
	checkCanBind := func() error {
		if ctx.Err() != nil {
			return errLoginFlightForgotten
		}
		if d.isAccountDeleting() {
			return login.ErrAccountDeleting
		}
		if intent, hasIntent, _ := d.loadDeleteIntent(); hasIntent && intent != nil && !intent.RemoteDeleted {
			// Never silently drop an unfinished remote account deletion on a fresh sign-in.
			return login.ErrAccountDeleting
		}
		return nil
	}
	if err := checkCanBind(); err != nil {
		return res, true, err
	}
	// If the account already owns another mesh, branch into the fail-closed account-join flow BEFORE
	// calling RegisterWithResult, ClaimOwnerLineage, or setLocalAccountState (T1–T4).
	curMeshID := d.view().MeshID
	if tok.Mesh != nil && tok.Mesh.MeshID != "" && tok.Mesh.MeshID != curMeshID {
		return d.startAccountJoinFlow(ctx, res, tok, prov, loginURL, hasHostPhones)
	}
	// Joining/binding our own mesh supersedes any stale background join status.
	d.cancelAccountJoinNonBlocking(true)
	identities := slices.Clone(tok.Account.Identities)
	if len(identities) == 0 && tok.Account.Sub != "" {
		identities = []login.AccountIdentity{{
			Provider:    prov,
			ProviderSub: tok.Account.Sub,
			Email:       tok.Account.Email,
			DisplayName: tok.Account.DisplayName,
		}}
	}
	var entRaw []byte
	if ent := strings.TrimSpace(tok.Entitlement); ent != "" {
		entRaw = []byte(ent)
	}
	localState := &LocalAccountState{
		AccountID:      tok.Account.CanonicalAccountID(),
		Provider:       prov,
		LoginURL:       loginURL,
		Identities:     identities,
		EntitlementRaw: entRaw,
	}
	meshID := d.view().MeshID
	if meshID != "" {
		reg, err := cl.RegisterWithResult(ctx, d.id, tok.Assertion, meshID)
		if err != nil {
			if !errors.Is(err, login.ErrAssertionUsed) {
				return res, true, err
			}
			// Assertion already registered this node: fetch the post-register relayAllowed:true JWT via PoP refresh.
			if ref, rerr := d.refreshAccountEntitlement(ctx, cl, localState.AccountID); rerr == nil && ref != nil && strings.TrimSpace(ref.Entitlement) != "" {
				localState.EntitlementRaw = []byte(strings.TrimSpace(ref.Entitlement))
			}
		} else if reg != nil && strings.TrimSpace(reg.Entitlement) != "" {
			// Replace pre-register fail-closed JWT (relayAllowed: false) with the freshly minted
			// post-register JWT (relayAllowed: true) returned by POST /v1/mesh/register.
			localState.EntitlementRaw = []byte(strings.TrimSpace(reg.Entitlement))
		} else if len(localState.EntitlementRaw) == 0 || !entitlementAllowsRelay(string(localState.EntitlementRaw)) {
			if ref, rerr := d.refreshAccountEntitlement(ctx, cl, localState.AccountID); rerr == nil && ref != nil && strings.TrimSpace(ref.Entitlement) != "" {
				localState.EntitlementRaw = []byte(strings.TrimSpace(ref.Entitlement))
			}
		}
		// Fresh verified IdP re-sign-up after a prior account deletion in this daemon process:
		// claim maxGen + 1 with the active lineage ID while keeping tombstones & ReconcileView gen-1 rejection intact.
		if tok.Account.Sub != "" {
			if maxGen, hasTomb := d.ownerGuard.TombstoneMaxGen(tok.Account.Sub); hasTomb {
				if _, err := d.ClaimOwnerLineage(CanonicalOwnerLineage{
					AccountSub: tok.Account.Sub,
					LineageID:  meshID,
					MeshID:     meshID,
					Generation: maxGen + 1,
				}); err != nil {
					return res, true, err
				}
			}
		}
		bindAcct := &mesh.Account{
			LoginURL:  loginURL,
			LoginKey:  mesh.LoginKey{Kid: tok.LoginKey.Kid, Pub: tok.LoginKey.Pub},
			Sub:       tok.Account.Sub,
			AccountID: tok.Account.AccountID,
			Provider:  prov,
		}
		// Re-check right before mutating local state so a concurrent sign-out or deletion
		// that arrived during Register/Refresh cannot be overwritten by this flight.
		if err := checkCanBind(); err != nil {
			return res, true, err
		}
		// Apply local state & lift account-deleted.hold on this verified fresh sign-in BEFORE
		// pushAll runs inside bindAccountAndApply so multi-member re-sign-up doesn't stall behind halted uplinks.
		// setLocalAccountState re-checks ctx.Err() and isAccountDeleting() under acctSave.
		if err := d.setLocalAccountState(ctx, localState); err != nil {
			return res, true, err
		}
		if _, err := d.bindAccountAndApply(ctx, bindAcct, localState); err != nil {
			return res, true, err
		}
	} else {
		if err := checkCanBind(); err != nil {
			return res, true, err
		}
		if err := d.setLocalAccountState(ctx, localState); err != nil {
			return res, true, err
		}
	}
	d.clearFleetDisplaced()
	d.removeFleetResetPending()
	d.pokeEntitlementRefresh()
	joinState := "bound"
	if tok.Mesh != nil && tok.Mesh.MeshID != "" && tok.Mesh.MeshID == meshID {
		joinState = "joined"
	}
	if meshID != "" {
		d.setAccountJoinStatus(&AccountMeshJoinStatus{
			State:       joinState,
			MeshID:      meshID,
			Fingerprint: ident.Fingerprint(d.id.NoisePub),
			MemberCount: len(d.view().Members),
		})
	}
	res.Account = d.AccountStatus()
	res.EarlyAccess = res.Account.EarlyAccess
	res.MeshJoin = res.Account.MeshJoin
	return res, true, nil
}

func (d *Daemon) accountLogin(ctx context.Context, provider, loginURL, intent string, wait bool) (AccountLoginResult, error) {
	if !login.ValidIntent(intent) || (wait && intent == login.IntentFleetReset) {
		return AccountLoginResult{}, fmt.Errorf("unsupported sign-in intent %q", intent)
	}
	if d.isAccountDeleting() {
		return AccountLoginResult{}, login.ErrAccountDeleting
	}
	provider = strings.ToLower(strings.TrimSpace(provider))
	if provider == "" {
		provider = login.ProviderGoogle
	}
	if !login.ValidProvider(provider) {
		return AccountLoginResult{}, fmt.Errorf("unsupported account provider %q", provider)
	}
	loginURL = resolveLoginURL(loginURL, "")
	if loginURL == "" {
		return AccountLoginResult{}, errors.New(login.NoServiceYet)
	}
	validatedURL, err := validPushGatewayURL(loginURL)
	if err != nil {
		return AccountLoginResult{}, fmt.Errorf("daemon: invalid login url: %w", err)
	}
	loginURL = validatedURL
	if provider == login.ProviderApple {
		return AccountLoginResult{
			Provider:       login.ProviderApple,
			LoginURL:       loginURL,
			NativeRequired: true,
			Message:        "Apple Sign-In requires a native Apple identity token exchange via /v1/apple/signin rather than device flow.",
			Account:        d.AccountStatus(),
		}, nil
	}
	cl := login.New(loginURL)
	// Read before the service is asked: a sign-out while it answers ends this sign-in (#5558).
	fence := d.loginFlights.fenceNow()
	st, err := cl.StartWithIntent(ctx, d.id, d.nodeName(), provider, intent)
	if err != nil {
		return AccountLoginResult{}, err
	}
	st.DeviceCode = strings.TrimSpace(st.DeviceCode)
	life := time.Duration(st.ExpiresIn) * time.Second
	if life <= 0 {
		life = loginStartDefaultLife
	}
	if err := d.loginFlights.noteStartFor(st.DeviceCode, intent, fence, d.now().Add(life+loginStartGrace), d.now()); err != nil {
		if errors.Is(err, errLoginFlightForgotten) {
			return AccountLoginResult{}, err
		}
		d.opt.Logf("device login started, but not kept across a restart: %v", err)
	}
	prov := st.Provider
	if prov == "" {
		prov = provider
	}
	if wait {
		return d.AccountLoginCompleteDevice(ctx, prov, loginURL, st)
	}
	var expiresAt int64
	if st.ExpiresIn > 0 {
		expiresAt = d.now().Add(time.Duration(st.ExpiresIn) * time.Second).UnixMilli()
	}
	if intent != login.IntentFleetReset {
		intent = ""
	}
	return AccountLoginResult{
		Intent:          intent,
		Provider:        prov,
		LoginURL:        loginURL,
		VerificationURI: st.VerificationURI,
		UserCode:        st.UserCode,
		DeviceCode:      st.DeviceCode,
		Interval:        st.Interval,
		ExpiresIn:       st.ExpiresIn,
		ExpiresAt:       expiresAt,
		Account:         d.AccountStatus(),
	}, nil
}

// AccountLogoutResult is the reply for control op "account.logout".
type AccountLogoutResult struct {
	SignedOut bool `json:"signedOut"`
	// HadAccount reports that this node was signed in (an account or an entitlement) before the logout.
	HadAccount bool          `json:"hadAccount,omitempty"`
	MeshBound  bool          `json:"meshBound"`
	RelayMode  string        `json:"relayMode"`
	Account    AccountStatus `json:"account"`
}

// AccountLogout clears local cached account state and secrets, removes account_state.json,
// notifies OnPushRevoke for any cached push devices, reconciles uplinks in zero-relay anonymous
// mode, and reports truthful mesh/relay state.
func (d *Daemon) AccountLogout() (AccountLogoutResult, error) {
	return d.AccountLogoutContext(context.Background())
}

// AccountLogoutContext is AccountLogout bound to ctx for remote push revocation callbacks.
func (d *Daemon) AccountLogoutContext(ctx context.Context) (AccountLogoutResult, error) {
	res, _, err := d.accountLogout(ctx, false)
	return res, err
}

// accountLogout signs out. requested signs out only for a pending goat2-pen logout request (signout.go), decided under
// acctSave like every sign-in, which ends a request in the same hold: a sign-in that came first leaves no request to
// honour, and one that comes after wins. ran reports a sign-out that ran.
// Sign-outs run one at a time (logoutMu), push revocation and teardown included, so one cannot end a request while
// another's revocation still runs. A failed write of the cleared account files still revokes and tears down (the node is
// signed out in memory) and then returns the error, keeping any request for a retry.
func (d *Daemon) accountLogout(ctx context.Context, requested bool) (_ AccountLogoutResult, ran bool, _ error) {
	var accountID string
	var pushDevices []string
	var hadEnt, hadAccount bool
	if requested {
		if h := d.testHooks.signOutRequest.Load(); h != nil {
			(*h)()
		}
	}
	d.logoutMu.Lock()
	defer d.logoutMu.Unlock()
	d.acctSave.Lock()
	if requested && !SignOutPending(d.st) {
		d.acctSave.Unlock()
		return AccountLogoutResult{}, false, nil
	}
	gen := d.bumpAcctGenLocked()
	// The fence first (#5558): once the sign-out has changed anything, no sign-in started before it may finish, even
	// after a crash and a restart. It cancels the live flights under acctSave, so no racing redeemDeviceCode can clear
	// account-signed-out or re-bind after this sign-out.
	fenceErr := d.loginFlights.forget()
	d.mu.Lock()
	d.clearEntitlementCountsLocked()
	if prev := d.localAcct; prev != nil {
		accountID = prev.AccountID
		pushDevices = slices.Clone(prev.PushDeviceIDs)
		hadEnt = len(prev.EntitlementRaw) > 0
		hadAccount = hadEnt || strings.TrimSpace(prev.AccountID) != ""
		zeroSecretBytes(prev.EntitlementRaw)
		prev.Identities = nil
		prev.PushDeviceIDs = nil
		d.localAcct = nil
	}
	d.mu.Unlock()
	d.clearVouchesLocked()
	acctErr := d.persistLocalAccountState(nil)
	entErr := d.persistEntitlementToken(nil)
	roomKeyErr := d.roomKeys.clear()
	d.phoneAdmits.clearAll()
	qrErr := d.pending.clearQRChallenges()
	var tempWebErr error
	if d.tempWeb != nil {
		_, tempWebErr = d.tempWeb.revokeAll(d.now())
	}
	d.setSignedOutMarker(true)
	// Cancel any background account-join worker BEFORE releasing acctSave or closing clients so it cannot clear
	// account-signed-out or re-bind after sign-out. Non-blocking under acctSave to prevent deadlock.
	d.cancelAccountJoinNonBlocking(true)
	d.clearFleetDisplaced()
	d.removeFleetResetPending()
	d.acctSave.Unlock()
	d.closeAccountVerifiedClients()
	d.closeTempWebClients(nil)
	persistErr := errors.Join(fenceErr, acctErr, entErr, roomKeyErr, qrErr, tempWebErr)
	if len(pushDevices) > 0 && d.opt.OnPushRevoke != nil {
		if accountID == "" {
			if v := d.view(); v != nil && v.Account != nil {
				if v.Account.AccountID != "" {
					accountID = v.Account.AccountID
				} else {
					accountID = v.Account.Sub
				}
			}
		}
		pctx, cancel := pushRevokeContext(ctx)
		if err := d.opt.OnPushRevoke(pctx, accountID, pushDevices); err != nil {
			d.opt.Logf("push revoke on logout: %v", err)
		}
		cancel()
	}
	relayMode := "relay-active"
	if d.opt.ZeroRelayAnonymous {
		relayMode = "zero-relay-anonymous"
		// A node still meant to be reached (reach.go) keeps its uplinks: stopping them here only had the next recheck
		// dial them again. Decided under relaysMu, like startUplinks.
		d.relaysMu.Lock()
		keep := d.allowRelayUplinks()
		if !keep {
			d.stopUplinks("signed-out")
			d.publishRelaysLocked()
		}
		d.relaysMu.Unlock()
		if keep && hadEnt {
			d.redialUplinks() // the kept uplinks dial again without the entitlement
		}
	} else if hadEnt {
		d.redialUplinks()
	}
	if persistErr != nil {
		return AccountLogoutResult{}, true, persistErr
	}
	// After the teardown, so a goat2-pen logout waiting on the request returns only once the relay is down; and only
	// when no sign-in came since this one cleared the account (a request left now asks for a newer sign-out).
	d.acctSave.Lock()
	if d.acctGen == gen {
		d.dropSignOutRequest()
	}
	d.acctSave.Unlock()
	return AccountLogoutResult{
		SignedOut:  true,
		HadAccount: hadAccount,
		MeshBound:  d.view().Account != nil,
		RelayMode:  relayMode,
		Account:    d.AccountStatus(),
	}, true, nil
}

// DeleteAccountOptions configures the 6-step DELETE /v1/account cascade.
type DeleteAccountOptions struct {
	AccountID       string   `json:"accountId,omitempty"`
	LoginURL        string   `json:"loginUrl,omitempty"`
	DisconnectRelay bool     `json:"disconnectRelay,omitempty"`
	PushDeviceIDs   []string `json:"pushDeviceIds,omitempty"`
	Confirm         bool     `json:"confirm,omitempty"`
	ConfirmPhrase   string   `json:"confirmPhrase,omitempty"`
}

// DeleteAccountStep records the outcome of one named step in DeleteAccountCascade.
type DeleteAccountStep struct {
	Step   string `json:"step"`
	Status string `json:"status"` // "ok", "skipped", "failed"
	Detail string `json:"detail,omitempty"`
}

// DeleteAccountResult is the deterministic 6-step result of DeleteAccountCascade.
type DeleteAccountResult struct {
	AccountID     string              `json:"accountId,omitempty"`
	Completed     bool                `json:"completed"`
	Deleted       bool                `json:"deleted"`
	NeedsApproval bool                `json:"needsApproval,omitempty"`
	Status        string              `json:"status,omitempty"`
	Message       string              `json:"message,omitempty"`
	Error         string              `json:"error,omitempty"`
	Steps         []DeleteAccountStep `json:"steps,omitempty"`
}

// DeleteAccountCascade runs the deterministic 6-step account deletion cascade (requiring explicit
// Confirm=true && ConfirmPhrase=="DELETE ACCOUNT" before running any destructive step):
//  1. freeze_admissions: persist durable delete_intent.json (0600), block admissions/invites, close kind 0x04 sessions
//  2. delete_remote_account: call signed DELETE /v1/account FIRST before wiping local state so retry always works
//  3. revoke_devices_and_push: revoke all service clients (bumping gen and notifying holders) and push devices
//  4. unbind_mesh_account: unbind the mesh account record and push to peers
//  5. clear_local_state: zero/clear local account state, forgets/pending, remove account_state.json and delete_intent.json
//  6. disconnect_account_uplinks: disconnect relay uplinks when DisconnectRelay/ZeroRelayAnonymous is active (else skipped)
func (d *Daemon) DeleteAccountCascade(ctx context.Context, opts DeleteAccountOptions) (DeleteAccountResult, error) {
	if !opts.Confirm || opts.ConfirmPhrase != DeleteAccountConfirmPhrase {
		acctID := opts.AccountID
		if acctID == "" {
			acctID = d.AccountStatus().AccountID
		}
		return DeleteAccountResult{
			AccountID:     acctID,
			Completed:     false,
			Deleted:       false,
			NeedsApproval: true,
			Status:        "needs_approval",
			Message:       "Account deletion is irreversible; confirm explicitly before deleting.",
		}, nil
	}

	if !d.beginAccountDeletion() {
		return DeleteAccountResult{
			Error: login.ErrAccountDeleting.Error(),
		}, login.ErrAccountDeleting
	}
	defer d.accountDeleting.Store(false)

	v := d.view()
	prevIntent, hasIntent, intentLoadErr := d.loadDeleteIntent()
	intent := deleteIntent{
		StartedAtMs: d.now().UnixMilli(),
	}
	if hasIntent && prevIntent != nil {
		// Never reuse an already-finished remote delete intent from a different account.
		if !prevIntent.RemoteDeleted || opts.AccountID == "" || prevIntent.AccountID == "" || prevIntent.AccountID == opts.AccountID {
			intent = *prevIntent
		}
	}

	// Resolve canonical accountId and loginUrl: delete_intent.json -> opts -> localAcct -> mesh.Account.
	accountID := intent.AccountID
	loginURL := intent.LoginURL
	if accountID == "" {
		accountID = opts.AccountID
	}
	if loginURL == "" {
		loginURL = opts.LoginURL
	}
	pushDevices := slices.Clone(opts.PushDeviceIDs)

	hasRemoteAccountBinding := v != nil && v.Account != nil
	d.mu.Lock()
	if st := d.localAcct; st != nil {
		if len(st.EntitlementRaw) > 0 {
			hasRemoteAccountBinding = true
		}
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
			if v.Account.AccountID != "" {
				accountID = v.Account.AccountID
			} else {
				accountID = v.Account.Sub
			}
		}
		if loginURL == "" {
			loginURL = v.Account.LoginURL
		}
	}
	intent.AccountID = accountID
	intent.LoginURL = loginURL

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

	// Step 1: freeze_admissions (persist durable delete_intent.json BEFORE any destructive step).
	// A gated node first persists its relay hold, so no crash, kill or write failure leaves a deleted account's node
	// that a restart puts back on the relay; without the hold nothing is deleted. On the way out, a deletion that left the
	// account in place (it failed before clearing it) lifts the hold again, so a later plain logout is not held.
	if d.opt.ZeroRelayAnonymous {
		d.relaysMu.Lock()
		holdErr := d.setDeletionHold(true)
		d.relaysMu.Unlock()
		if holdErr != nil {
			res.Steps = append(res.Steps, DeleteAccountStep{Step: "freeze_admissions", Status: "failed", Detail: holdErr.Error()})
			for _, stepName := range []string{"delete_remote_account", "revoke_devices_and_push", "unbind_mesh_account", "clear_local_state", "disconnect_account_uplinks"} {
				res.Steps = append(res.Steps, DeleteAccountStep{
					Step:   stepName,
					Status: "skipped",
					Detail: "blocked: the relay hold could not be persisted; nothing deleted",
				})
			}
			res.Error = holdErr.Error()
			return res, holdErr
		}
		defer func() {
			d.relaysMu.Lock()
			defer d.relaysMu.Unlock()
			if d.signedIn() {
				if err := d.setDeletionHold(false); err != nil {
					d.opt.Logf("%v", err)
				}
			}
		}()
	}
	intentSaveErr := d.saveDeleteIntent(intent)
	d.acctSave.Lock()
	d.bumpAcctGenLocked()
	fenceErr := d.loginFlights.forget()
	d.cancelAccountJoinNonBlocking(true)
	d.phoneAdmits.clearAll()
	var tempWebFreezeErr error
	if d.tempWeb != nil {
		_, tempWebFreezeErr = d.tempWeb.revokeAll(d.now())
	}
	d.acctSave.Unlock()
	d.closeTempWebClients(nil)
	closedAcct := d.closeAllAccountSessions()
	clearedPending, pendErr := d.pending.clearAll()
	cancelledInvites, invErr := d.inviteBook().CancelAllLive(d.now())
	clearedSvcInvites := d.clearServiceInvites()
	if err := errors.Join(fenceErr, intentLoadErr, intentSaveErr, tempWebFreezeErr, pendErr, invErr); err != nil {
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
			Detail: fmt.Sprintf("closed=%d pending=%d invites=%d serviceInvites=%d intentPersisted=true", closedAcct, clearedPending, cancelledInvites, clearedSvcInvites),
		})
	}

	// Step 2: delete_remote_account (runs BEFORE destructive local wipe so retries preserve accountId + loginUrl).
	remoteBlocked := false
	if intent.RemoteDeleted {
		res.Steps = append(res.Steps, DeleteAccountStep{
			Step:   "delete_remote_account",
			Status: "skipped",
			Detail: "already deleted remotely in prior attempt",
		})
	} else if (accountID == "" && (v == nil || v.Account == nil)) || (loginURL == "" && !hasRemoteAccountBinding) {
		// Nothing remotely bound/configured; persist RemoteDeleted=true before clearing local state so
		// the invariant "delete_intent.json is removed only when RemoteDeleted is true" always holds.
		intent.RemoteDeleted = true
		if saveErr := d.saveDeleteIntent(intent); saveErr != nil {
			recordErr(saveErr)
		}
		res.Steps = append(res.Steps, DeleteAccountStep{
			Step:   "delete_remote_account",
			Status: "skipped",
			Detail: "no login service or account id configured",
		})
	} else if loginURL == "" || accountID == "" {
		// A bound/entitled remote account exists but loginURL or accountID is missing: refuse to
		// orphan the remote account or remove delete_intent.json before remote deletion completes.
		err := errors.New("cannot delete remote account without login URL and account ID")
		recordErr(err)
		remoteBlocked = true
		res.Steps = append(res.Steps, DeleteAccountStep{
			Step:   "delete_remote_account",
			Status: "failed",
			Detail: err.Error(),
		})
	} else {
		if _, err := login.New(loginURL).DeleteAccount(ctx, d.id, accountID, d.now()); err != nil {
			if hasIntent && errors.Is(err, login.ErrAccountNotFound) {
				// On retry of an existing persisted intent, HTTP 404 indicates a previous attempt
				// already deleted the remote account (e.g. response lost before intent was updated).
				intent.RemoteDeleted = true
				if saveErr := d.saveDeleteIntent(intent); saveErr != nil {
					recordErr(saveErr)
				}
				res.Steps = append(res.Steps, DeleteAccountStep{
					Step:   "delete_remote_account",
					Status: "ok",
					Detail: "already deleted remotely (404 on retry of persisted intent)",
				})
			} else {
				recordErr(err)
				remoteBlocked = true
				res.Steps = append(res.Steps, DeleteAccountStep{
					Step:   "delete_remote_account",
					Status: "failed",
					Detail: err.Error(),
				})
			}
		} else {
			intent.RemoteDeleted = true
			if err := d.saveDeleteIntent(intent); err != nil {
				recordErr(err)
			}
			res.Steps = append(res.Steps, DeleteAccountStep{
				Step:   "delete_remote_account",
				Status: "ok",
				Detail: "deleted remotely",
			})
		}
	}

	if remoteBlocked {
		// Preserve delete_intent.json, localAcct, and mesh binding intact so a retry can complete cleanly.
		for _, stepName := range []string{"revoke_devices_and_push", "unbind_mesh_account", "clear_local_state", "disconnect_account_uplinks"} {
			res.Steps = append(res.Steps, DeleteAccountStep{
				Step:   stepName,
				Status: "skipped",
				Detail: "blocked: remote account deletion failed; local state preserved for retry",
			})
		}
		res.Completed = false
		res.Deleted = false
		if firstErr != nil {
			res.Error = firstErr.Error()
		}
		return res, firstErr
	}

	// Step 3: revoke_devices_and_push
	revokedClients, closedClientSessions, revokedClientIDs := d.revokeAllServiceClientsWithIDs()
	for _, cid := range revokedClientIDs {
		if cid != "" && !slices.Contains(pushDevices, cid) {
			pushDevices = append(pushDevices, cid)
		}
	}
	var pushErr error
	pushInvoked := false
	if len(pushDevices) > 0 && d.opt.OnPushRevoke != nil {
		pushInvoked = true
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
	} else if !pushInvoked && d.opt.OnPushRevoke == nil {
		detail := fmt.Sprintf("push revoker not configured (clients=%d sessions=%d pushDevices=%d)", revokedClients, closedClientSessions, len(pushDevices))
		status := "skipped"
		if len(pushDevices) == 0 && (revokedClients > 0 || closedClientSessions > 0) {
			status = "ok"
			detail = fmt.Sprintf("clients=%d sessions=%d pushDevices=0", revokedClients, closedClientSessions)
		}
		res.Steps = append(res.Steps, DeleteAccountStep{
			Step:   "revoke_devices_and_push",
			Status: status,
			Detail: detail,
		})
	} else if !pushInvoked && revokedClients == 0 && closedClientSessions == 0 {
		res.Steps = append(res.Steps, DeleteAccountStep{
			Step:   "revoke_devices_and_push",
			Status: "skipped",
			Detail: "no push devices or service clients to revoke",
		})
	} else {
		res.Steps = append(res.Steps, DeleteAccountStep{
			Step:   "revoke_devices_and_push",
			Status: "ok",
			Detail: fmt.Sprintf("clients=%d sessions=%d pushDevices=%d", revokedClients, closedClientSessions, len(pushDevices)),
		})
	}

	// Step 4: unbind_mesh_account
	oldBoundSub := ""
	if curBound := d.view().Account; curBound != nil {
		oldBoundSub = curBound.Sub
	}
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
		if oldBoundSub != "" {
			d.ownerGuard.ForceReleaseOwnerLineage(oldBoundSub)
		}
		res.Steps = append(res.Steps, DeleteAccountStep{
			Step:   "unbind_mesh_account",
			Status: "ok",
			Detail: "mesh account unbound",
		})
	}

	// Step 5: clear_local_state
	clearedForgets, forgetErr := d.forgets.clearAll()
	_, pendErr2 := d.pending.clearAll()
	d.acctSave.Lock()
	d.mu.Lock()
	d.clearEntitlementCountsLocked()
	if st := d.localAcct; st != nil {
		zeroSecretBytes(st.EntitlementRaw)
		st.Identities = nil
		st.PushDeviceIDs = nil
		d.localAcct = nil
	}
	d.mu.Unlock()
	d.clearVouchesLocked()
	acctFileErr := d.persistLocalAccountState(nil)
	fenceErr2 := d.loginFlights.forget()
	d.cancelAccountJoinNonBlocking(true)
	d.clearFleetDisplaced()
	d.removeFleetResetPending()
	entFileErr := d.persistEntitlementToken(nil)
	roomKeyErr := d.roomKeys.clear()
	var tempWebClearErr error
	if d.tempWeb != nil {
		_, tempWebClearErr = d.tempWeb.revokeAll(d.now())
	}
	var loginFileErr error
	if d.st != nil {
		if err := os.Remove(d.st.Path("login.json")); err != nil && !errors.Is(err, os.ErrNotExist) {
			loginFileErr = err
		}
	}
	d.acctSave.Unlock()
	d.closeTempWebClients(nil)
	var intentRmErr error
	// Remove delete_intent.json ONLY once RemoteDeleted is true and local credential files are gone.
	// Never remove an unfinished intent whose remote delete has not succeeded yet.
	if intent.RemoteDeleted && acctFileErr == nil && entFileErr == nil {
		intentRmErr = d.removeDeleteIntent()
	}
	if err := errors.Join(forgetErr, fenceErr2, pendErr2, acctFileErr, entFileErr, roomKeyErr, tempWebClearErr, loginFileErr, intentRmErr); err != nil {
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
	if h := d.testHooks.deleteBeforeUplinks.Load(); h != nil {
		(*h)()
	}
	d.closeAllAccountSessions()
	if opts.DisconnectRelay || d.opt.ZeroRelayAnonymous {
		d.relaysMu.Lock()
		// A gated node's hold is on since step 1: only a sign-in reopens them (reach.go), whatever the node is meant for.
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
			Status: "skipped",
			Detail: "relay uplinks kept active (not in zero-relay mode)",
		})
	}

	res.Completed = firstErr == nil
	res.Deleted = res.Completed
	if firstErr != nil {
		res.Error = firstErr.Error()
	}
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
	clientsRevoked, sessionsClosed, _ = d.revokeAllServiceClientsWithIDs()
	return clientsRevoked, sessionsClosed
}

func (d *Daemon) revokeAllServiceClientsWithIDs() (clientsRevoked, sessionsClosed int, clientIDs []string) {
	d.mu.Lock()
	d.svc.mu.Lock()
	var unconfirmed []relay.Conn
	var handshakes []chan struct{}
	for _, reg := range d.svc.byName {
		hadClients := len(reg.clients) > 0
		clientsRevoked += len(reg.clients)
		for _, entry := range reg.clients {
			if entry.ID != "" {
				clientIDs = append(clientIDs, entry.ID)
			}
		}
		reg.clients = nil
		reg.clientsByID = nil
		if reg.invite != nil {
			zeroSecretBytes(reg.invite.psk)
			reg.invite = nil
		}
		if hadClients {
			// Bump generation and advance vouched locally so revoked phones get 4403 errUnlisted
			// instead of looping on 4401; do not push unsolicited "t":"clients" lines onto the
			// service holder stream, which expects "t":"clients" only as an op reply.
			reg.gen++
			reg.vouched = reg.gen
		}
		u, h := reg.handshakesLocked(func(hs *handshake) bool { return true })
		unconfirmed = append(unconfirmed, u...)
		handshakes = append(handshakes, h...)
	}
	d.svc.mu.Unlock()
	mine, waits := d.selectLocked(func(l *live) bool { return l.client })
	d.mu.Unlock()

	d.closeAndWait(mine, waits)
	closeHandshakes(unconfirmed, handshakes)
	return clientsRevoked, len(waits), clientIDs
}

func pushRevokeContext(ctx context.Context) (context.Context, context.CancelFunc) {
	if ctx == nil {
		return context.WithTimeout(context.Background(), pushRevokeTimeout)
	}
	if _, hasDeadline := ctx.Deadline(); hasDeadline {
		return ctx, func() {}
	}
	return context.WithTimeout(ctx, pushRevokeTimeout)
}

// pruneLocalPushDevices deduplicates deviceIDs, removes them from cached local PushDeviceIDs
// (persisting account_state.json when changed), and resolves the active account ID.
func (d *Daemon) pruneLocalPushDevices(deviceIDs []string) (accountID string, unique []string) {
	if len(deviceIDs) == 0 {
		return "", nil
	}
	for _, id := range deviceIDs {
		id = strings.TrimSpace(id)
		if id != "" && !slices.Contains(unique, id) {
			unique = append(unique, id)
		}
	}
	if len(unique) == 0 {
		return "", nil
	}
	var snapshot *LocalAccountState
	d.acctSave.Lock()
	d.mu.Lock()
	if st := d.localAcct; st != nil {
		accountID = st.AccountID
		if len(st.PushDeviceIDs) > 0 {
			kept := make([]string, 0, len(st.PushDeviceIDs))
			changed := false
			for _, dev := range st.PushDeviceIDs {
				if slices.Contains(unique, dev) {
					changed = true
					continue
				}
				kept = append(kept, dev)
			}
			if changed {
				st.PushDeviceIDs = kept
				cp := *st
				cp.Identities = slices.Clone(st.Identities)
				cp.PushDeviceIDs = slices.Clone(st.PushDeviceIDs)
				cp.EntitlementRaw = nil
				snapshot = &cp
			}
		}
	}
	d.mu.Unlock()
	if snapshot != nil {
		if err := d.persistLocalAccountState(snapshot); err != nil {
			d.opt.Logf("%s: %v", accountStateFile, err)
		}
	}
	d.acctSave.Unlock()
	if accountID == "" {
		if v := d.view(); v != nil && v.Account != nil {
			if v.Account.AccountID != "" {
				accountID = v.Account.AccountID
			} else {
				accountID = v.Account.Sub
			}
		}
	}
	return accountID, unique
}

// notifyPushRevokeForDevices removes deviceIDs from cached local PushDeviceIDs (persisting
// account_state.json when changed) and invokes d.opt.OnPushRevoke with no daemon locks held.
func (d *Daemon) notifyPushRevokeForDevices(ctx context.Context, deviceIDs []string) {
	accountID, unique := d.pruneLocalPushDevices(deviceIDs)
	if len(unique) == 0 || d.opt.OnPushRevoke == nil {
		return
	}
	pctx, cancel := pushRevokeContext(ctx)
	defer cancel()
	if err := d.opt.OnPushRevoke(pctx, accountID, unique); err != nil {
		d.opt.Logf("push revoke (%v): %v", unique, err)
	}
}

// notifyPushRevokeForDevicesAsync synchronously prunes local PushDeviceIDs and persists
// account_state.json, then dispatches the remote OnPushRevoke callback asynchronously on a
// bounded timeout so slow push endpoints never stall the service op loop.
func (d *Daemon) notifyPushRevokeForDevicesAsync(deviceIDs []string) {
	accountID, unique := d.pruneLocalPushDevices(deviceIDs)
	if len(unique) == 0 || d.opt.OnPushRevoke == nil {
		return
	}
	base := d.runContext()
	if base == nil {
		base = context.Background()
	}
	d.spawn(func() {
		pctx, cancel := context.WithTimeout(base, pushRevokeTimeout)
		defer cancel()
		if err := d.opt.OnPushRevoke(pctx, accountID, unique); err != nil {
			d.opt.Logf("push revoke (%v): %v", unique, err)
		}
	})
}

func validPushDeviceID(id string) bool {
	if len(id) < 1 || len(id) > 128 || strings.Contains(id, "..") {
		return false
	}
	for i := 0; i < len(id); i++ {
		c := id[i]
		ok := (c >= 'a' && c <= 'z') ||
			(c >= 'A' && c <= 'Z') ||
			(c >= '0' && c <= '9') ||
			c == '_' || c == '-' || c == '.' || c == ':'
		if !ok {
			return false
		}
	}
	return true
}

func validPushGatewayURL(raw string) (string, error) {
	u, err := url.Parse(strings.TrimSpace(raw))
	if err != nil {
		return "", fmt.Errorf("daemon: invalid push url: %w", err)
	}
	scheme := strings.ToLower(u.Scheme)
	if (scheme != "http" && scheme != "https") || u.Host == "" {
		return "", errors.New("daemon: push url must be https (or http for loopback)")
	}
	if scheme == "http" {
		host := u.Hostname()
		ip := net.ParseIP(host)
		loopback := strings.EqualFold(host, "localhost") || (ip != nil && ip.IsLoopback())
		if !loopback {
			return "", errors.New("daemon: plain http push url is only allowed for loopback hosts")
		}
	}
	return strings.TrimRight(u.String(), "/"), nil
}

// NewHTTPPushRevoker builds an Options.OnPushRevoke callback that sends Ed25519-signed
// DELETE /v1/push/devices/{deviceId} requests to baseURL (HTTPS, or HTTP for loopback only).
// HTTP 200, 204, and 404 succeed idempotently.
func NewHTTPPushRevoker(baseURL string, id *ident.Identity, now func() time.Time) (func(ctx context.Context, accountID string, deviceIDs []string) error, error) {
	if id == nil {
		return nil, errors.New("daemon: identity is required for push revoker")
	}
	base, err := validPushGatewayURL(baseURL)
	if err != nil {
		return nil, err
	}
	if now == nil {
		now = time.Now
	}
	hc := &http.Client{Timeout: 15 * time.Second, CheckRedirect: func(req *http.Request, via []*http.Request) error {
		return http.ErrUseLastResponse
	}}
	signPubB64 := ident.B64.EncodeToString(id.SignPub)
	return func(ctx context.Context, accountID string, deviceIDs []string) error {
		if ctx == nil {
			ctx = context.Background()
		}
		var errs []error
		for _, devID := range deviceIDs {
			if !validPushDeviceID(devID) {
				errs = append(errs, fmt.Errorf("invalid push device id %q", devID))
				continue
			}
			tsMs := now().UnixMilli()
			var msg strings.Builder
			msg.WriteString("pen-push/1 unregister\x00")
			msg.WriteString(devID)
			msg.WriteByte(0)
			msg.WriteString(accountID)
			msg.WriteByte(0)
			msg.WriteString(strconv.FormatInt(tsMs, 10))
			sig := ed25519.Sign(id.SignPriv, []byte(msg.String()))

			endpoint := base + "/v1/push/devices/" + url.PathEscape(devID)
			req, err := http.NewRequestWithContext(ctx, http.MethodDelete, endpoint, nil)
			if err != nil {
				errs = append(errs, err)
				continue
			}
			req.Header.Set("X-Pen-Account-Id", accountID)
			req.Header.Set("X-Pen-Timestamp", strconv.FormatInt(tsMs, 10))
			req.Header.Set("X-Pen-Signature", ident.B64.EncodeToString(sig))
			req.Header.Set("X-Pen-Sign-Pub", signPubB64)
			resp, err := hc.Do(req)
			if err != nil {
				errs = append(errs, err)
				continue
			}
			body, _ := io.ReadAll(io.LimitReader(resp.Body, 4096))
			resp.Body.Close()
			if resp.StatusCode != http.StatusOK && resp.StatusCode != http.StatusNoContent && resp.StatusCode != http.StatusNotFound {
				errs = append(errs, fmt.Errorf("push unregister %s answered %d: %s", devID, resp.StatusCode, strings.TrimSpace(string(body))))
			}
		}
		return errors.Join(errs...)
	}, nil
}

// accountName names an account in the log by its email, which it may not share (Sign in with Apple).
func accountName(email string) string {
	if email == "" {
		return "an account without an email"
	}
	return "Google " + email
}
