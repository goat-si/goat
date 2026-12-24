package daemon

import (
	"context"
	"errors"
	"fmt"
	"os"
	"slices"
	"strings"
	"sync"
	"sync/atomic"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/login"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
)

// A fleet reset (issue #7089) makes this machine's mesh the account's fleet when the machines of the old one are gone. It
// needs its own sign-in (login.IntentFleetReset), a typed phrase and, when the account has them, a recovery code. The
// service then takes the account away from the old fleet's machines, so nothing here may ask for it unless this machine can
// bind its mesh right after.

// The codes this machine adds to the service's own (login.FleetReset...). The host maps them exactly.
const (
	codeFleetResetBlocked     = "fleet_reset_blocked"      // this machine cannot do it now; nothing changed
	codeFleetResetWaiting     = "fleet_reset_waiting"      // the person has not confirmed the sign-in yet; ask again
	codeFleetResetSignIn      = "fleet_reset_sign_in"      // the sign-in is used up; start the reset again
	codeFleetResetBindPending = "fleet_reset_bind_pending" // the service did it, this mesh is not bound yet
	codeFleetResetAnswerLost  = "fleet_reset_answer_lost"  // the service may have done it

	fleetResetPendingFile = "fleet-reset-pending.json"
	fleetDisplacedFile    = "fleet-displaced.json"

	// defaultFleetResetConfirmWait is how long one request waits for the person to confirm the sign-in. It leaves the rest
	// of the host's own limit (3 minutes) to the reset itself.
	defaultFleetResetConfirmWait = 100 * time.Second
)

// codedError is a control error with a code a program can act on beside the text for a person.
type codedError struct {
	code string
	err  error
}

func (e *codedError) Error() string { return e.err.Error() }
func (e *codedError) Unwrap() error { return e.err }

func coded(code, format string, args ...any) error {
	return &codedError{code: code, err: fmt.Errorf(format, args...)}
}

// errorCode is the code err goes out with, "" for none.
func errorCode(err error) string {
	var c *codedError
	if errors.As(err, &c) {
		return c.code
	}
	var r *login.FleetResetError
	if errors.As(err, &r) {
		return r.Code
	}
	return ""
}

// fleetResetPending says that the service made MeshID the fleet of AccountID and this machine has yet to bind it. It holds
// no secret and binds nothing by itself: only the live sign-in of that reset, or a new one, can.
type fleetResetPending struct {
	AccountID string `json:"accountId"`
	MeshID    string `json:"meshId"`
}

type fleetResets struct {
	running atomic.Bool // one attempt at a time, from the confirmed sign-in on
	mu      sync.Mutex
	// done is the device code whose reset finished, and its account: a repeated request gets the same answer.
	done        [32]byte
	doneAccount string
}

// FleetResetRequest is op account.fleet.reset.complete.
type FleetResetRequest struct {
	Provider, LoginURL string
	Start              login.Start
	ConfirmPhrase      string
	RecoveryCode       string
}

// afterFleetResetSync, when set, runs where a record the sync brought in has just arrived (tests).
var afterFleetResetSync func()

