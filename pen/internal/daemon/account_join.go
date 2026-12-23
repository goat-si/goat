package daemon

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"net/http"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/login"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/session"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

const (
	defaultAccountJoinRetry       = 5 * time.Second
	defaultAccountJoinPatience    = 30 * time.Minute
	defaultAccountJoinInitialWait = 8 * time.Second
	accountJoinSyncTimeout        = 2 * time.Minute
	// defaultAccountCheckPending is how often a waiting machine asks the member that queued it what became of its request.
	defaultAccountCheckPending = 10 * time.Second
	accountCheckPendingTimeout = 10 * time.Second
	// accountJoinMaxBackoff caps the doubling of the retry interval after attempts whose answer was lost.
	accountJoinMaxBackoff = 3
)

// AccountMeshJoinStatus describes the non-secret progress of joining an account's existing mesh.
// Raw JWTs, assertions, room keys, and device codes are never stored here.
type AccountMeshJoinStatus struct {
	State               string `json:"state"`
	MeshID              string `json:"meshId,omitempty"`
	TargetMeshID        string `json:"targetMeshId,omitempty"`
	RequestID           string `json:"requestId,omitempty"`
	QueuedBy            string `json:"queuedBy,omitempty"`
	Fingerprint         string `json:"fingerprint,omitempty"`
	ExpiresAt           int64  `json:"expiresAt,omitempty"`
	MemberCount         int    `json:"memberCount,omitempty"`
	Reason              string `json:"reason,omitempty"`
	Blocker             string `json:"blocker,omitempty"`
	CanRetry            bool   `json:"canRetry,omitempty"`
	RequiresSignIn      bool   `json:"requiresSignIn,omitempty"`
	RegistrationPending bool   `json:"registrationPending,omitempty"`
	// ListedHostCount is how many other machines (phones left out) the login service lists for the account; nil when
	// this status comes from no join flow.
	ListedHostCount *int `json:"listedHostCount,omitempty"`
	// RefusalCode says why State is "refused" (refusalDenied and the others), and DeniedUntilMs when a denial ends.
	RefusalCode   string `json:"refusalCode,omitempty"`
	DeniedUntilMs int64  `json:"deniedUntilMs,omitempty"`
	// FleetResetSupported: the login service lets this person make another fleet the account's.
	FleetResetSupported bool `json:"fleetResetSupported,omitempty"`
	// Non-secret Scenario 1 QR approval fields populated while State == "pending_approval".
	QRRequestID      string `json:"qrRequestId,omitempty"`
	QRChallenge      string `json:"qrChallenge,omitempty"`
	QRExpiresAt      int64  `json:"qrExpiresAt,omitempty"`
	QRApproverNodeID string `json:"qrApproverNodeId,omitempty"`
	QRPubKeyHash     string `json:"qrPubKeyHash,omitempty"`
	QRVerifyCode     string `json:"qrVerifyCode,omitempty"`
}

func (s *AccountMeshJoinStatus) clone() *AccountMeshJoinStatus {
	if s == nil {
		return nil
	}
	cp := *s
	return &cp
}

type accountJoinController struct {
	gen          uint64
	cancel       context.CancelFunc
	status       *AccountMeshJoinStatus
	queuedMember *login.OfferedMember
	queuedEnt    []byte
	// facts belong to the flow of gen; held is its sign-in (heldSignIn).
	facts *joinFacts
	held  *heldSignIn
}

func (d *Daemon) accountJoinRetryInterval() time.Duration {
	if d.opt.AccountJoinRetry > 0 {
		return d.opt.AccountJoinRetry
	}
	return defaultAccountJoinRetry
}

func (d *Daemon) accountJoinPatience() time.Duration {
	if d.opt.AccountJoinPatience > 0 {
		return d.opt.AccountJoinPatience
	}
	return defaultAccountJoinPatience
}

func (d *Daemon) accountJoinInitialWait() time.Duration {
	if d.opt.AccountJoinInitialWait > 0 {
		return d.opt.AccountJoinInitialWait
	}
	return defaultAccountJoinInitialWait
}

// cancelAccountJoinNonBlocking bumps the join generation and cancels any running background
// account-join worker without blocking on the worker. Safe to call while holding acctSave.
func (d *Daemon) cancelAccountJoinNonBlocking(clearStatus bool) uint64 {
	d.acctJoinMu.Lock()
	d.acctJoin.gen++
	gen := d.acctJoin.gen
	cancel := d.acctJoin.cancel
	d.acctJoin.cancel = nil
	d.acctJoin.queuedMember = nil
	zeroSecretBytes(d.acctJoin.queuedEnt)
	d.acctJoin.queuedEnt = nil
	d.acctJoin.facts = nil
	d.acctJoin.held.zero()
	d.acctJoin.held = nil
	if clearStatus {
		d.acctJoin.status = nil
	}
	d.acctJoinMu.Unlock()
	if cancel != nil {
		cancel()
	}
	return gen
}

func (d *Daemon) setQueuedTargetForGen(gen uint64, by login.OfferedMember, entitlement string) {
	d.acctJoinMu.Lock()
	defer d.acctJoinMu.Unlock()
	if gen != 0 && d.acctJoin.gen != gen {
		return
	}
	cp := by
	d.acctJoin.queuedMember = &cp
	zeroSecretBytes(d.acctJoin.queuedEnt)
	if ent := strings.TrimSpace(entitlement); ent != "" {
		d.acctJoin.queuedEnt = []byte(ent)
	} else {
		d.acctJoin.queuedEnt = nil
	}
}

func (d *Daemon) pendingApprovalStatus(startMesh, targetMesh, fp string, outcome mesh.AccountOutcome, deadline time.Time) *AccountMeshJoinStatus {
	pubHash, _ := login.DevicePubKeyHash(d.id.SignPub, d.id.NoisePub)
	return &AccountMeshJoinStatus{
		State:            "pending_approval",
		MeshID:           startMesh,
		TargetMeshID:     targetMesh,
		RequestID:        outcome.QueuedID,
		QueuedBy:         outcome.QueuedBy,
		Fingerprint:      fp,
		ExpiresAt:        deadline.UnixMilli(),
		QRRequestID:      outcome.QRRequestID,
		QRChallenge:      outcome.QRChallenge,
		QRExpiresAt:      outcome.QRExpiresAt,
		QRApproverNodeID: outcome.QRApproverNodeID,
		QRPubKeyHash:     pubHash,
		QRVerifyCode:     outcome.QRVerifyCode,
	}
}

