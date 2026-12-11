package daemon

import (
	"bufio"
	"context"
	"crypto/ed25519"
	"crypto/rand"
	"encoding/json"
	"net"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/login"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
	"github.com/goat-si/goat/apps/pen/internal/state"
)

func entryWithSignPub(id, noisePub, signPub string) string {
	return `{"id":"` + id + `","noisePub":"` + noisePub + `","signPub":"` + signPub + `"}`
}

func setServiceClientsWithSignPub(t *testing.T, h *holder, gen int, phoneID string, phoneIdent *ident.Identity, includeSignPub bool) {
	t.Helper()
	noiseB64 := ident.B64.EncodeToString(phoneIdent.NoisePub)
	var item string
	if includeSignPub {
		item = entryWithSignPub(phoneID, noiseB64, ident.B64.EncodeToString(phoneIdent.SignPub))
	} else {
		item = entry(phoneID, noiseB64)
	}
	line := listOp(gen, item)
	if _, err := h.c.Write([]byte(line + "\n")); err != nil {
		t.Fatal(err)
	}
	m, ok := h.next(t)
	if !ok || m["t"] != "clients" {
		t.Fatalf("service.clients answered %v (%v)", m, ok)
	}
}

func signMeshJoinApprove(
	t *testing.T,
	priv ed25519.PrivateKey,
	meshID, accountID, approverNodeID, requestID, joinChallenge string,
	qrExpiresAtMs uint64,
	newDev *ident.Identity,
	hostFingerprint, verifyCode, approverPhoneID string,
	approvedAtMs uint64,
) string {
	t.Helper()
	pub := priv.Public().(ed25519.PublicKey)
	tr, err := login.MeshJoinApproveV1(
		meshID,
		accountID,
		approverNodeID,
		requestID,
		joinChallenge,
		qrExpiresAtMs,
		newDev.SignPub,
		newDev.NoisePub,
		hostFingerprint,
		verifyCode,
		approverPhoneID,
		pub,
		approvedAtMs,
	)
	if err != nil {
		t.Fatalf("MeshJoinApproveV1: %v", err)
	}
	return strictB64.EncodeToString(ed25519.Sign(priv, tr))
}

func TestServiceClientsSignPubPinValidation(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a := founder(t, ctx, rs, "a", nil)
	joiner(t, ctx, rs, a.invite(t, time.Minute), "b")
	bm := memberNamed(t, a, "b")

	k1, k2 := fresh(t), fresh(t)
	s1 := fresh(t)
	selfSign := ident.B64.EncodeToString(a.id.SignPub)

	cl := "service.clients"
	answersAre(t, opsOnce(t, a, "goat2",
		// Invalid signPub forms must be refused.
		listOp(1, entryWithSignPub(clientID(0), k1, flipKey(s1))),
		listOp(1, entryWithSignPub(clientID(0), k1, s1+"=")),
		listOp(1, entryWithSignPub(clientID(0), k1, selfSign)),
		listOp(1, entryWithSignPub(clientID(0), k1, bm.SignPub)),
		listOp(1, entryWithSignPub(clientID(0), k1, s1), entryWithSignPub(clientID(1), k2, s1)),
		listOp(1, `{"id":"`+clientID(0)+`","noisePub":"`+k1+`","signPub":"`+s1+`","extra":1}`),
		// Valid entry with pinned signPub and mixed entry without signPub must succeed.
		listOp(1, entryWithSignPub(clientID(0), k1, s1), entry(clientID(1), k2)),
	),
		refusedAnswer(cl, "gen", 1.0),
		refusedAnswer(cl, "gen", 1.0),
		refusedAnswer(cl, "gen", 1.0),
		refusedAnswer(cl, "gen", 1.0),
		refusedAnswer(cl, "gen", 1.0),
		refusedAnswer(cl, "gen", 1.0),
		clientsAnswer(1),
	)

	// Verify reg.clientsByID holds the authoritative pinned signPub.
	h := register(t, a, "goat2", 1, newKey(t))
	p := phone(t)
	pid := clientID(5)
	setServiceClientsWithSignPub(t, h, 1, pid, p, true)
	got, ok := a.d.svc.lookupClientByID(pid)
	if !ok || got.ID != pid || got.NoisePub != ident.B64.EncodeToString(p.NoisePub) ||
		got.SignPub != ident.B64.EncodeToString(p.SignPub) {
		t.Fatalf("lookupClientByID = %+v (%v), want pinned signPub", got, ok)
	}
}