// FleetResetComplete finishes a sign-in started with login.IntentFleetReset and makes this machine's mesh the account's.
//
// The order is what keeps it safe. The attempt owns a join generation, so a sign-out, a deletion or a newer sign-in ends
// it. The outgoing-join mark keeps this mesh from being replaced or bound meanwhile. The sync with every member comes
// before the checks, because it can bring the very record that makes them fail, and the checks come right before the
// service is asked.
func (d *Daemon) FleetResetComplete(ctx context.Context, req FleetResetRequest) (AccountLoginResult, error) {
	if strings.TrimSpace(req.ConfirmPhrase) != login.FleetResetConfirmPhrase {
		return AccountLoginResult{}, coded(codeFleetResetBlocked, "type %q to replace the account's fleet", login.FleetResetConfirmPhrase)
	}
	if err := d.checkNotDeletingOrForgotten(ctx); err != nil {
		return AccountLoginResult{}, err
	}
	code := strings.TrimSpace(req.Start.DeviceCode)
	if code == "" {
		return AccountLoginResult{}, errors.New("deviceCode is required to complete the fleet reset")
	}
	key := loginStartKey(code)
	if res, ok := d.finishedFleetReset(key); ok {
		return res, nil
	}
	// Nothing is marked while the person has yet to confirm: a page they closed must not hold up another start.
	if err := d.awaitFleetReset(ctx, req, code, key); err != nil {
		return AccountLoginResult{}, err
	}
	if !d.fleetResets.running.CompareAndSwap(false, true) {
		return AccountLoginResult{}, coded(codeFleetResetBlocked, "a fleet reset is already running on this machine")
	}
	defer d.fleetResets.running.Store(false)
	// op leave marks itself before it looks at running, so one of the two always sees the other.
	if d.leaving.Load() {
		return AccountLoginResult{}, coded(codeFleetResetBlocked, "this machine is leaving its mesh; nothing was changed")
	}
	// Read under the mark: a request for the same code may have finished the reset meanwhile.
	if res, ok := d.finishedFleetReset(key); ok {
		return res, nil
	}
	gen, held := d.heldFleetReset(key)
	if held == nil {
		return AccountLoginResult{}, coded(codeFleetResetSignIn, "this sign-in is used up; start the fleet reset again")
	}
	defer held.zero()
	rctx, cancel := context.WithCancel(ctx)
	defer cancel()
	if !d.ownAccountJoin(gen, cancel) {
		return AccountLoginResult{}, errLoginFlightForgotten
	}

	end, err := d.beginOutgoingJoin(rctx)
	if err != nil {
		return AccountLoginResult{}, coded(codeFleetResetBlocked, "%w", err)
	}
	defer end()
	if err := d.requireV11(rctx, "the account's fleet changes"); err != nil {
		return AccountLoginResult{}, coded(codeFleetResetBlocked, "%w", err)
	}
	if afterFleetResetSync != nil {
		afterFleetResetSync()
	}
	meshID, err := d.checkFleetReset(rctx, gen, held)
	if err != nil {
		return AccountLoginResult{}, err
	}
	if err := d.askFleetReset(rctx, gen, held, meshID, strings.TrimSpace(req.RecoveryCode)); err != nil {
		return AccountLoginResult{}, err
	}
	if err := d.bindFleetReset(gen, held, meshID); err != nil {
		return AccountLoginResult{}, err
	}
	end() // the mesh is bound; the rest waits on nobody's admission
	return d.applyFleetReset(rctx, gen, held, meshID, key)
}

// finishedFleetReset answers a repeated request whose reset finished here, while this mesh is still bound to that account.
func (d *Daemon) finishedFleetReset(key [32]byte) (AccountLoginResult, bool) {
	d.fleetResets.mu.Lock()
	same, account := d.fleetResets.done == key, d.fleetResets.doneAccount
	d.fleetResets.mu.Unlock()
	st := d.AccountStatus()
	if !same || account == "" || !st.SignedIn || !st.Bound || st.AccountID != account {
		return AccountLoginResult{}, false
	}
	return AccountLoginResult{Provider: st.Provider, LoginURL: st.LoginURL, Intent: login.IntentFleetReset, Account: st, EarlyAccess: st.EarlyAccess, MeshJoin: st.MeshJoin}, true
}

func (d *Daemon) fleetResetConfirmWait() time.Duration {
	if d.opt.FleetResetConfirmWait > 0 {
		return d.opt.FleetResetConfirmWait
	}
	return defaultFleetResetConfirmWait
}

// awaitFleetReset runs redeemFleetReset for as long as one request may wait. The poll goes on after that, so a
// confirmation that comes in between two requests is not lost.
func (d *Daemon) awaitFleetReset(ctx context.Context, req FleetResetRequest, code string, key [32]byte) error {
	done := make(chan error, 1)
	d.spawn(func() { done <- d.redeemFleetReset(ctx, req, code, key) })
	t := time.NewTimer(d.fleetResetConfirmWait())
	defer t.Stop()
	select {
	case err := <-done:
		return err
	case <-ctx.Done():
		return ctx.Err()
	case <-t.C:
		return coded(codeFleetResetWaiting, "the sign-in is not confirmed on the login page yet, so nothing was changed; ask again to keep waiting")
	}
}