func (d *Daemon) acctJoinGenCurrent(gen uint64) bool {
	d.acctJoinMu.Lock()
	defer d.acctJoinMu.Unlock()
	return d.acctJoin.gen == gen
}

func (d *Daemon) setAccountJoinStatusForGen(gen uint64, st *AccountMeshJoinStatus) bool {
	d.acctJoinMu.Lock()
	defer d.acctJoinMu.Unlock()
	if gen != 0 && d.acctJoin.gen != gen {
		return false
	}
	d.acctJoin.facts.stamp(st)
	d.acctJoin.status = withApproverOf(d.acctJoin.status, st).clone()
	if st != nil && st.State == "joined" {
		d.acctJoin.held.zero()
		d.acctJoin.held = nil
	}
	if st == nil || st.State != "pending_approval" {
		d.acctJoin.queuedMember = nil
		zeroSecretBytes(d.acctJoin.queuedEnt)
		d.acctJoin.queuedEnt = nil
	}
	return true
}

// withApproverOf keeps, on the joined status that completes a pending request to the same mesh, the member that queued
// and admitted this machine: its name and its Pen node id, so the app's Ready step can offer a thread on that machine
// (goat-si/goat#5551). Only those two fields carry over; the request's id, QR challenge and verify code do not. A new
// join flow starts from "joining" (startAccountJoinFlow), so an earlier flow's pending request is never carried.
func withApproverOf(prev, next *AccountMeshJoinStatus) *AccountMeshJoinStatus {
	if next == nil || next.State != "joined" || prev == nil || prev.State != "pending_approval" ||
		prev.TargetMeshID == "" || prev.TargetMeshID != next.TargetMeshID {
		return next
	}
	out := next.clone()
	if out.QueuedBy == "" {
		out.QueuedBy = prev.QueuedBy
	}
	if out.QRApproverNodeID == "" {
		out.QRApproverNodeID = prev.QRApproverNodeID
	}
	return out
}

func (d *Daemon) setAccountJoinStatus(st *AccountMeshJoinStatus) {
	d.acctJoinMu.Lock()
	d.acctJoin.status = st.clone()
	d.acctJoinMu.Unlock()
}

// joinRefusers is the refuser set of join generation gen, nil when the flow is over (its next check ends it).
func (d *Daemon) joinRefusers(gen uint64) *refuserSet {
	d.acctJoinMu.Lock()
	defer d.acctJoinMu.Unlock()
	if d.acctJoin.gen != gen || d.acctJoin.facts == nil {
		return nil
	}
	return d.acctJoin.facts.refusers
}

// joinEnded reports whether the flow reached a state no retry changes.
func (d *Daemon) joinEnded() bool {
	st := d.accountJoinStatus()
	return st != nil && (st.State == "conflict_non_solo" || st.State == "refused")
}

// setJoinRefused records verdict v on err as the end of join generation gen.
func (d *Daemon) setJoinRefused(gen uint64, startMesh, targetMesh string, err error, v joinVerdict) {
	d.setAccountJoinStatusForGen(gen, &AccountMeshJoinStatus{
		State:         "refused",
		MeshID:        startMesh,
		TargetMeshID:  targetMesh,
		Fingerprint:   ident.Fingerprint(d.id.NoisePub),
		Reason:        sanitizeAccountJoinError(err),
		CanRetry:      true,
		RefusalCode:   v.code,
		DeniedUntilMs: v.deniedUntil,
	})
}

func (d *Daemon) accountCheckPendingInterval() time.Duration {
	if d.opt.AccountCheckPending > 0 {
		return d.opt.AccountCheckPending
	}
	return defaultAccountCheckPending
}

func (d *Daemon) accountJoinStatus() *AccountMeshJoinStatus {
	d.acctJoinMu.Lock()
	defer d.acctJoinMu.Unlock()
	return d.acctJoin.status.clone()
}

// CancelAccountJoin cancels any in-flight background account-join worker and clears pending join status.
func (d *Daemon) CancelAccountJoin() AccountStatus {
	d.acctSave.Lock()
	d.cancelAccountJoinNonBlocking(true)
	d.acctSave.Unlock()
	return d.AccountStatus()
}

func (d *Daemon) hasActiveCodeJoins() bool {
	b := &d.codeJoins
	b.mu.Lock()
	defer b.mu.Unlock()
	return len(b.pending) > 0
}

// soloMeshBlocker enforces T2 fail-closed: only a fresh, unbound solo mesh with zero peers,
// zero prior revoked history, zero live join/pairing invites, zero registered or unvouched
// service clients, zero active code joins, and zero host-persisted phones may transition into tok.Mesh.
func (d *Daemon) soloMeshBlocker(startMesh string, hasHostPhones bool) string {
	v := d.view()
	if v == nil || v.MeshID == "" {
		return "no_local_mesh"
	}
	if startMesh != "" && v.MeshID != startMesh {
		return "mesh_changed"
	}
	if len(v.Members) > 1 {
		// A fleet of several machines that is bound to an account already gets its own blocker: the way on for an
		// unbound one (have the account's fleet registration reset, then sign in again to bind it, issue #6233) would
		// replace this binding, and unbinding (already_account_bound's advice) would change the whole fleet without
		// ending the conflict. Leaving it is the way on.
		if v.Account != nil {
			return "multi_member_mesh_bound"
		}
		return "multi_member_mesh"
	}
	if len(v.Revoked) > 0 {
		return "prior_mesh_history"
	}
	if v.Account != nil {
		return "already_account_bound"
	}
	now := d.now()
	if inv := d.inviteBook(); inv != nil && inv.AnyLive(now) {
		return "active_join_invite"
	}
	if d.svc.hasSoloBlocker(now) {
		return "paired_devices_or_active_pairing"
	}
	if d.hasActiveCodeJoins() {
		return "active_code_join"
	}
	if hasHostPhones || (d.opt.HasHostPhones != nil && d.opt.HasHostPhones()) || d.siblingHostHasPairedPhones() {
		return "paired_devices"
	}
	return ""
}

// siblingHostHasPairedPhones performs a read-only, fail-closed check of `<data_dir>/mesh/phones.json`
// relative to the Pen store dir (`<data_dir>/pen`). This dynamically catches any phone paired during
// a background wait (pending_approval / waiting_for_online_member) right before replaceMesh under admitMu.
func (d *Daemon) siblingHostHasPairedPhones() bool {
	if d.st == nil {
		return false
	}
	penDir := strings.TrimSpace(d.st.Dir)
	if penDir == "" {
		return false
	}
	phonesPath := filepath.Join(filepath.Dir(penDir), "mesh", "phones.json")
	raw, err := os.ReadFile(phonesPath)
	if err != nil {
		if errors.Is(err, os.ErrNotExist) {
			return false
		}
		return true // fail closed on unreadable phones.json
	}
	var parsed struct {
		Phones []json.RawMessage `json:"phones"`
	}
	if err := json.Unmarshal(raw, &parsed); err != nil || parsed.Phones == nil {
		return true // fail closed on malformed phones.json
	}
	return len(parsed.Phones) > 0
}