func TestQRMeshJoinFullFlowInspectRefreshAndApprove(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()

	f := loginFake(t)
	f.Interval = 1
	acct := login.Account{
		AccountID: "acct_qr_flow_01",
		Sub:       "google-sub-qr-flow-01",
		Email:     "qr@trygoat.ai",
		Provider:  login.ProviderGoogle,
	}
	f.AutoApprove = &acct

	a := founder(t, ctx, rs, "machine-a", nil)
	// Give Machine B its own isolated <data_dir> parent so writing <data_dir>/mesh/phones.json
	// never touches /tmp/mesh/phones.json for sibling tests.
	bDataDir, err := os.MkdirTemp(tmpRoot(), "pqr")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { os.RemoveAll(bDataDir) })
	bSt, err := state.OpenDir(filepath.Join(bDataDir, "pen"))
	if err != nil {
		t.Fatal(err)
	}
	bID := identity(t, bSt, rs.URL, "machine-b")
	if _, err := mesh.Found(bSt, bID, "machine-b", 1); err != nil {
		t.Fatal(err)
	}
	b := startWith(t, ctx, rs, bSt, func(o *Options) {
		o.AccountJoinRetry = 40 * time.Millisecond
		o.AccountJoinInitialWait = 3 * time.Second
	})

	if _, err := a.d.AccountLoginComplete(ctx, login.ProviderGoogle, f.URL); err != nil {
		t.Fatalf("machine A login: %v", err)
	}
	meshA := a.ls(t).MeshID

	// Register goat2 service on Machine A with a trusted phone holding a pinned signPub.
	h := register(t, a, "goat2", 1, newKey(t))
	trustedPhone := phone(t)
	phoneID := clientID(1)
	setServiceClientsWithSignPub(t, h, 1, phoneID, trustedPhone, true)

	// Machine B signs into the same account -> queued on locked Machine A with QR challenge.
	resB, err := b.d.AccountLoginComplete(ctx, login.ProviderGoogle, f.URL)
	if err != nil {
		t.Fatalf("machine B login: %v", err)
	}
	if resB.MeshJoin == nil || resB.MeshJoin.State != "pending_approval" {
		t.Fatalf("machine B meshJoin = %+v, want pending_approval", resB.MeshJoin)
	}
	mj := resB.MeshJoin
	wantPubHash, _ := login.DevicePubKeyHash(b.id.SignPub, b.id.NoisePub)
	if mj.QRRequestID == "" || mj.QRChallenge == "" || mj.QRExpiresAt == 0 ||
		mj.QRApproverNodeID != a.d.NodeID() || mj.QRPubKeyHash != wantPubHash || len(mj.QRVerifyCode) != 7 {
		t.Fatalf("missing/malformed QR fields on Machine B pending_approval: %+v", mj)
	}

	// Verify account.qr.inspect returns Quishing metadata and NEVER leaks verifyCode, card, or assertion.
	c, err := net.Dial("unix", SocketPath(a.st))
	if err != nil {
		t.Fatal(err)
	}
	reqBytes, _ := json.Marshal(Request{
		Op:                  "account.qr.inspect",
		RequestID:           mj.QRRequestID,
		JoinChallenge:       mj.QRChallenge,
		NewDevicePubKeyHash: mj.QRPubKeyHash,
	})
	if _, err := c.Write(append(reqBytes, '\n')); err != nil {
		t.Fatal(err)
	}
	rawInspect, err := bufio.NewReader(c).ReadString('\n')
	c.Close()
	if err != nil {
		t.Fatal(err)
	}
	for _, forbidden := range []string{`"verifyCode"`, mj.QRVerifyCode, `"card"`, `"assertion"`, `"signPub"`} {
		if strings.Contains(rawInspect, forbidden) {
			t.Fatalf("account.qr.inspect leaked forbidden content %q in %s", forbidden, rawInspect)
		}
	}
	var insp AccountQRInspectResult
	if err := json.Unmarshal([]byte(rawInspect), &insp); err != nil {
		t.Fatalf("unmarshal inspect: %v (%s)", err, rawInspect)
	}
	if insp.RequestID != mj.QRRequestID || insp.DeviceName != "machine-b" || insp.Email != acct.Email ||
		insp.MeshID != meshA || insp.ApproverNodeID != a.d.NodeID() || insp.NewDevicePubKeyHash != wantPubHash {
		t.Fatalf("unexpected inspect result: %+v", insp)
	}

	// Machine B refreshes its short-lived QR challenge over E2EE KindAccount via account.join.qr.refresh.
	var refreshed AccountMeshJoinStatus
	if err := Call(b.st, Request{Op: "account.join.qr.refresh"}, &refreshed); err != nil {
		t.Fatalf("account.join.qr.refresh: %v", err)
	}
	if refreshed.QRRequestID == mj.QRRequestID || refreshed.QRChallenge == mj.QRChallenge {
		t.Fatalf("expected refreshed QR challenge to rotate: old=%+v new=%+v", mj, refreshed)
	}

	// Old requestId must fail inspect now.
	var oldInsp AccountQRInspectResult
	if err := Call(a.st, Request{
		Op:                  "account.qr.inspect",
		RequestID:           mj.QRRequestID,
		JoinChallenge:       mj.QRChallenge,
		NewDevicePubKeyHash: mj.QRPubKeyHash,
	}, &oldInsp); err == nil {
		t.Fatal("expected old QR requestId to fail inspect after refresh")
	}

	// New requestId succeeds inspect.
	var newInsp AccountQRInspectResult
	if err := Call(a.st, Request{
		Op:                  "account.qr.inspect",
		RequestID:           refreshed.QRRequestID,
		JoinChallenge:       refreshed.QRChallenge,
		NewDevicePubKeyHash: refreshed.QRPubKeyHash,
	}, &newInsp); err != nil {
		t.Fatalf("new inspect failed: %v", err)
	}

	// Trusted phone signs MeshJoinApproveV1 and approves via account.qr.approve.
	approvedAtMs := uint64(time.Now().UnixMilli())
	sig := signMeshJoinApprove(
		t,
		trustedPhone.SignPriv,
		meshA,
		acct.AccountID,
		a.d.NodeID(),
		refreshed.QRRequestID,
		refreshed.QRChallenge,
		uint64(refreshed.QRExpiresAt),
		b.id,
		newInsp.HostFingerprint,
		refreshed.QRVerifyCode,
		phoneID,
		approvedAtMs,
	)
	var approveRes ApproveResult
	if err := Call(a.st, Request{
		Op:              "account.qr.approve",
		RequestID:       refreshed.QRRequestID,
		JoinChallenge:   refreshed.QRChallenge,
		VerifyCode:      refreshed.QRVerifyCode,
		ApproverPhoneID: phoneID,
		ApprovedAtMs:    approvedAtMs,
		Signature:       sig,
	}, &approveRes); err != nil {
		t.Fatalf("account.qr.approve failed: %v", err)
	}
	if approveRes.Member.NodeID != b.d.NodeID() || approveRes.Member.Via != mesh.ViaGoogle {
		t.Fatalf("approved member = %+v, want machine-b with ViaGoogle", approveRes.Member)
	}

	// Machine B automatically syncs and permanently joins Machine A's mesh.
	waitUntil(t, 5*time.Second, "machine B joins mesh A after QR approval", func() bool {
		return b.ls(t).MeshID == meshA && b.d.AccountStatus().SignedIn
	})
	if len(b.ls(t).Members) != 2 {
		t.Fatalf("machine B members = %d, want 2", len(b.ls(t).Members))
	}

	// Replaying the consumed approval must fail closed.
	if err := Call(a.st, Request{
		Op:              "account.qr.approve",
		RequestID:       refreshed.QRRequestID,
		JoinChallenge:   refreshed.QRChallenge,
		VerifyCode:      refreshed.QRVerifyCode,
		ApproverPhoneID: phoneID,
		ApprovedAtMs:    approvedAtMs,
		Signature:       sig,
	}, &approveRes); err == nil {
		t.Fatal("replayed account.qr.approve unexpectedly succeeded")
	}
}