// redeemFleetReset is the sign-in of the reset: redeemed once, then kept by the join controller until its assertion
// expires, so a refusal that asks for a recovery code can be answered without signing in again.
func (d *Daemon) redeemFleetReset(ctx context.Context, req FleetResetRequest, code string, key [32]byte) error {
	if _, h := d.heldFleetReset(key); h != nil {
		h.zero()
		return nil
	}
	switch d.loginFlights.intentOf(key) {
	case "":
		return errLoginFlightForgotten // not started here, or ended by a sign-out
	case login.IntentFleetReset:
	default:
		return &login.FleetResetError{Code: login.FleetResetIntentRequired}
	}
	loginURL := resolveLoginURL(req.LoginURL, d.AccountStatus().LoginURL)
	if loginURL == "" {
		return errors.New(login.NoServiceYet)
	}
	loginURL, err := validPushGatewayURL(loginURL)
	if err != nil {
		return fmt.Errorf("daemon: invalid login url: %w", err)
	}
	prov := strings.ToLower(strings.TrimSpace(req.Provider))
	if prov == "" {
		prov = login.ProviderGoogle
	}
	st := req.Start
	st.DeviceCode = code
	st.Interval = max(st.Interval, 1)
	if st.ExpiresIn <= 0 {
		st.ExpiresIn = 600
	}
	deadline := time.Now().Add(time.Duration(st.ExpiresIn) * time.Second)
	d.acctJoinMu.Lock()
	gen := d.acctJoin.gen
	d.acctJoinMu.Unlock()
	_, err = d.completeDeviceOnce(ctx, deviceLoginKey(loginURL, prov, code), key, AccountLoginResult{}, deadline, func(fctx context.Context) (AccountLoginResult, bool, error) {
		wctx, cancel := context.WithDeadline(fctx, deadline)
		defer cancel()
		tok, err := login.New(loginURL).Wait(wctx, d.id, st)
		if err != nil {
			return AccountLoginResult{}, false, err
		}
		// Under acctSave a sign-out has either ended this flight or not begun: it does both steps in one hold.
		d.acctSave.Lock()
		defer d.acctSave.Unlock()
		if err := d.checkNotDeletingOrForgotten(fctx); err != nil {
			return AccountLoginResult{}, true, err
		}
		// The person went on with something newer while the poll ran, so confirming the old page now ends none of that.
		if !d.acctJoinGenCurrent(gen) {
			return AccountLoginResult{}, true, coded(codeFleetResetSignIn, "another sign-in or join on this machine came after this one; start the fleet reset again")
		}
		d.cancelAccountJoinNonBlocking(true)
		d.acctJoinMu.Lock()
		defer d.acctJoinMu.Unlock()
		if h := d.holdSignInLocked(tok, prov, loginURL); h != nil {
			h.reset = key
		}
		return AccountLoginResult{}, true, nil
	})
	if errors.Is(err, login.ErrExpired) {
		if p := d.loadFleetResetPending(); p != nil && p.MeshID == d.view().MeshID {
			return coded(codeFleetResetBindPending, "the account's fleet is this one already, but this machine is not signed in to it yet; start the reset again to finish")
		}
	}
	return err
}

// heldFleetReset copies the sign-in kept for the reset of device code key, nil when there is none.
func (d *Daemon) heldFleetReset(key [32]byte) (uint64, *heldSignIn) {
	d.acctJoinMu.Lock()
	defer d.acctJoinMu.Unlock()
	h := d.acctJoin.held
	if h == nil || h.reset != key {
		return 0, nil
	}
	tok, zero := cloneTokenSecrets(h.tok)
	return d.acctJoin.gen, &heldSignIn{tok: tok, prov: h.prov, loginURL: h.loginURL, zeroTok: zero, reset: key, accepted: h.accepted}
}

// dropFleetReset ends the kept sign-in of generation gen.
func (d *Daemon) dropFleetReset(gen uint64) {
	d.acctJoinMu.Lock()
	defer d.acctJoinMu.Unlock()
	if d.acctJoin.gen == gen && d.acctJoin.held.isReset() {
		d.acctJoin.held.zero()
		d.acctJoin.held = nil
	}
}