// soloMeshBlockerMessage is the conflict's reason for blocker; targetMesh is the mesh the account is registered with.
// The host keeps at most 240 characters of it (goat2-host-ws sanitize_pen_error), so every message fits in that.
func soloMeshBlockerMessage(blocker, targetMesh string) string {
	switch blocker {
	case "multi_member_mesh":
		return fmt.Sprintf("Your account holds another fleet (%s). Leave this fleet to join it, "+
			"or keep it: email GOAT support (%s) to reset the account's fleet, then sign in again.", targetMesh, login.FleetResetHelpURL)
	case "multi_member_mesh_bound":
		return "This machine's fleet has several machines and is bound to an account. Nothing was changed. To join another account's fleet, leave this fleet first."
	case "prior_mesh_history":
		return "This machine's mesh has prior membership history and was preserved rather than overwritten."
	case "already_account_bound":
		return "This machine's mesh is already bound to an account. Unbind or leave it before joining another fleet."
	case "active_join_invite":
		return "This machine has an active machine invite. Cancel or finish it before joining another fleet."
	case "paired_devices_or_active_pairing", "paired_devices":
		return "This machine already has paired devices or an active pairing session. Remove paired devices before joining another fleet."
	case "active_code_join":
		return "A six-digit code join is currently active on this machine."
	case "mesh_changed":
		return "This machine's mesh changed while joining; nothing was overwritten."
	default:
		return "This machine is not an unbound solo mesh and was not overwritten."
	}
}

// accountJoinRelays returns configured, learned, and (when eligible) allowlist fallback relays.
func (d *Daemon) accountJoinRelays() []string {
	p := d.relayPlan()
	out := append(slices.Clip(p.configured), p.learned...)
	out = append(out, p.fallback...)
	return out
}

// accountJoinRelayContext prefers an allowed token, retaining the onboarding token as a fallback.
func (d *Daemon) accountJoinRelayContext(ctx context.Context, freshEntitlement string) context.Context {
	fallback := ""
	for _, tok := range []string{freshEntitlement, d.entitlementToken()} {
		if tok = strings.TrimSpace(tok); tok != "" {
			if !EntitlementRefusesRelay(tok) {
				return relay.WithEntitlement(ctx, tok)
			}
			if fallback == "" {
				fallback = tok
			}
		}
	}
	if fallback != "" {
		return relay.WithEntitlement(ctx, fallback)
	}
	return ctx
}

func cloneTokenSecrets(tok *login.Token) (*login.Token, func()) {
	if tok == nil {
		return nil, func() {}
	}
	cp := *tok
	if tok.Assertion != nil {
		a := *tok.Assertion
		a.Body = slices.Clone(tok.Assertion.Body)
		a.Sig = slices.Clone(tok.Assertion.Sig)
		cp.Assertion = &a
	}
	cp.Account.Identities = slices.Clone(tok.Account.Identities)
	if tok.Mesh != nil {
		m := *tok.Mesh
		m.Members = slices.Clone(tok.Mesh.Members)
		cp.Mesh = &m
	}
	var entBuf []byte
	if tok.Entitlement != "" {
		entBuf = []byte(tok.Entitlement)
	}
	cleanup := func() {
		if cp.Assertion != nil {
			zeroSecretBytes(cp.Assertion.Body)
			zeroSecretBytes(cp.Assertion.Sig)
		}
		zeroSecretBytes(entBuf)
		cp.Entitlement = ""
	}
	return &cp, cleanup
}

func sanitizeAccountJoinError(err error) string {
	if err == nil {
		return ""
	}
	msg := strings.TrimSpace(err.Error())
	if msg == "" {
		return "Could not join the account mesh."
	}
	// Never leak raw JWT or signed JSON assertion bodies.
	if strings.Contains(msg, "eyJ") && strings.Count(msg, ".") >= 2 {
		return "Could not join the account mesh."
	}
	if len(msg) > 240 {
		msg = msg[:240]
	}
	return msg
}

func (d *Daemon) buildLocalAccountState(tok *login.Token, prov, loginURL string) *LocalAccountState {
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
	return &LocalAccountState{
		AccountID:      tok.Account.CanonicalAccountID(),
		Provider:       prov,
		LoginURL:       loginURL,
		Identities:     identities,
		EntitlementRaw: entRaw,
	}
}

func (d *Daemon) checkJoinNotAborted(ctx context.Context, gen uint64) error {
	if ctx != nil && ctx.Err() != nil {
		return errLoginFlightForgotten
	}
	if !d.acctJoinGenCurrent(gen) {
		return errLoginFlightForgotten
	}
	if d.isAccountDeleting() {
		return login.ErrAccountDeleting
	}
	if intent, hasIntent, _ := d.loadDeleteIntent(); hasIntent && intent != nil && !intent.RemoteDeleted {
		return login.ErrAccountDeleting
	}
	return nil
}

// setLocalAccountStateIfJoinGen applies local account state under acctSave ONLY if gen is still
// the active account-join generation (no concurrent logout, deletion, or newer sign-in occurred).
func (d *Daemon) setLocalAccountStateIfJoinGen(ctx context.Context, st *LocalAccountState, expectedGen uint64) error {
	d.acctSave.Lock()
	if ctx != nil && ctx.Err() != nil {
		d.acctSave.Unlock()
		return errLoginFlightForgotten
	}
	if !d.acctJoinGenCurrent(expectedGen) {
		d.acctSave.Unlock()
		return errLoginFlightForgotten
	}
	if d.isAccountDeleting() {
		d.acctSave.Unlock()
		return login.ErrAccountDeleting
	}
	if intent, hasIntent, _ := d.loadDeleteIntent(); hasIntent && intent != nil && !intent.RemoteDeleted {
		d.acctSave.Unlock()
		return login.ErrAccountDeleting
	}
	d.acctSave.Unlock()
	return d.setLocalAccountStateGuarded(ctx, st, func() error {
		if !d.acctJoinGenCurrent(expectedGen) {
			return errLoginFlightForgotten
		}
		if intent, hasIntent, _ := d.loadDeleteIntent(); hasIntent && intent != nil && !intent.RemoteDeleted {
			return login.ErrAccountDeleting
		}
		return nil
	})
}