func TestQRMeshJoinSecurityNegativeCases(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()

	clk := &clock{}
	clk.ms.Store(time.Now().UnixMilli())
	f := loginFake(t)
	f.Interval = 1
	f.SetNow(clk.now)
	acct := login.Account{
		AccountID: "acct_qr_neg_01",
		Sub:       "google-sub-qr-neg-01",
		Email:     "neg@trygoat.ai",
		Provider:  login.ProviderGoogle,
	}
	f.AutoApprove = &acct

	a := founder(t, ctx, rs, "machine-a", clk)
	b := founderWith(t, ctx, rs, "machine-b", func(o *Options) {
		o.Now = clk.now
		o.AccountJoinRetry = 200 * time.Millisecond
		o.AccountJoinInitialWait = 3 * time.Second
	})

	if _, err := a.d.AccountLoginComplete(ctx, login.ProviderGoogle, f.URL); err != nil {
		t.Fatalf("machine A login: %v", err)
	}
	meshA := a.ls(t).MeshID

	h := register(t, a, "goat2", 1, newKey(t))
	trustedPhone := phone(t)
	unpinnedPhone := phone(t)
	trustedPhoneID := clientID(1)
	unpinnedPhoneID := clientID(2)
	setClientsRaw := listOp(1,
		entryWithSignPub(trustedPhoneID, ident.B64.EncodeToString(trustedPhone.NoisePub), ident.B64.EncodeToString(trustedPhone.SignPub)),
		entry(unpinnedPhoneID, ident.B64.EncodeToString(unpinnedPhone.NoisePub)),
	)
	if _, err := h.c.Write([]byte(setClientsRaw + "\n")); err != nil {
		t.Fatal(err)
	}
	if m, ok := h.next(t); !ok || m["t"] != "clients" {
		t.Fatalf("set clients: %v (%v)", m, ok)
	}

	resB, err := b.d.AccountLoginComplete(ctx, login.ProviderGoogle, f.URL)
	if err != nil {
		t.Fatalf("machine B login: %v", err)
	}
	mj := resB.MeshJoin
	if mj == nil || mj.State != "pending_approval" {
		t.Fatalf("want pending_approval, got %+v", mj)
	}
	hostFP := ident.Fingerprint(b.id.NoisePub)
	nowMs := uint64(clk.ms.Load())

	// 1. Substituted signer (rogue key signs while naming trustedPhoneID) -> refused.
	_, roguePriv, _ := ed25519.GenerateKey(rand.Reader)
	rogueSig := signMeshJoinApprove(t, roguePriv, meshA, acct.AccountID, a.d.NodeID(),
		mj.QRRequestID, mj.QRChallenge, uint64(mj.QRExpiresAt), b.id, hostFP, mj.QRVerifyCode, trustedPhoneID, nowMs)
	var out ApproveResult
	if err := Call(a.st, Request{
		Op: "account.qr.approve", RequestID: mj.QRRequestID, JoinChallenge: mj.QRChallenge,
		VerifyCode: mj.QRVerifyCode, ApproverPhoneID: trustedPhoneID, ApprovedAtMs: nowMs, Signature: rogueSig,
	}, &out); err == nil || !strings.Contains(err.Error(), "invalid_signature") {
		t.Fatalf("substituted signer err=%v, want invalid_signature", err)
	}

	// 2. Listed phone WITHOUT pinned signPub -> refused.
	unpinnedSig := signMeshJoinApprove(t, unpinnedPhone.SignPriv, meshA, acct.AccountID, a.d.NodeID(),
		mj.QRRequestID, mj.QRChallenge, uint64(mj.QRExpiresAt), b.id, hostFP, mj.QRVerifyCode, unpinnedPhoneID, nowMs)
	if err := Call(a.st, Request{
		Op: "account.qr.approve", RequestID: mj.QRRequestID, JoinChallenge: mj.QRChallenge,
		VerifyCode: mj.QRVerifyCode, ApproverPhoneID: unpinnedPhoneID, ApprovedAtMs: nowMs, Signature: unpinnedSig,
	}, &out); err == nil || !strings.Contains(err.Error(), "sign_key_not_bound") {
		t.Fatalf("unpinned phone err=%v, want approver_phone_sign_key_not_bound", err)
	}

	// 3. Timestamp skew (> 60s) -> refused.
	skewMs := nowMs + 120_000
	skewSig := signMeshJoinApprove(t, trustedPhone.SignPriv, meshA, acct.AccountID, a.d.NodeID(),
		mj.QRRequestID, mj.QRChallenge, uint64(mj.QRExpiresAt), b.id, hostFP, mj.QRVerifyCode, trustedPhoneID, skewMs)
	if err := Call(a.st, Request{
		Op: "account.qr.approve", RequestID: mj.QRRequestID, JoinChallenge: mj.QRChallenge,
		VerifyCode: mj.QRVerifyCode, ApproverPhoneID: trustedPhoneID, ApprovedAtMs: skewMs, Signature: skewSig,
	}, &out); err == nil || !strings.Contains(err.Error(), "timestamp_skew") {
		t.Fatalf("skewed timestamp err=%v, want timestamp_skew", err)
	}

	// 4. 1-strike verifyCode burn: wrong verifyCode immediately burns challenge; retrying with RIGHT code still fails!
	wrongCode := "000 000"
	if mj.QRVerifyCode == wrongCode {
		wrongCode = "000 001"
	}
	wrongSig := signMeshJoinApprove(t, trustedPhone.SignPriv, meshA, acct.AccountID, a.d.NodeID(),
		mj.QRRequestID, mj.QRChallenge, uint64(mj.QRExpiresAt), b.id, hostFP, wrongCode, trustedPhoneID, nowMs)
	if err := Call(a.st, Request{
		Op: "account.qr.approve", RequestID: mj.QRRequestID, JoinChallenge: mj.QRChallenge,
		VerifyCode: wrongCode, ApproverPhoneID: trustedPhoneID, ApprovedAtMs: nowMs, Signature: wrongSig,
	}, &out); err == nil || !strings.Contains(err.Error(), "challenge_burned") || !strings.Contains(err.Error(), "verification_code_mismatch") {
		t.Fatalf("wrong verifyCode err=%v, want challenge_burned + verification_code_mismatch", err)
	}
	goodSig := signMeshJoinApprove(t, trustedPhone.SignPriv, meshA, acct.AccountID, a.d.NodeID(),
		mj.QRRequestID, mj.QRChallenge, uint64(mj.QRExpiresAt), b.id, hostFP, mj.QRVerifyCode, trustedPhoneID, nowMs)
	if err := Call(a.st, Request{
		Op: "account.qr.approve", RequestID: mj.QRRequestID, JoinChallenge: mj.QRChallenge,
		VerifyCode: mj.QRVerifyCode, ApproverPhoneID: trustedPhoneID, ApprovedAtMs: nowMs, Signature: goodSig,
	}, &out); err == nil || !strings.Contains(err.Error(), "challenge_burned") {
		t.Fatalf("retry after burn err=%v, want challenge_burned", err)
	}

	// 5. Refresh QR 4 more times (total 5 issuances in 5m), 6th hits rate limit!
	var latest AccountMeshJoinStatus
	for i := 2; i <= 5; i++ {
		if err := Call(b.st, Request{Op: "account.join.qr.refresh"}, &latest); err != nil {
			t.Fatalf("refresh #%d failed unexpectedly: %v", i, err)
		}
	}
	if err := Call(b.st, Request{Op: "account.join.qr.refresh"}, &latest); err == nil || !strings.Contains(err.Error(), "qr_rate_limited") {
		t.Fatalf("6th QR issuance err=%v, want qr_rate_limited", err)
	}

	// 6. Revoked phone in roomKeys cannot approve even while still in reg.clients.
	if _, err := a.d.AccountRoomKeyForPhone(ctx, ident.B64.EncodeToString(trustedPhone.NoisePub), time.UnixMilli(int64(nowMs-5000)).UTC().Format(time.RFC3339)); err != nil {
		t.Fatalf("mint room key: %v", err)
	}
	if _, err := a.d.RotateAccountRoomKey(ctx, map[string]int64{ident.B64.EncodeToString(trustedPhone.NoisePub): int64(nowMs)}); err != nil {
		t.Fatalf("rotate room key revoking trustedPhone: %v", err)
	}
	revSig := signMeshJoinApprove(t, trustedPhone.SignPriv, meshA, acct.AccountID, a.d.NodeID(),
		latest.QRRequestID, latest.QRChallenge, uint64(latest.QRExpiresAt), b.id, hostFP, latest.QRVerifyCode, trustedPhoneID, nowMs)
	if err := Call(a.st, Request{
		Op: "account.qr.approve", RequestID: latest.QRRequestID, JoinChallenge: latest.QRChallenge,
		VerifyCode: latest.QRVerifyCode, ApproverPhoneID: trustedPhoneID, ApprovedAtMs: nowMs, Signature: revSig,
	}, &out); err == nil || !strings.Contains(err.Error(), "approver_phone_revoked") {
		t.Fatalf("revoked phone approve err=%v, want approver_phone_revoked", err)
	}

	// 7. Advancing clock past QRExpiresAt expires the challenge for inspect and approve.
	clk.ms.Add(100_000)
	var insp AccountQRInspectResult
	if err := Call(a.st, Request{
		Op: "account.qr.inspect", RequestID: latest.QRRequestID, JoinChallenge: latest.QRChallenge,
		NewDevicePubKeyHash: latest.QRPubKeyHash,
	}, &insp); err == nil || !strings.Contains(err.Error(), "qr_challenge_expired") {
		t.Fatalf("expired inspect err=%v, want qr_challenge_expired", err)
	}
}