// checkFleetReset is every reason this machine could not bind its mesh to the account right after the service changed it.
func (d *Daemon) checkFleetReset(ctx context.Context, gen uint64, held *heldSignIn) (meshID string, _ error) {
	if err := d.checkJoinNotAborted(ctx, gen); err != nil {
		return "", err
	}
	if held.tok.Assertion.A.AccountID == "" {
		d.dropFleetReset(gen)
		return "", coded(codeFleetResetBlocked, "the login service did not say which account this is; nothing was changed")
	}
	s := d.mesh()
	v := s.View()
	if v.MeshID == "" || !mesh.IsMember(s, d.id) {
		return "", coded(codeFleetResetBlocked, "this machine is not a member of its own mesh any more, so it cannot become the account's fleet")
	}
	if !sameAccount(v.Account, held.tok.Assertion.A) {
		return "", coded(codeFleetResetBlocked, "this machine's fleet is bound to another account; nothing was changed")
	}
	return v.MeshID, nil
}

// sameAccount reports whether binding b is absent or of the account a names.
func sameAccount(b *mesh.Account, a login.AssertionBody) bool {
	if b == nil {
		return true
	}
	if b.AccountID != "" {
		return b.AccountID == a.AccountID
	}
	prov := func(p string) string {
		if p == "" {
			return login.ProviderGoogle
		}
		return p
	}
	return b.Sub == a.Sub && prov(b.Provider) == prov(a.Provider)
}

// askFleetReset makes meshID the account's fleet at the service, unless it is already. Afterwards held carries the
// entitlement the service gave, and the kept sign-in only binds from then on.
func (d *Daemon) askFleetReset(ctx context.Context, gen uint64, held *heldSignIn, meshID, recoveryCode string) error {
	if held.accepted {
		return nil
	}
	cl := login.New(held.loginURL)
	oldMesh := ""
	if held.tok.Mesh != nil {
		oldMesh = held.tok.Mesh.MeshID
	}
	var entitlement string
	if oldMesh == meshID {
		// An earlier reset did this already and its answer was lost, or the fleet was never another one. The reset itself
		// registers the machine it runs on; a reset sign-in may not register one, so a machine the service does not list
		// needs an ordinary sign-in, which binds here because the meshes agree.
		if !slices.ContainsFunc(held.tok.Mesh.Members, func(m login.OfferedMember) bool { return m.IsHost() && m.NodeID == d.nodeID }) {
			d.dropFleetReset(gen)
			return &login.FleetResetError{Code: login.FleetResetApplied}
		}
		if ref, err := d.refreshAccountEntitlement(ctx, cl, held.tok.Assertion.A.AccountID); err == nil {
			entitlement = ref.Entitlement
		} else {
			d.opt.Logf("fleet reset: the entitlement follows with the next refresh: %v", err)
		}
	} else {
		res, err := cl.FleetReset(ctx, d.id, held.tok.Assertion, oldMesh, meshID, d.nodeName(), recoveryCode, d.now())
		if err != nil {
			return d.fleetResetFailed(gen, err)
		}
		d.opt.Logf("the account's fleet is now mesh %s; %d machine(s) of the old one lost the account", meshID, res.DisplacedCount)
		entitlement = res.Entitlement
	}
	// A sign-out or deletion that came while the service answered wins: nothing of the reset is written, and the next
	// sign-in here binds, since the account's mesh is this one.
	d.acctSave.Lock()
	defer d.acctSave.Unlock()
	if err := d.checkJoinNotAborted(ctx, gen); err != nil {
		return err
	}
	if entitlement != "" {
		held.tok.Entitlement = entitlement
	}
	d.acctJoinMu.Lock()
	if h := d.acctJoin.held; h.isReset() && d.acctJoin.gen == gen {
		h.accepted = true
		h.tok.Entitlement = held.tok.Entitlement
	}
	d.acctJoinMu.Unlock()
	if err := d.st.WriteJSON(fleetResetPendingFile, fleetResetPending{AccountID: held.tok.Assertion.A.AccountID, MeshID: meshID}, 0o600); err != nil {
		d.opt.Logf("%s: %v", fleetResetPendingFile, err)
	}
	return nil
}

// fleetResetFailed keeps the sign-in after a refusal another try can answer, and drops it otherwise.
func (d *Daemon) fleetResetFailed(gen uint64, err error) error {
	var refused *login.FleetResetError
	var status *login.HTTPError
	switch {
	case errors.As(err, &refused):
		switch refused.Code {
		case login.FleetResetRecoveryCodeRequired, login.FleetResetInvalidRecoveryCode, login.FleetResetRateLimited, login.FleetResetCodeRateLimited:
		default:
			d.dropFleetReset(gen)
		}
		return err
	case errors.As(err, &status) && status.Status < 500:
		d.dropFleetReset(gen)
		return err
	}
	// No answer, a broken one or a server error: the reset may have happened. Only a new reset sign-in is safe: it binds
	// when the account's mesh is this one and resets when it is not, while an ordinary one could join the old fleet.
	d.dropFleetReset(gen)
	return coded(codeFleetResetAnswerLost, "the login service's answer was lost, so the fleet may have changed already; start the reset again to finish: %w", err)
}