// startAccountJoinFlow handles redeemDeviceCode when tok.Mesh names an existing mesh distinct
// from this node's current mesh. It NEVER falls through to registering the old solo mesh and
// NEVER calls setLocalAccountState or ClaimOwnerLineage before replaceMesh succeeds.
func (d *Daemon) startAccountJoinFlow(
	ctx context.Context,
	res AccountLoginResult,
	tok *login.Token,
	prov, loginURL string,
	hasHostPhones bool,
) (AccountLoginResult, bool, error) {
	if err := d.checkNotDeletingOrForgotten(ctx); err != nil {
		return res, true, err
	}
	startMesh := d.view().MeshID
	fp := ident.Fingerprint(d.id.NoisePub)
	targetMesh := tok.Mesh.MeshID
	facts := &joinFacts{listedHosts: listedHostCount(tok.Mesh.Members, d.nodeID), fleetReset: tok.Capabilities.FleetReset, refusers: newRefuserSet()}

	// T2 fail-closed check before touching any state or dialing peers.
	if blocker := d.soloMeshBlocker(startMesh, hasHostPhones); blocker != "" {
		st := &AccountMeshJoinStatus{
			State:        "conflict_non_solo",
			MeshID:       startMesh,
			TargetMeshID: targetMesh,
			Fingerprint:  fp,
			Blocker:      blocker,
			Reason:       soloMeshBlockerMessage(blocker, targetMesh),
		}
		facts.stamp(st)
		// A newer sign-in ends the older one, also when it goes no further itself.
		d.acctSave.Lock()
		if err := d.checkNotDeletingOrForgotten(ctx); err != nil {
			d.acctSave.Unlock()
			return res, true, err
		}
		d.cancelAccountJoinNonBlocking(true)
		d.setAccountJoinStatus(st)
		d.acctSave.Unlock()
		res.Account = d.AccountStatus()
		res.EarlyAccess = res.Account.EarlyAccess
		res.MeshJoin = st.clone()
		return res, true, nil
	}

	// Atomically claim a fresh generation under acctSave so concurrent logout/delete orders strictly with it.
	baseCtx := d.runContext()
	if baseCtx == nil {
		baseCtx = context.Background()
	}
	workerCtx, workerCancel := context.WithCancel(baseCtx)
	d.acctSave.Lock()
	if err := d.checkNotDeletingOrForgotten(ctx); err != nil {
		d.acctSave.Unlock()
		workerCancel()
		return res, true, err
	}
	d.acctJoinMu.Lock()
	d.acctJoin.gen++
	gen := d.acctJoin.gen
	prevCancel := d.acctJoin.cancel
	d.acctJoin.cancel = workerCancel
	d.acctJoin.status = &AccountMeshJoinStatus{
		State:        "joining",
		MeshID:       startMesh,
		TargetMeshID: targetMesh,
		Fingerprint:  fp,
	}
	d.acctJoin.facts = facts
	facts.stamp(d.acctJoin.status)
	d.holdSignInLocked(tok, prov, loginURL)
	d.acctJoinMu.Unlock()
	d.acctSave.Unlock()
	if prevCancel != nil {
		prevCancel()
	}

	tokCopy, zeroTok := cloneTokenSecrets(tok)
	cl := login.New(loginURL)

	// No registered machine listed (phones admit nobody) -> enter honest waiting state without solo registration (T3).
	if facts.listedHosts == 0 {
		expMs := tokCopy.Assertion.A.Exp * 1000
		st := &AccountMeshJoinStatus{
			State:        "waiting_for_online_member",
			MeshID:       startMesh,
			TargetMeshID: targetMesh,
			Fingerprint:  fp,
			ExpiresAt:    expMs,
			Reason: fmt.Sprintf("Your account's fleet %s lists no other machines. Sign in on one of its machines, or email GOAT support (%s) "+
				"to reset the account's fleet, then sign in again.", targetMesh, login.FleetResetHelpURL),
			CanRetry:       true,
			RequiresSignIn: true,
		}
		d.setAccountJoinStatusForGen(gen, st)
		workerCancel()
		zeroTok()
		res.Account = d.AccountStatus()
		res.EarlyAccess = res.Account.EarlyAccess
		res.MeshJoin = st.clone()
		return res, true, nil
	}

	attemptCtx, attemptCancel := context.WithTimeout(workerCtx, d.accountJoinInitialWait())
	stopLink := context.AfterFunc(ctx, func() {
		if errors.Is(ctx.Err(), context.Canceled) {
			attemptCancel()
		}
	})
	outcome, by, err := d.runAccountJoinAttempt(attemptCtx, gen, startMesh, hasHostPhones, tokCopy)
	stopLink()
	attemptCancel()

	if err := d.checkJoinNotAborted(workerCtx, gen); err != nil {
		workerCancel()
		zeroTok()
		return res, true, err
	}

	verdict := judgeJoin(err, d.now())
	// waitAsMember goes on in the background as a machine the mesh already admitted: only its own copy of the records
	// is still to come, or to be confirmed by the machines that did not take part yet.
	waitAsMember := func(reason string) (AccountLoginResult, bool, error) {
		deadline := d.now().Add(d.accountJoinPatience())
		st := &AccountMeshJoinStatus{
			State:        "waiting_for_online_member",
			MeshID:       startMesh,
			TargetMeshID: targetMesh,
			Fingerprint:  fp,
			ExpiresAt:    deadline.UnixMilli(),
			Reason:       reason,
			CanRetry:     true,
		}
		d.setAccountJoinStatusForGen(gen, st)
		d.spawn(func() {
			defer workerCancel()
			defer zeroTok()
			d.runSyncAsMemberWorker(workerCtx, gen, startMesh, hasHostPhones, cl, tokCopy, prov, loginURL, by, deadline)
		})
		res.Account = d.AccountStatus()
		res.EarlyAccess = res.Account.EarlyAccess
		res.MeshJoin = st.clone()
		return res, true, nil
	}
	switch {
	case err == nil && outcome.QueuedID == "":
		// Unlocked mesh admitted immediately! FinishJoin -> replaceMesh -> finalize account.
		if ferr := d.adoptAndFinalizeJoinedMesh(workerCtx, gen, startMesh, hasHostPhones, cl, tokCopy, prov, loginURL, outcome.MeshID, outcome.Records); ferr != nil {
			if errors.Is(ferr, errLoginFlightForgotten) || errors.Is(ferr, login.ErrAccountDeleting) {
				workerCancel()
				zeroTok()
				return res, true, ferr
			}
			if !d.joinEnded() {
				return waitAsMember(sanitizeAccountJoinError(ferr))
			}
			workerCancel()
			zeroTok()
			// Solo blocker or sync failure already recorded structured status; never register solo mesh.
			res.Account = d.AccountStatus()
			res.EarlyAccess = res.Account.EarlyAccess
			res.MeshJoin = d.accountJoinStatus()
			return res, true, nil
		}
		workerCancel()
		zeroTok()
		res.Account = d.AccountStatus()
		res.EarlyAccess = res.Account.EarlyAccess
		res.MeshJoin = d.accountJoinStatus()
		return res, true, nil

	case err == nil && outcome.QueuedID != "":
		// Locked mesh queued our request on `by`! Start background SyncApproved worker and return immediately.
		deadline := d.now().Add(d.accountJoinPatience())
		st := d.pendingApprovalStatus(startMesh, targetMesh, fp, outcome, deadline)
		d.setQueuedTargetForGen(gen, by, tokCopy.Entitlement)
		d.setAccountJoinStatusForGen(gen, st)
		d.spawn(func() {
			defer workerCancel()
			defer zeroTok()
			d.runPendingApprovalWorker(workerCtx, gen, startMesh, hasHostPhones, cl, tokCopy, prov, loginURL, by, targetMesh, deadline)
		})
		res.Account = d.AccountStatus()
		res.EarlyAccess = res.Account.EarlyAccess
		res.MeshJoin = st.clone()
		return res, true, nil

	case verdict.alreadyMember:
		// Issue #4252: already admitted in a prior attempt; fetch the member set via SyncApproved.
		s, serr := d.syncAsMemberOnce(workerCtx, by, tokCopy)
		if serr == nil {
			if ferr := d.adoptStoreAndFinalizeJoinedMesh(workerCtx, gen, startMesh, hasHostPhones, cl, tokCopy, prov, loginURL, s); ferr == nil || d.joinEnded() {
				workerCancel()
				zeroTok()
				res.Account = d.AccountStatus()
				res.EarlyAccess = res.Account.EarlyAccess
				res.MeshJoin = d.accountJoinStatus()
				return res, true, nil
			}
		}
		// Keep retrying in background if transient.
		return waitAsMember("This machine is already a member of your fleet; waiting to sync from an online machine.")

	case !verdict.refused:
		// T3: no online member yet, or one that went away before it answered -> honest waiting state with background
		// retry until the assertion expires.
		expTime := time.Unix(tokCopy.Assertion.A.Exp, 0)
		st := &AccountMeshJoinStatus{
			State:        "waiting_for_online_member",
			MeshID:       startMesh,
			TargetMeshID: targetMesh,
			Fingerprint:  fp,
			ExpiresAt:    expTime.UnixMilli(),
			CanRetry:     true,
		}
		d.setAccountJoinStatusForGen(gen, st)
		d.spawn(func() {
			defer workerCancel()
			defer zeroTok()
			d.runWaitingOnlineWorker(workerCtx, gen, startMesh, hasHostPhones, cl, tokCopy, prov, loginURL, expTime)
		})
		res.Account = d.AccountStatus()
		res.EarlyAccess = res.Account.EarlyAccess
		res.MeshJoin = st.clone()
		return res, true, nil

	default:
		// A member's explained refusal or a mismatch — NEVER fall through to solo registration!
		d.setJoinRefused(gen, startMesh, targetMesh, err, verdict)
		workerCancel()
		zeroTok()
		res.Account = d.AccountStatus()
		res.EarlyAccess = res.Account.EarlyAccess
		res.MeshJoin = d.accountJoinStatus()
		return res, true, nil
	}
}