func TestQRMeshJoinPreservesConflictNonSolo(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()

	f := loginFake(t)
	f.Interval = 1
	acct := login.Account{
		AccountID: "acct_qr_nonsolo_01",
		Sub:       "google-sub-qr-nonsolo-01",
		Email:     "nonsolo@trygoat.ai",
		Provider:  login.ProviderGoogle,
	}
	f.AutoApprove = &acct

	a := founder(t, ctx, rs, "machine-a", nil)
	// Give Machine B its own isolated <data_dir> parent so writing <data_dir>/mesh/phones.json
	// never touches /tmp/mesh/phones.json for sibling tests.
	bDataDir, err := os.MkdirTemp(tmpRoot(), "pqr")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { os.RemoveAll(bDataDir) })
	bSt, err := state.OpenDir(filepath.Join(bDataDir, "pen"))
	if err != nil {
		t.Fatal(err)
	}
	bID := identity(t, bSt, rs.URL, "machine-b")
	if _, err := mesh.Found(bSt, bID, "machine-b", 1); err != nil {
		t.Fatal(err)
	}
	b := startWith(t, ctx, rs, bSt, func(o *Options) {
		o.AccountJoinRetry = 40 * time.Millisecond
		o.AccountJoinInitialWait = 3 * time.Second
	})
	if _, err := a.d.AccountLoginComplete(ctx, login.ProviderGoogle, f.URL); err != nil {
		t.Fatalf("machine A login: %v", err)
	}
	meshA := a.ls(t).MeshID
	meshB := b.ls(t).MeshID

	h := register(t, a, "goat2", 1, newKey(t))
	trustedPhone := phone(t)
	phoneID := clientID(1)
	setServiceClientsWithSignPub(t, h, 1, phoneID, trustedPhone, true)

	// Machine B enters pending_approval while solo.
	resB, err := b.d.AccountLoginComplete(ctx, login.ProviderGoogle, f.URL)
	if err != nil || resB.MeshJoin == nil || resB.MeshJoin.State != "pending_approval" {
		t.Fatalf("machine B login = %+v, err=%v", resB.MeshJoin, err)
	}
	mj := resB.MeshJoin

	// Before Machine A approves, a phone gets paired on Machine B (<data_dir>/mesh/phones.json).
	meshDir := filepath.Join(filepath.Dir(b.st.Dir), "mesh")
	if err := os.MkdirAll(meshDir, 0o700); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(meshDir, "phones.json"), []byte(`{"phones":[{"id":"phone-1"}]}`), 0o600); err != nil {
		t.Fatal(err)
	}

	// Machine A approves via QR; Machine B MUST detect paired_devices under admitMu and fail closed with conflict_non_solo!
	nowMs := uint64(time.Now().UnixMilli())
	sig := signMeshJoinApprove(t, trustedPhone.SignPriv, meshA, acct.AccountID, a.d.NodeID(),
		mj.QRRequestID, mj.QRChallenge, uint64(mj.QRExpiresAt), b.id, ident.Fingerprint(b.id.NoisePub), mj.QRVerifyCode, phoneID, nowMs)
	var approveRes ApproveResult
	if err := Call(a.st, Request{
		Op: "account.qr.approve", RequestID: mj.QRRequestID, JoinChallenge: mj.QRChallenge,
		VerifyCode: mj.QRVerifyCode, ApproverPhoneID: phoneID, ApprovedAtMs: nowMs, Signature: sig,
	}, &approveRes); err != nil {
		t.Fatalf("machine A qr approve: %v", err)
	}

	waitUntil(t, 5*time.Second, "machine B reports conflict_non_solo", func() bool {
		st := b.d.AccountStatus().MeshJoin
		return st != nil && st.State == "conflict_non_solo" && st.Blocker == "paired_devices"
	})
	if b.ls(t).MeshID != meshB {
		t.Fatalf("machine B overwrote its non-solo mesh: got %s, want %s", b.ls(t).MeshID, meshB)
	}
}