// bindFleetReset signs the binding of meshID, if generation gen still stands and the mesh allows it at that moment.
func (d *Daemon) bindFleetReset(gen uint64, held *heldSignIn, meshID string) error {
	tok := held.tok
	acct := &mesh.Account{LoginURL: held.loginURL, LoginKey: mesh.LoginKey{Kid: tok.LoginKey.Kid, Pub: tok.LoginKey.Pub},
		Sub: tok.Account.Sub, AccountID: tok.Account.AccountID, Provider: held.prov}
	if maxGen, hasTomb := d.ownerGuard.TombstoneMaxGen(tok.Account.Sub); hasTomb && tok.Account.Sub != "" {
		if _, err := d.ClaimOwnerLineage(CanonicalOwnerLineage{AccountSub: tok.Account.Sub, LineageID: meshID, MeshID: meshID, Generation: maxGen + 1}); err != nil {
			return coded(codeFleetResetBindPending, "%w", err)
		}
	}
	d.admitMu.Lock()
	defer d.admitMu.Unlock()
	d.acctSave.Lock()
	defer d.acctSave.Unlock()
	if err := d.checkJoinNotAborted(nil, gen); err != nil {
		return err
	}
	s := d.mesh()
	if s.MeshID != meshID {
		return coded(codeFleetResetBindPending, "this machine's mesh changed while the account's fleet was reset; start the reset again")
	}
	if cur := s.View().Account; cur != nil && *cur == *acct {
		return nil
	}
	_, err := s.AppendAsMember(d.id, mesh.TypeAccount, d.now().UnixMilli(), mesh.Fields{Bind: acct}, func(v *mesh.View) error {
		if !sameAccount(v.Account, tok.Assertion.A) {
			return errors.New("this machine's fleet was bound to another account meanwhile")
		}
		return nil
	})
	if err != nil {
		return coded(codeFleetResetBindPending, "the account's fleet is this one now, but binding it here failed; try again: %w", err)
	}
	return nil
}

// applyFleetReset signs this machine in to the account its mesh is bound to now.
func (d *Daemon) applyFleetReset(ctx context.Context, gen uint64, held *heldSignIn, meshID string, key [32]byte) (AccountLoginResult, error) {
	local := d.buildLocalAccountState(held.tok, held.prov, held.loginURL)
	if err := d.setLocalAccountStateIfJoinGen(ctx, local, gen); err != nil {
		return AccountLoginResult{}, err
	}
	d.clearFleetDisplaced()
	d.removeFleetResetPending()
	d.dropFleetReset(gen)
	d.fleetResets.mu.Lock()
	d.fleetResets.done, d.fleetResets.doneAccount = key, local.AccountID
	d.fleetResets.mu.Unlock()
	_ = d.st.WriteJSON("login.json", map[string]string{
		"loginUrl": held.loginURL, "sub": held.tok.Account.Sub, "email": held.tok.Account.Email, "meshId": meshID,
	}, 0o600)
	d.setAccountJoinStatusForGen(gen, &AccountMeshJoinStatus{State: "bound", MeshID: meshID,
		Fingerprint: ident.Fingerprint(d.id.NoisePub), MemberCount: len(d.view().Members)})
	d.viewChanged()
	d.pokeEntitlementRefresh()
	d.spawn(func() { d.pushAll(d.runCtx) })
	st := d.AccountStatus()
	return AccountLoginResult{Provider: held.prov, LoginURL: held.loginURL, Intent: login.IntentFleetReset, Account: st, EarlyAccess: st.EarlyAccess, MeshJoin: st.MeshJoin}, nil
}

func (d *Daemon) loadFleetResetPending() *fleetResetPending {
	var p fleetResetPending
	if found, err := d.st.ReadJSON(fleetResetPendingFile, &p); err != nil || !found || p.MeshID == "" {
		return nil
	}
	return &p
}