func (d *Daemon) checkNotDeletingOrForgotten(ctx context.Context) error {
	if ctx != nil && ctx.Err() != nil {
		return errLoginFlightForgotten
	}
	if d.isAccountDeleting() {
		return login.ErrAccountDeleting
	}
	if intent, hasIntent, _ := d.loadDeleteIntent(); hasIntent && intent != nil && !intent.RemoteDeleted {
		return login.ErrAccountDeleting
	}
	return nil
}

func (d *Daemon) runAccountJoinAttempt(
	ctx context.Context,
	gen uint64,
	startMesh string,
	hasHostPhones bool,
	tok *login.Token,
) (mesh.AccountOutcome, login.OfferedMember, error) {
	if err := d.checkJoinNotAborted(ctx, gen); err != nil {
		return mesh.AccountOutcome{}, login.OfferedMember{}, err
	}
	if blocker := d.soloMeshBlocker(startMesh, hasHostPhones); blocker != "" {
		return mesh.AccountOutcome{}, login.OfferedMember{}, fmt.Errorf("non-solo mesh: %s", blocker)
	}
	relays := d.accountJoinRelays()
	if len(relays) == 0 {
		return mesh.AccountOutcome{}, login.OfferedMember{}, errors.New("no relays configured to reach your account fleet")
	}
	dialCtx := d.accountJoinRelayContext(ctx, tok.Entitlement)
	out, by, err := AccountJoin(dialCtx, relays, d.id, d.nodeName(), tok.Assertion, tok.Mesh.Members)
	if err != nil {
		return out, by, err
	}
	if out.MeshID != tok.Mesh.MeshID {
		return mesh.AccountOutcome{}, by, &joinRefusal{code: refusalBindingMismatch, msg: fmt.Sprintf("member %s offered mesh %s, but your account is registered with %s", by.Name, out.MeshID, tok.Mesh.MeshID)}
	}
	return out, by, nil
}

func (d *Daemon) syncAsMemberOnce(ctx context.Context, first login.OfferedMember, tok *login.Token) (*mesh.Store, error) {
	relays := d.accountJoinRelays()
	dialCtx := d.accountJoinRelayContext(ctx, tok.Entitlement)
	order := make([]login.OfferedMember, 0, len(tok.Mesh.Members)+1)
	seen := map[string]bool{}
	if first.NodeID != "" {
		order = append(order, first)
		seen[first.NodeID] = true
	}
	for _, m := range tok.Mesh.Members {
		if !seen[m.NodeID] && m.NodeID != d.nodeID && m.IsHost() {
			order = append(order, m)
			seen[m.NodeID] = true
		}
	}
	var lastErr error
	for _, m := range order {
		sctx, cancel := context.WithTimeout(dialCtx, accountJoinSyncTimeout)
		s, err := SyncApproved(sctx, relays, d.id, m, tok.Mesh.MeshID)
		cancel()
		if err == nil {
			return s, nil
		}
		lastErr = err
	}
	if lastErr == nil {
		lastErr = ErrNoMemberOnline
	}
	return nil, lastErr
}