func TestQRMeshJoinRaceConcurrentApproveLogoutAndJoin(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()

	f := loginFake(t)
	f.Interval = 1
	acct := login.Account{
		AccountID: "acct_qr_race_01",
		Sub:       "google-sub-qr-race-01",
		Email:     "race@trygoat.ai",
		Provider:  login.ProviderGoogle,
	}
	f.AutoApprove = &acct

	a := founder(t, ctx, rs, "machine-a", nil)
	b := founderWith(t, ctx, rs, "machine-b", func(o *Options) {
		o.AccountJoinRetry = 200 * time.Millisecond
		o.AccountJoinInitialWait = 3 * time.Second
	})

	if _, err := a.d.AccountLoginComplete(ctx, login.ProviderGoogle, f.URL); err != nil {
		t.Fatalf("machine A login: %v", err)
	}
	meshA := a.ls(t).MeshID
	h := register(t, a, "goat2", 1, newKey(t))
	trustedPhone := phone(t)
	phoneID := clientID(1)
	setServiceClientsWithSignPub(t, h, 1, phoneID, trustedPhone, true)

	resB, err := b.d.AccountLoginComplete(ctx, login.ProviderGoogle, f.URL)
	if err != nil || resB.MeshJoin == nil || resB.MeshJoin.State != "pending_approval" {
		t.Fatalf("machine B login = %+v, err=%v", resB.MeshJoin, err)
	}
	mj := resB.MeshJoin
	nowMs := uint64(time.Now().UnixMilli())
	sig := signMeshJoinApprove(t, trustedPhone.SignPriv, meshA, acct.AccountID, a.d.NodeID(),
		mj.QRRequestID, mj.QRChallenge, uint64(mj.QRExpiresAt), b.id, ident.Fingerprint(b.id.NoisePub), mj.QRVerifyCode, phoneID, nowMs)

	// Concurrently race account.qr.approve (x2), account.logout, and beginOutgoingJoin under -race:
	// zero deadlock, zero race, at most one approval wins, and post-logout approvals fail closed.
	var wg sync.WaitGroup
	var approveWins int
	var winMu sync.Mutex

	start := make(chan struct{})
	for range 2 {
		wg.Add(1)
		go func() {
			defer wg.Done()
			<-start
			var out ApproveResult
			if err := Call(a.st, Request{
				Op: "account.qr.approve", RequestID: mj.QRRequestID, JoinChallenge: mj.QRChallenge,
				VerifyCode: mj.QRVerifyCode, ApproverPhoneID: phoneID, ApprovedAtMs: nowMs, Signature: sig,
			}, &out); err == nil {
				winMu.Lock()
				approveWins++
				winMu.Unlock()
			}
		}()
	}
	wg.Add(1)
	go func() {
		defer wg.Done()
		<-start
		_, _ = a.d.AccountLogoutContext(ctx)
	}()
	wg.Add(1)
	go func() {
		defer wg.Done()
		<-start
		if end, err := a.d.beginOutgoingJoin(ctx); err == nil {
			end()
		}
	}()
	close(start)
	wg.Wait()

	if approveWins > 1 {
		t.Fatalf("single-use QR approval succeeded %d times, want <= 1", approveWins)
	}
	// After logout completed, a subsequent approval attempt MUST fail closed.
	var late ApproveResult
	if err := Call(a.st, Request{
		Op: "account.qr.approve", RequestID: mj.QRRequestID, JoinChallenge: mj.QRChallenge,
		VerifyCode: mj.QRVerifyCode, ApproverPhoneID: phoneID, ApprovedAtMs: nowMs, Signature: sig,
	}, &late); err == nil {
		t.Fatal("late account.qr.approve after logout succeeded unexpectedly")
	}
}