func (d *Daemon) removeFleetResetPending() { d.removeStateFile(fleetResetPendingFile) }

func (d *Daemon) removeStateFile(name string) {
	if err := os.Remove(d.st.Path(name)); err != nil && !errors.Is(err, os.ErrNotExist) {
		d.opt.Logf("%s: %v", name, err)
	}
}

// FleetDisplaced tells a person that a fleet reset on another machine took this one off its account: expected when they did
// it, an alarm when they did not.
type FleetDisplaced struct {
	DisplacedAtMs int64  `json:"displacedAtMs"`
	ActorNodeName string `json:"actorNodeName"`
}

// fleetDisplacedRecord is FleetDisplaced as it is kept (fleetDisplacedFile), with what it is about: a machine that moved to
// another account or mesh since is not shown it.
type fleetDisplacedRecord struct {
	AccountID string `json:"accountId"`
	MeshID    string `json:"meshId"`
	FleetDisplaced
}

// displacedState is the record in memory. epoch moves on whenever a sign-in or sign-out settles it, so the answer to a
// refresh sent before then changes nothing.
type displacedState struct {
	mu    sync.Mutex
	epoch uint64
	rec   *fleetDisplacedRecord
}

func (d *Daemon) loadFleetDisplaced() {
	var r fleetDisplacedRecord
	if found, err := d.st.ReadJSON(fleetDisplacedFile, &r); err == nil && found && r.AccountID != "" {
		d.displaced.mu.Lock()
		d.displaced.rec = &r
		d.displaced.mu.Unlock()
	}
}

func (d *Daemon) clearFleetDisplaced() {
	d.displaced.mu.Lock()
	defer d.displaced.mu.Unlock()
	d.displaced.epoch++
	if d.displaced.rec != nil {
		d.displaced.rec = nil
		d.removeStateFile(fleetDisplacedFile)
	}
}

// fleetDisplaced is what AccountStatus shows for accountID on mesh meshID.
func (d *Daemon) fleetDisplaced(accountID, meshID string) *FleetDisplaced {
	d.displaced.mu.Lock()
	defer d.displaced.mu.Unlock()
	if r := d.displaced.rec; r != nil && accountID != "" && r.AccountID == accountID && r.MeshID == meshID {
		cp := r.FleetDisplaced
		return &cp
	}
	return nil
}

// refreshAccountEntitlement is every daemon call of the refresh: its answer also says whether this machine was displaced.
func (d *Daemon) refreshAccountEntitlement(ctx context.Context, cl *login.Client, accountID string) (*login.EntitlementRefreshResult, error) {
	d.displaced.mu.Lock()
	epoch := d.displaced.epoch
	d.displaced.mu.Unlock()
	acctGen, meshID := d.acctGenAtomic.Load(), d.view().MeshID
	res, err := cl.RefreshEntitlement(ctx, d.id, accountID, d.now())
	var gone *login.DisplacedError
	if err != nil && !errors.As(err, &gone) {
		return res, err
	}
	d.displaced.mu.Lock()
	defer d.displaced.mu.Unlock()
	if d.displaced.epoch != epoch || d.acctGenAtomic.Load() != acctGen {
		return res, err
	}
	switch old := d.displaced.rec; {
	case gone == nil && old != nil:
		d.displaced.rec = nil
		d.removeStateFile(fleetDisplacedFile)
	case gone != nil:
		rec := &fleetDisplacedRecord{AccountID: accountID, MeshID: meshID, FleetDisplaced: FleetDisplaced{DisplacedAtMs: gone.DisplacedAtMs, ActorNodeName: gone.ActorNodeName}}
		if old == nil || *old != *rec {
			d.displaced.rec = rec
			if werr := d.st.WriteJSON(fleetDisplacedFile, rec, 0o600); werr != nil {
				d.opt.Logf("%s: %v", fleetDisplacedFile, werr)
			}
		}
	}
	return res, err
}

// dropFleetResetForSwap ends a reset's sign-in when another mesh replaces the one the person confirmed. The caller holds
// acctSave.
func (d *Daemon) dropFleetResetForSwap() {
	d.acctJoinMu.Lock()
	reset := d.acctJoin.held.isReset()
	d.acctJoinMu.Unlock()
	if reset {
		d.cancelAccountJoinNonBlocking(true)
	}
	d.removeFleetResetPending()
}