func (d *Daemon) adoptAndFinalizeJoinedMesh(
	ctx context.Context,
	gen uint64,
	startMesh string,
	hasHostPhones bool,
	cl *login.Client,
	tok *login.Token,
	prov, loginURL string,
	meshID string,
	records []*mesh.Record,
) error {
	s, err := mesh.CheckJoined(d.st, d.id, meshID, records)
	if err != nil {
		// Records that do not verify are not the mesh this sign-in is for.
		d.setJoinRefused(gen, startMesh, tok.Mesh.MeshID, err, joinVerdict{refused: true, code: refusalOther})
		return err
	}
	return d.adoptStoreAndFinalizeJoinedMesh(ctx, gen, startMesh, hasHostPhones, cl, tok, prov, loginURL, s)
}

func (d *Daemon) adoptStoreAndFinalizeJoinedMesh(
	ctx context.Context,
	gen uint64,
	startMesh string,
	hasHostPhones bool,
	cl *login.Client,
	tok *login.Token,
	prov, loginURL string,
	s *mesh.Store,
) error {
	if err := d.checkJoinNotAborted(ctx, gen); err != nil {
		return err
	}
	relays := d.accountJoinRelays()
	dialCtx := d.accountJoinRelayContext(ctx, tok.Entitlement)
	refusers := d.joinRefusers(gen)
	if refusers == nil {
		return errLoginFlightForgotten
	}
	if _, _, err := finishJoin(dialCtx, relays, d.id, s, tok.Mesh.Members, tok.Assertion, refusers); err != nil {
		// Only a final verdict is written: the callers go on trying otherwise.
		if v := judgeJoin(err, d.now()); v.refused {
			d.setJoinRefused(gen, startMesh, tok.Mesh.MeshID, err, v)
		} else if names := refusers.names(); len(names) > 0 {
			return fmt.Errorf("%s refuses this machine. Trying again; if it was removed from your account, sign in again to read the current list", strings.Join(names, ", "))
		}
		return err
	}

	// Acquire outgoing join barrier and re-verify T2 + T4 under admitMu right before replaceMesh.
	end, err := d.beginOutgoingJoin(ctx)
	if err != nil {
		return err
	}
	d.admitMu.Lock()
	if err := d.checkJoinNotAborted(ctx, gen); err != nil {
		d.admitMu.Unlock()
		end()
		return err
	}
	if blocker := d.soloMeshBlocker(startMesh, hasHostPhones); blocker != "" {
		d.admitMu.Unlock()
		end()
		d.setAccountJoinStatusForGen(gen, &AccountMeshJoinStatus{
			State:        "conflict_non_solo",
			MeshID:       d.view().MeshID,
			TargetMeshID: tok.Mesh.MeshID,
			Fingerprint:  ident.Fingerprint(d.id.NoisePub),
			Blocker:      blocker,
			Reason:       soloMeshBlockerMessage(blocker, tok.Mesh.MeshID),
		})
		return fmt.Errorf("non-solo mesh: %s", blocker)
	}
	name := d.nodeName()
	if self, ok := s.View().Members[d.selfKey()]; ok && self.Name != "" {
		name = self.Name
	}
	// Bind the verified joined record set to d.st before replaceMesh saves mesh.json.
	persisted, perr := mesh.CheckJoined(d.st, d.id, s.MeshID, s.Records())
	if perr != nil {
		d.admitMu.Unlock()
		end()
		return perr
	}
	s = persisted
	repErr := d.replaceMesh(s, nil, name)
	d.admitMu.Unlock()
	end()
	if repErr != nil {
		if d.view().MeshID != s.MeshID {
			return repErr
		}
		// This machine is in the mesh already; only what comes after the swap (its config) was not saved.
		d.opt.Logf("account join: %v", repErr)
	}

	// Only AFTER releasing admitMu and joiningOut: re-check gen, advance OwnerGuard lineage
	// against the JOINED meshID, register with login service (if assertion still live), and apply local account state.
	return d.finalizeJoinedAccount(ctx, gen, cl, tok, prov, loginURL, s)
}

func (d *Daemon) finalizeJoinedAccount(
	ctx context.Context,
	gen uint64,
	cl *login.Client,
	tok *login.Token,
	prov, loginURL string,
	s *mesh.Store,
) error {
	if err := d.checkJoinNotAborted(ctx, gen); err != nil {
		return err
	}
	joinedMeshID := s.MeshID
	memberCount := len(s.View().Members)
	localState := d.buildLocalAccountState(tok, prov, loginURL)
	// Keep the onboarding token until registration or refresh supplies an allowed token.

	// OwnerGuard tombstone re-sign-up uses joinedMeshID (NEVER the discarded solo meshID).
	if tok.Account.Sub != "" {
		if maxGen, hasTomb := d.ownerGuard.TombstoneMaxGen(tok.Account.Sub); hasTomb {
			if _, err := d.ClaimOwnerLineage(CanonicalOwnerLineage{
				AccountSub: tok.Account.Sub,
				LineageID:  joinedMeshID,
				MeshID:     joinedMeshID,
				Generation: maxGen + 1,
			}); err != nil {
				d.setAccountJoinStatusForGen(gen, &AccountMeshJoinStatus{
					State:        "refused",
					MeshID:       joinedMeshID,
					TargetMeshID: joinedMeshID,
					Fingerprint:  ident.Fingerprint(d.id.NoisePub),
					Reason:       sanitizeAccountJoinError(err),
					RefusalCode:  refusalOther,
				})
				return err
			}
		}
	}

	if err := d.checkJoinNotAborted(ctx, gen); err != nil {
		return err
	}

	// Register this node under the joined meshID; a slow approval may outlive the 600s assertion,
	// in which case we keep replaceMesh intact and defer registration to next sign-in (CONTRACT/cli/login.go:364-380).
	registrationPending := false
	expired := !d.now().Before(time.Unix(tok.Assertion.A.Exp, 0).Add(login.Skew))
	if expired {
		registrationPending = true
	} else {
		reg, err := cl.RegisterWithResult(ctx, d.id, tok.Assertion, joinedMeshID)
		if err != nil {
			var h *login.HTTPError
			switch {
			case errors.Is(err, login.ErrAssertionUsed):
				if ref, rerr := d.refreshAccountEntitlement(ctx, cl, localState.AccountID); rerr == nil && ref != nil && strings.TrimSpace(ref.Entitlement) != "" {
					localState.EntitlementRaw = []byte(strings.TrimSpace(ref.Entitlement))
				}
			case errors.As(err, &h) && (h.Status == http.StatusGone || strings.Contains(strings.ToLower(h.Body), "expired")):
				registrationPending = true
			default:
				// Node is already a verified member of joinedMeshID; log and defer registration rather than rolling back.
				d.opt.Logf("account join register deferred: %v", err)
				registrationPending = true
			}
		} else if reg != nil && strings.TrimSpace(reg.Entitlement) != "" {
			localState.EntitlementRaw = []byte(strings.TrimSpace(reg.Entitlement))
		} else if len(localState.EntitlementRaw) == 0 || !entitlementAllowsRelay(string(localState.EntitlementRaw)) {
			if ref, rerr := d.refreshAccountEntitlement(ctx, cl, localState.AccountID); rerr == nil && ref != nil && strings.TrimSpace(ref.Entitlement) != "" {
				localState.EntitlementRaw = []byte(strings.TrimSpace(ref.Entitlement))
			}
		}
	}

	if err := d.setLocalAccountStateIfJoinGen(ctx, localState, gen); err != nil {
		return err
	}
	// Persist CLI-compatible login.json non-secret metadata best-effort.
	_ = d.st.WriteJSON("login.json", map[string]string{
		"loginUrl": loginURL,
		"sub":      tok.Account.Sub,
		"email":    tok.Account.Email,
		"meshId":   joinedMeshID,
	}, 0o600)
	d.clearFleetDisplaced()
	d.pokeEntitlementRefresh()
	d.spawn(func() { d.pushAll(d.runCtx) })

	d.setAccountJoinStatusForGen(gen, &AccountMeshJoinStatus{
		State:               "joined",
		MeshID:              joinedMeshID,
		TargetMeshID:        joinedMeshID,
		Fingerprint:         ident.Fingerprint(d.id.NoisePub),
		MemberCount:         memberCount,
		RegistrationPending: registrationPending,
	})
	return nil
}

