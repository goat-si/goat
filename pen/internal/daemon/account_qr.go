package daemon

import (
	"context"
	"crypto/ed25519"
	"crypto/subtle"
	"errors"
	"fmt"
	"strings"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/login"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/session"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

const qrApprovalMaxSkewMs = int64(60_000)

// AccountQRInspectResult is the sanitized Quishing-defense metadata returned by account.qr.inspect.
// It NEVER returns verifyCode, card, assertion, or private key material.
type AccountQRInspectResult struct {
	RequestID           string `json:"requestId"`
	AccountID           string `json:"accountId"`
	DeviceName          string `json:"deviceName"`
	DeviceOS            string `json:"deviceOs,omitempty"`
	IPRegion            string `json:"ipRegion,omitempty"`
	Email               string `json:"email,omitempty"`
	HostFingerprint     string `json:"hostFingerprint"`
	NewDevicePubKeyHash string `json:"newDevicePubKeyHash"`
	NewDeviceSignPub    string `json:"newDeviceSignPub"`
	NewDeviceNoisePub   string `json:"newDeviceNoisePub"`
	MeshID              string `json:"meshId"`
	ApproverNodeID      string `json:"approverNodeId"`
	QRExpiresAt         int64  `json:"qrExpiresAt"`
}

// bumpAcctGenLocked increments d.acctGen and mirrors it atomically; caller holds d.acctSave.
func (d *Daemon) bumpAcctGenLocked() uint64 {
	d.acctGen++
	d.acctGenAtomic.Store(d.acctGen)
	return d.acctGen
}

func samePendingBinding(v *mesh.View, p Pending) error {
	if p.Issuer == "" || p.Kid == "" {
		return errors.New("this request was queued by an older pen and does not say which login service and key it signed in with; on the new machine run goat2-pen login again, then approve the new request")
	}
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

func boundAccountIDFromView(v *mesh.View) string {
	if v == nil || v.Account == nil {
		return ""
	}
	if v.Account.AccountID != "" {
		return v.Account.AccountID
	}
	return v.Account.Sub
}

// queueRequestWithQR keeps an account join while the mesh is locked and mints a short-lived
// Scenario 1 QR challenge + independent 6-digit verifyCode (sent only over E2EE KindAccount to
// the joining machine). Runs inside mesh.Store.DoAsMember so it never locks d.acctSave.
func (d *Daemon) queueRequestWithQR(card *mesh.Card, c mesh.Claim, deviceOS, observedAddr string) (mesh.QueuedQR, error) {
	noise, err := ident.DecodeKey(card.C.NoisePub)
	if err != nil {
		return mesh.QueuedQR{}, err
	}
	reqID, err := randomToken128()
	if err != nil {
		return mesh.QueuedQR{}, err
	}
	challenge, err := randomToken128()
	if err != nil {
		return mesh.QueuedQR{}, err
	}
	verifyCode, err := randomVerifyCode6()
	if err != nil {
		return mesh.QueuedQR{}, err
	}
	now := d.now()
	fp := ident.Fingerprint(noise)
	meshID := ""
	if s := d.mesh(); s != nil {
		meshID = s.MeshID
	}
	p := Pending{
		ID:                 fp[:9],
		Fingerprint:        fp,
		Name:               card.C.Name,
		NodeID:             card.C.NodeID,
		SignPub:            card.C.SignPub,
		Email:              c.Email,
		Sub:                c.Sub,
		AccountID:          c.AccountID,
		Kid:                c.Kid,
		Issuer:             c.Issuer,
		Assertion:          c.Hash,
		At:                 now.UnixMilli(),
		Card:               card,
		RequestID:          reqID,
		QRChallenge:        challenge,
		QRExpiresAt:        now.Add(DefaultQRChallengeTTL).UnixMilli(),
		QRUsed:             false,
		VerifyCode:         verifyCode,
		DeviceOS:           sanitizeDeviceOS(deviceOS),
		ObservedRemoteAddr: sanitizeIPRegion(observedAddr),
		HostFingerprint:    fp,
		MeshID:             meshID,
		ApproverNodeID:     d.nodeID,
		AcctGen:            d.acctGenAtomic.Load(),
	}
	if err := d.pending.addWithQR(p, now, true); err != nil {
		return mesh.QueuedQR{}, err
	}
	d.opt.Logf("queued %s (%s, %s); approve with: goat2-pen approve '%s'", p.Name, p.Email, fp, fp)
	return mesh.QueuedQR{
		ID:               p.ID,
		QRRequestID:      p.RequestID,
		QRChallenge:      p.QRChallenge,
		QRExpiresAt:      p.QRExpiresAt,
		QRApproverNodeID: p.ApproverNodeID,
		QRVerifyCode:     p.VerifyCode,
	}, nil
}

// refreshPendingQR rotates the short-lived QR challenge + verifyCode for an already-queued machine
// authenticated by its Noise static key remoteNoisePub. Runs inside mesh.Store.DoAsMember.
func (d *Daemon) refreshPendingQR(remoteNoisePub string, v *mesh.View) (mesh.QueuedQR, error) {
	if d.isAccountDeleting() {
		return mesh.QueuedQR{}, errors.New("account deletion is in progress")
	}
	if v == nil || v.Account == nil {
		return mesh.QueuedQR{}, errors.New("this mesh is not bound to an account")
	}
	p, err := d.pending.refreshQRForNoise(
		remoteNoisePub,
		DefaultQRChallengeTTL,
		d.now(),
		d.acctGenAtomic.Load(),
		v.MeshID,
		d.nodeID,
		func(p Pending) error {
			if err := samePendingBinding(v, p); err != nil {
				return err
			}
			if _, revoked := v.Revoked[p.SignPub]; revoked {
				return errors.New("this key was revoked")
			}
			return nil
		},
	)
	if err != nil {
		return mesh.QueuedQR{}, err
	}
	return mesh.QueuedQR{
		ID:               p.ID,
		QRRequestID:      p.RequestID,
		QRChallenge:      p.QRChallenge,
		QRExpiresAt:      p.QRExpiresAt,
		QRApproverNodeID: p.ApproverNodeID,
		QRVerifyCode:     p.VerifyCode,
	}, nil
}

// inspectAccountQR verifies a scanned Scenario 1 QR challenge and returns sanitized Quishing-defense
// metadata without ever disclosing verifyCode, card, or assertion.
func (d *Daemon) inspectAccountQR(req Request) (AccountQRInspectResult, error) {
	if d.isAccountDeleting() {
		return AccountQRInspectResult{}, errors.New("account deletion is in progress")
	}
	reqID := strings.TrimSpace(req.RequestID)
	challenge := strings.TrimSpace(req.JoinChallenge)
	pubKeyHash := strings.TrimSpace(req.NewDevicePubKeyHash)
	if reqID == "" || challenge == "" || pubKeyHash == "" {
		return AccountQRInspectResult{}, errors.New("requestId, joinChallenge, and newDevicePubKeyHash are required")
	}
	now := d.now()
	nowMs := now.UnixMilli()

	// Lock order: acctSave -> meshMu (via d.view) -> pending.mu.
	d.acctSave.Lock()
	defer d.acctSave.Unlock()
	if d.isAccountDeleting() {
		return AccountQRInspectResult{}, errors.New("account deletion is in progress")
	}
	v := d.view()
	if v == nil || v.Account == nil {
		return AccountQRInspectResult{}, errors.New("this mesh is not bound to an account")
	}

	b := d.pending
	b.mu.Lock()
	b.pruneLocked(now)
	var p *Pending
	for i := range b.list {
		if b.list[i].RequestID == reqID {
			cp := b.list[i]
			p = &cp
			break
		}
	}
	if p == nil {
		b.mu.Unlock()
		return AccountQRInspectResult{}, errors.New("qr_challenge_not_found")
	}
	if until, denied := b.denied[p.SignPub]; denied && nowMs < until {
		b.mu.Unlock()
		return AccountQRInspectResult{}, errors.New("device_denied")
	}
	b.mu.Unlock()

	if len(challenge) != len(p.QRChallenge) || subtle.ConstantTimeCompare([]byte(challenge), []byte(p.QRChallenge)) != 1 {
		return AccountQRInspectResult{}, errors.New("qr_challenge_invalid")
	}
	if p.QRUsed {
		return AccountQRInspectResult{}, errors.New("challenge_burned")
	}
	if nowMs >= p.QRExpiresAt {
		return AccountQRInspectResult{}, errors.New("qr_challenge_expired")
	}
	if p.AcctGen != d.acctGen {
		return AccountQRInspectResult{}, errors.New("account_epoch_changed")
	}
	if err := samePendingBinding(v, *p); err != nil {
		return AccountQRInspectResult{}, err
	}
	if p.MeshID != "" && p.MeshID != v.MeshID {
		return AccountQRInspectResult{}, errors.New("mesh_mismatch")
	}
	if _, revoked := v.Revoked[p.SignPub]; revoked {
		return AccountQRInspectResult{}, errors.New("this key was revoked")
	}
	if p.Card == nil || p.Card.Verify() != nil {
		return AccountQRInspectResult{}, errors.New("pending card invalid")
	}
	sp, err1 := ident.DecodeKey(p.Card.C.SignPub)
	np, err2 := ident.DecodeKey(p.Card.C.NoisePub)
	if err1 != nil || err2 != nil {
		return AccountQRInspectResult{}, errors.New("pending card keys invalid")
	}
	wantHash, err := login.DevicePubKeyHash(sp, np)
	if err != nil {
		return AccountQRInspectResult{}, err
	}
	if len(pubKeyHash) != len(wantHash) || subtle.ConstantTimeCompare([]byte(pubKeyHash), []byte(wantHash)) != 1 {
		return AccountQRInspectResult{}, errors.New("qr_pubkey_hash_mismatch")
	}
	hostFP := p.HostFingerprint
	if hostFP == "" {
		hostFP = p.Fingerprint
	}
	approverNode := p.ApproverNodeID
	if approverNode == "" {
		approverNode = d.nodeID
	}
	return AccountQRInspectResult{
		RequestID:           p.RequestID,
		AccountID:           boundAccountIDFromView(v),
		DeviceName:          p.Name,
		DeviceOS:            p.DeviceOS,
		IPRegion:            p.ObservedRemoteAddr,
		Email:               p.Email,
		HostFingerprint:     hostFP,
		NewDevicePubKeyHash: wantHash,
		NewDeviceSignPub:    p.Card.C.SignPub,
		NewDeviceNoisePub:   p.Card.C.NoisePub,
		MeshID:              v.MeshID,
		ApproverNodeID:      approverNode,
		QRExpiresAt:         p.QRExpiresAt,
	}, nil
}

// approveAccountQR verifies a trusted phone's Ed25519 signature over MeshJoinApproveV1 reconstructed
// strictly from trusted state and permanently admits the joining machine (ViaGoogle for mixed-version
// DAG compatibility). Follows d.approve's exact joiningOut/accountAdmissions barrier and strict lock
// order: acctSave -> serviceBook.mu / roomKeys.mu / pending.mu / meshMu (never acquires admitMu).
func (d *Daemon) approveAccountQR(ctx context.Context, req Request) (ApproveResult, error) {
	if d.isAccountDeleting() {
		return ApproveResult{}, errors.New("account deletion is in progress")
	}
	// Exact d.approve barrier: never admit while an outgoing join runs, and count ourselves so one
	// starting concurrently waits for this approval without ever acquiring admitMu.
	if d.joiningOut.Load() != 0 {
		return ApproveResult{}, errors.New("this node is joining another mesh; approve after that ends")
	}
	d.accountAdmissions.Add(1)
	defer d.accountAdmissions.Add(-1)
	if d.joiningOut.Load() != 0 {
		return ApproveResult{}, errors.New("this node is joining another mesh; approve after that ends")
	}

	reqID := strings.TrimSpace(req.RequestID)
	challenge := strings.TrimSpace(req.JoinChallenge)
	verifyCode := strings.TrimSpace(req.VerifyCode)
	approverPhoneID := strings.TrimSpace(req.ApproverPhoneID)
	sigB64 := strings.TrimSpace(req.Signature)
	if reqID == "" || challenge == "" || verifyCode == "" || approverPhoneID == "" || sigB64 == "" || req.ApprovedAtMs == 0 {
		return ApproveResult{}, errors.New("requestId, joinChallenge, verifyCode, approverPhoneId, approvedAtMs, and signature are required")
	}
	if len(sigB64) != 86 {
		return ApproveResult{}, errors.New("invalid_signature: signature must be canonical base64url")
	}
	sig, err := strictB64.DecodeString(sigB64)
	if err != nil || len(sig) != ed25519.SignatureSize {
		return ApproveResult{}, errors.New("invalid_signature: malformed signature")
	}
	now := d.now()
	nowMs := now.UnixMilli()
	skew := int64(req.ApprovedAtMs) - nowMs
	if skew < -qrApprovalMaxSkewMs || skew > qrApprovalMaxSkewMs {
		return ApproveResult{}, errors.New("qr_approval_timestamp_skew: approvedAtMs outside +/-60s window")
	}

	// Lock order: acctSave -> (meshMu via d.view) -> serviceBook.mu -> roomKeys.mu -> pending.mu -> mesh.Store.mu.
	// Leaf locks are never nested with each other.
	d.acctSave.Lock()
	if d.isAccountDeleting() {
		d.acctSave.Unlock()
		return ApproveResult{}, errors.New("account deletion is in progress")
	}
	v := d.view()
	if v == nil || v.Account == nil {
		d.acctSave.Unlock()
		return ApproveResult{}, errors.New("this mesh is not bound to an account")
	}
	boundAccountID := boundAccountIDFromView(v)
	if boundAccountID == "" {
		d.acctSave.Unlock()
		return ApproveResult{}, errors.New("bound account id unavailable")
	}

	// Authoritative phone signPub lookup in Pen reg.clients (NEVER trust caller-supplied approverSignPub).
	phoneEntry, listed := d.svc.lookupClientByID(approverPhoneID)
	if !listed {
		d.acctSave.Unlock()
		return ApproveResult{}, errors.New("approver_phone_not_listed")
	}
	if phoneEntry.SignPub == "" {
		d.acctSave.Unlock()
		return ApproveResult{}, errors.New("approver_phone_sign_key_not_bound")
	}
	pinnedSignPub, ok := decodeKey32(phoneEntry.SignPub)
	if !ok {
		d.acctSave.Unlock()
		return ApproveResult{}, errors.New("approver_phone_sign_key_invalid")
	}
	if d.roomKeys.isPhoneRevoked(boundAccountID, v.MeshID, phoneEntry.NoisePub) {
		d.acctSave.Unlock()
		return ApproveResult{}, errors.New("approver_phone_revoked")
	}

	// Atomically validate challenge, burn on 1 wrong verifyCode, verify Ed25519 signature, and mark QRUsed=true.
	b := d.pending
	b.mu.Lock()
	b.pruneLocked(now)
	idx := -1
	for i := range b.list {
		if b.list[i].RequestID == reqID {
			idx = i
			break
		}
	}
	if idx < 0 {
		b.mu.Unlock()
		d.acctSave.Unlock()
		return ApproveResult{}, errors.New("qr_challenge_not_found")
	}
	p := b.list[idx]
	if until, denied := b.denied[p.SignPub]; denied && nowMs < until {
		b.mu.Unlock()
		d.acctSave.Unlock()
		return ApproveResult{}, errors.New("device_denied")
	}
	if len(challenge) != len(p.QRChallenge) || subtle.ConstantTimeCompare([]byte(challenge), []byte(p.QRChallenge)) != 1 {
		b.mu.Unlock()
		d.acctSave.Unlock()
		return ApproveResult{}, errors.New("qr_challenge_invalid")
	}
	if p.QRUsed {
		b.mu.Unlock()
		d.acctSave.Unlock()
		return ApproveResult{}, errors.New("challenge_burned")
	}
	if nowMs >= p.QRExpiresAt {
		b.mu.Unlock()
		d.acctSave.Unlock()
		return ApproveResult{}, errors.New("qr_challenge_expired")
	}
	if p.AcctGen != d.acctGen {
		b.mu.Unlock()
		d.acctSave.Unlock()
		return ApproveResult{}, errors.New("account_epoch_changed")
	}
	if err := samePendingBinding(v, p); err != nil {
		b.mu.Unlock()
		d.acctSave.Unlock()
		return ApproveResult{}, err
	}
	if p.MeshID != v.MeshID || (p.ApproverNodeID != "" && p.ApproverNodeID != d.nodeID) {
		b.mu.Unlock()
		d.acctSave.Unlock()
		return ApproveResult{}, errors.New("mesh_or_approver_mismatch")
	}
	if _, revoked := v.Revoked[p.SignPub]; revoked {
		b.mu.Unlock()
		d.acctSave.Unlock()
		return ApproveResult{}, errors.New("this key was revoked")
	}
	if p.Card == nil || p.Card.Verify() != nil {
		b.mu.Unlock()
		d.acctSave.Unlock()
		return ApproveResult{}, errors.New("pending card invalid")
	}

	// Constant-time verification code check: 1 wrong attempt burns the challenge atomically!
	if len(verifyCode) != len(p.VerifyCode) || subtle.ConstantTimeCompare([]byte(verifyCode), []byte(p.VerifyCode)) != 1 {
		b.list[idx].QRUsed = true
		_ = b.saveLocked()
		b.mu.Unlock()
		d.acctSave.Unlock()
		return ApproveResult{}, errors.New("challenge_burned: verification_code_mismatch")
	}

	newDevSignPub, err1 := ident.DecodeKey(p.Card.C.SignPub)
	newDevNoisePub, err2 := ident.DecodeKey(p.Card.C.NoisePub)
	if err1 != nil || err2 != nil {
		b.mu.Unlock()
		d.acctSave.Unlock()
		return ApproveResult{}, errors.New("pending card keys invalid")
	}
	hostFP := p.HostFingerprint
	if hostFP == "" {
		hostFP = p.Fingerprint
	}
	transcript, err := login.MeshJoinApproveV1(
		v.MeshID,
		boundAccountID,
		d.nodeID,
		p.RequestID,
		p.QRChallenge,
		uint64(p.QRExpiresAt),
		newDevSignPub,
		newDevNoisePub,
		hostFP,
		p.VerifyCode,
		approverPhoneID,
		pinnedSignPub,
		req.ApprovedAtMs,
	)
	if err != nil {
		b.mu.Unlock()
		d.acctSave.Unlock()
		return ApproveResult{}, fmt.Errorf("qr transcript: %w", err)
	}
	if !ed25519.Verify(ed25519.PublicKey(pinnedSignPub), transcript, sig) {
		b.mu.Unlock()
		d.acctSave.Unlock()
		return ApproveResult{}, errors.New("invalid_signature: ed25519 verification failed")
	}

	// Atomically consume the single-use QR challenge on disk before admitting.
	b.list[idx].QRUsed = true
	if err := b.saveLocked(); err != nil {
		b.list[idx].QRUsed = false
		b.mu.Unlock()
		d.acctSave.Unlock()
		return ApproveResult{}, err
	}
	b.mu.Unlock()

	if beforeAccountAdmit != nil {
		beforeAccountAdmit()
	}

	m, err := mesh.AdmitAccount(d.id, d.mesh(), p.Card, mesh.Claim{
		SignPub:  p.SignPub,
		NoisePub: p.Card.C.NoisePub,
		Email:    p.Email,
		Hash:     p.Assertion,
	}, now, func(curV *mesh.View) error {
		if d.isAccountDeleting() {
			return errors.New("account deletion is in progress")
		}
		if err := samePendingBinding(curV, p); err != nil {
			return err
		}
		if _, gone := curV.Revoked[p.SignPub]; gone {
			return errors.New("this key was revoked")
		}
		return nil
	})
	if err != nil {
		d.acctSave.Unlock()
		if errors.Is(err, mesh.ErrNotMember) {
			return ApproveResult{}, errors.New("this machine is not a member of the mesh, so its approval would not count")
		}
		return ApproveResult{}, err
	}
	if err := d.pending.remove(p, false, now); err != nil {
		d.acctSave.Unlock()
		return ApproveResult{}, err
	}
	d.acctSave.Unlock()

	d.viewChanged()
	return ApproveResult{Member: m.Member, Results: d.pushAll(ctx)}, nil
}

// AccountJoinQRRefresh asks Machine A over E2EE KindAccount to rotate this machine's short-lived
// Scenario 1 QR challenge and updates AccountMeshJoinStatus while in pending_approval.
func (d *Daemon) AccountJoinQRRefresh(ctx context.Context) (*AccountMeshJoinStatus, error) {
	if d.isAccountDeleting() {
		return nil, login.ErrAccountDeleting
	}
	d.acctJoinMu.Lock()
	gen := d.acctJoin.gen
	st := d.acctJoin.status.clone()
	var target *login.OfferedMember
	if d.acctJoin.queuedMember != nil {
		cp := *d.acctJoin.queuedMember
		target = &cp
	}
	ent := string(d.acctJoin.queuedEnt)
	d.acctJoinMu.Unlock()

	if st == nil || st.State != "pending_approval" || target == nil {
		return nil, errors.New("no pending account join request to refresh QR for")
	}
	noise, err := ident.DecodeKey(target.NoisePub)
	if err != nil || !ident.ValidNodeID(target.NodeID) {
		return nil, errors.New("invalid approver member keys")
	}
	relays := d.accountJoinRelays()
	if len(relays) == 0 {
		return nil, errors.New("no relays configured to reach your account fleet")
	}
	dialCtx := d.accountJoinRelayContext(ctx, ent)
	sec, err := OpenAny(dialCtx, relays, target.NodeID, func(conn relay.Conn) (*session.Secure, error) {
		return session.Initiate(dialCtx, conn, session.KindAccount, target.NodeID, noise, d.id, nil, session.Payload{V: 1, Stream: "account", Name: d.nodeName()})
	})
	if err != nil {
		return nil, err
	}
	defer sec.Close(wire.CodeNormal)

	out, err := mesh.RefreshAccountQR(ctx, sec)
	if err != nil {
		return nil, err
	}
	pubHash, err := login.DevicePubKeyHash(d.id.SignPub, d.id.NoisePub)
	if err != nil {
		return nil, err
	}

	d.acctJoinMu.Lock()
	defer d.acctJoinMu.Unlock()
	if d.acctJoin.gen != gen || d.acctJoin.status == nil || d.acctJoin.status.State != "pending_approval" {
		return nil, errors.New("account join state changed while refreshing QR")
	}
	d.acctJoin.status.QRRequestID = out.QRRequestID
	d.acctJoin.status.QRChallenge = out.QRChallenge
	d.acctJoin.status.QRExpiresAt = out.QRExpiresAt
	d.acctJoin.status.QRApproverNodeID = out.QRApproverNodeID
	d.acctJoin.status.QRPubKeyHash = pubHash
	d.acctJoin.status.QRVerifyCode = out.QRVerifyCode
	return d.acctJoin.status.clone(), nil
}