func (d *Daemon) runPendingApprovalWorker(
	ctx context.Context,
	gen uint64,
	startMesh string,
	hasHostPhones bool,
	cl *login.Client,
	tok *login.Token,
	prov, loginURL string,
	by login.OfferedMember,
	targetMesh string,
	deadline time.Time,
) {
	retry := d.accountJoinRetryInterval()
	timer := time.NewTimer(retry)
	defer timer.Stop()
	// The question runs beside the syncs, which can take minutes each. A denial ends both.
	ctx, stop := context.WithCancel(ctx)
	defer stop()
	d.spawn(func() { d.watchPendingRequest(ctx, stop, gen, startMesh, tok, by, targetMesh) })
	for d.now().Before(deadline) {
		select {
		case <-ctx.Done():
			return
		case <-d.stopCh:
			return
		case <-timer.C:
		}
		if d.checkJoinNotAborted(ctx, gen) != nil {
			return
		}
		if blocker := d.soloMeshBlocker(startMesh, hasHostPhones); blocker != "" {
			d.setAccountJoinStatusForGen(gen, &AccountMeshJoinStatus{
				State:        "conflict_non_solo",
				MeshID:       d.view().MeshID,
				TargetMeshID: targetMesh,
				Fingerprint:  ident.Fingerprint(d.id.NoisePub),
				Blocker:      blocker,
				Reason:       soloMeshBlockerMessage(blocker, targetMesh),
			})
			return
		}
		s, err := d.syncAsMemberOnce(ctx, by, tok)
		if err == nil {
			if ferr := d.adoptStoreAndFinalizeJoinedMesh(ctx, gen, startMesh, hasHostPhones, cl, tok, prov, loginURL, s); ferr == nil {
				return
			}
			// If another outgoing join was temporarily in progress, retry until deadline.
			if d.joinEnded() {
				return
			}
		} else if !errors.Is(err, ErrNotApproved) {
			d.opt.Logf("account join approval sync (%s): %v; retrying", by.Name, err)
		}
		timer.Reset(retry)
	}
	d.setAccountJoinStatusForGen(gen, &AccountMeshJoinStatus{
		State:          "expired",
		MeshID:         startMesh,
		TargetMeshID:   targetMesh,
		Fingerprint:    ident.Fingerprint(d.id.NoisePub),
		Reason:         "No machine approved this request in time. Sign in again to send a fresh request.",
		CanRetry:       true,
		RequiresSignIn: true,
	})
}

// watchPendingRequest asks by, the member that queued this machine, what became of the request: a denial ends the flow at
// once instead of after the patience runs out, and a challenge burned by a sign-out there is replaced. Any other answer, or
// none, leaves the syncs to find out; a member that does not know the question is not asked again.
func (d *Daemon) watchPendingRequest(ctx context.Context, stop context.CancelFunc, gen uint64, startMesh string, tok *login.Token, by login.OfferedMember, targetMesh string) {
	tick := time.NewTicker(d.accountCheckPendingInterval())
	defer tick.Stop()
	for {
		select {
		case <-ctx.Done():
			return
		case <-d.stopCh:
			return
		case <-tick.C:
		}
		st, err := d.checkPendingOnce(ctx, tok, by)
		if ctx.Err() != nil || d.checkJoinNotAborted(ctx, gen) != nil {
			return
		}
		var refused *mesh.RefusedError
		switch {
		case errors.As(err, &refused) && refused.Reason == "expected an assertion":
			return
		case err != nil:
		case st.Status == mesh.PendingDenied:
			d.setJoinRefused(gen, startMesh, targetMesh, errors.New(deniedReason),
				joinVerdict{refused: true, code: refusalDenied, deniedUntil: clampDeniedUntil(st.DeniedUntilMs, d.now())})
			stop()
			return
		case st.QRStale:
			rctx, cancel := context.WithTimeout(ctx, accountCheckPendingTimeout)
			_, err := d.AccountJoinQRRefresh(rctx)
			cancel()
			if err != nil {
				d.opt.Logf("account join QR refresh (%s): %v; trying again", by.Name, err)
			}
		}
	}
}

func (d *Daemon) checkPendingOnce(ctx context.Context, tok *login.Token, by login.OfferedMember) (mesh.PendingStatus, error) {
	noise, err := ident.DecodeKey(by.NoisePub)
	if err != nil {
		return mesh.PendingStatus{}, err
	}
	ctx, cancel := context.WithTimeout(d.accountJoinRelayContext(ctx, tok.Entitlement), accountCheckPendingTimeout)
	defer cancel()
	sec, err := OpenAny(ctx, d.accountJoinRelays(), by.NodeID, func(conn relay.Conn) (*session.Secure, error) {
		return session.Initiate(ctx, conn, session.KindAccount, by.NodeID, noise, d.id, nil, session.Payload{V: 1, Stream: "account", Name: d.nodeName()})
	})
	if err != nil {
		return mesh.PendingStatus{}, err
	}
	defer sec.Close(wire.CodeNormal)
	return mesh.CheckPending(ctx, sec)
}

func (d *Daemon) runWaitingOnlineWorker(
	ctx context.Context,
	gen uint64,
	startMesh string,
	hasHostPhones bool,
	cl *login.Client,
	tok *login.Token,
	prov, loginURL string,
	expTime time.Time,
) {
	retry := d.accountJoinRetryInterval()
	timer := time.NewTimer(retry)
	defer timer.Stop()
	fp := ident.Fingerprint(d.id.NoisePub)
	targetMesh := tok.Mesh.MeshID
	lost := 0 // attempts in a row that reached a member and lost its answer

	for d.now().Before(expTime) {
		select {
		case <-ctx.Done():
			return
		case <-d.stopCh:
			return
		case <-timer.C:
		}
		if d.checkJoinNotAborted(ctx, gen) != nil {
			return
		}
		if blocker := d.soloMeshBlocker(startMesh, hasHostPhones); blocker != "" {
			d.setAccountJoinStatusForGen(gen, &AccountMeshJoinStatus{
				State:        "conflict_non_solo",
				MeshID:       d.view().MeshID,
				TargetMeshID: targetMesh,
				Fingerprint:  fp,
				Blocker:      blocker,
				Reason:       soloMeshBlockerMessage(blocker, targetMesh),
			})
			return
		}
		attemptCtx, cancel := context.WithTimeout(ctx, d.accountJoinInitialWait())
		outcome, by, err := d.runAccountJoinAttempt(attemptCtx, gen, startMesh, hasHostPhones, tok)
		cancel()
		if d.checkJoinNotAborted(ctx, gen) != nil {
			return
		}
		verdict := judgeJoin(err, d.now())
		switch {
		case err == nil && outcome.QueuedID == "":
			if ferr := d.adoptAndFinalizeJoinedMesh(ctx, gen, startMesh, hasHostPhones, cl, tok, prov, loginURL, outcome.MeshID, outcome.Records); ferr == nil || d.joinEnded() {
				return
			}
			// Admitted, but not every machine took part yet: from here on as a member.
			d.runSyncAsMemberWorker(ctx, gen, startMesh, hasHostPhones, cl, tok, prov, loginURL, by, d.now().Add(d.accountJoinPatience()))
			return
		case err == nil && outcome.QueuedID != "":
			deadline := d.now().Add(d.accountJoinPatience())
			d.setQueuedTargetForGen(gen, by, tok.Entitlement)
			d.setAccountJoinStatusForGen(gen, d.pendingApprovalStatus(startMesh, targetMesh, fp, outcome, deadline))
			d.runPendingApprovalWorker(ctx, gen, startMesh, hasHostPhones, cl, tok, prov, loginURL, by, targetMesh, deadline)
			return
		case verdict.alreadyMember:
			deadline := d.now().Add(d.accountJoinPatience())
			d.runSyncAsMemberWorker(ctx, gen, startMesh, hasHostPhones, cl, tok, prov, loginURL, by, deadline)
			return
		case verdict.refused:
			d.setJoinRefused(gen, startMesh, targetMesh, err, verdict)
			return
		case by.NodeID != "":
			// A member answered and then went away: it may have queued the request, so ask less often.
			lost = min(lost+1, accountJoinMaxBackoff)
		default:
			lost = 0 // still offline
		}
		timer.Reset(retry << lost)
	}

	d.setAccountJoinStatusForGen(gen, &AccountMeshJoinStatus{
		State:          "expired",
		MeshID:         startMesh,
		TargetMeshID:   targetMesh,
		Fingerprint:    fp,
		ExpiresAt:      expTime.UnixMilli(),
		Reason:         "No machine came online before sign-in expired. Bring an existing machine online and sign in again, or join via invite.",
		CanRetry:       true,
		RequiresSignIn: true,
	})
}

func (d *Daemon) runSyncAsMemberWorker(
	ctx context.Context,
	gen uint64,
	startMesh string,
	hasHostPhones bool,
	cl *login.Client,
	tok *login.Token,
	prov, loginURL string,
	first login.OfferedMember,
	deadline time.Time,
) {
	retry := d.accountJoinRetryInterval()
	timer := time.NewTimer(retry)
	defer timer.Stop()
	for d.now().Before(deadline) {
		select {
		case <-ctx.Done():
			return
		case <-d.stopCh:
			return
		case <-timer.C:
		}
		if d.checkJoinNotAborted(ctx, gen) != nil {
			return
		}
		s, err := d.syncAsMemberOnce(ctx, first, tok)
		if err == nil {
			if ferr := d.adoptStoreAndFinalizeJoinedMesh(ctx, gen, startMesh, hasHostPhones, cl, tok, prov, loginURL, s); ferr == nil || d.joinEnded() {
				return
			}
		}
		timer.Reset(retry)
	}
	d.setAccountJoinStatusForGen(gen, &AccountMeshJoinStatus{
		State:          "expired",
		MeshID:         startMesh,
		TargetMeshID:   tok.Mesh.MeshID,
		Fingerprint:    ident.Fingerprint(d.id.NoisePub),
		Reason:         "Could not sync from an online machine in time. Sign in again to retry.",
		CanRetry:       true,
		RequiresSignIn: true,
	})
}

// sanitizePendingViews projects Pending entries to non-secret display records (no Card, no assertion hash).
func sanitizePendingViews(list []Pending) []PendingView {
	out := make([]PendingView, 0, len(list))
	for _, p := range list {
		out = append(out, PendingView{
			ID:          p.ID,
			Fingerprint: p.Fingerprint,
			Name:        p.Name,
			NodeID:      p.NodeID,
			Email:       p.Email,
			At:          p.At,
			ExpiresAt:   p.At + PendingTTL.Milliseconds(),
		})
	}
	return out
}

// pendingJSONLine renders one sanitized watch line for pending.watch / account.pending.watch.
func pendingJSONLine(list []Pending) []byte {
	b, _ := json.Marshal(map[string]any{
		"t":        "account-pending",
		"requests": sanitizePendingViews(list),
	})
	return append(b, '\n')
}
