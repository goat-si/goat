package daemon

import (
	"bufio"
	"context"
	"crypto/ed25519"
	"crypto/rand"
	"encoding/base64"
	"encoding/json"
	"net"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/login"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relayserver"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
	"github.com/goat-si/goat/apps/pen/internal/state"
)

func founderWith(t *testing.T, ctx context.Context, rs *relaytest.Server, name string, set func(*Options)) *node {
	t.Helper()
	st := shortDir(t)
	id := identity(t, st, rs.URL, name)
	if _, err := mesh.Found(st, id, name, 1); err != nil {
		t.Fatal(err)
	}
	return startWith(t, ctx, rs, st, set)
}

func waitUntil(t *testing.T, timeout time.Duration, desc string, cond func() bool) {
	t.Helper()
	deadline := time.Now().Add(timeout)
	tick := time.NewTicker(25 * time.Millisecond)
	defer tick.Stop()
	for {
		if cond() {
			return
		}
		if !time.Now().Before(deadline) {
			t.Fatalf("timed out waiting for %s", desc)
		}
		<-tick.C
	}
}

// waitForPendingApproval returns the pending_approval status once the joiner has queued its
// request on an online member. On a loaded runner (or if an existing member is still reconnecting
// its relay link), AccountLoginComplete may return waiting_for_online_member after
// AccountJoinInitialWait while the background worker retries every AccountJoinRetry (#6645).
func waitForPendingApproval(
	t *testing.T,
	d *Daemon,
	initial *AccountMeshJoinStatus,
	timeout time.Duration,
	label string,
) *AccountMeshJoinStatus {
	t.Helper()
	if initial != nil && initial.State == "pending_approval" && initial.RequestID != "" {
		return initial
	}
	if initial == nil || initial.State != "waiting_for_online_member" {
		t.Fatalf("%s meshJoin = %+v, want pending_approval (or waiting_for_online_member while retrying)", label, initial)
	}
	var pending *AccountMeshJoinStatus
	waitUntil(t, timeout, label+" reaching pending_approval", func() bool {
		mj := d.AccountStatus().MeshJoin
		if mj == nil {
			return false
		}
		if mj.State == "pending_approval" && mj.RequestID != "" {
			pending = mj
			return true
		}
		if mj.State != "waiting_for_online_member" && mj.State != "joining" {
			t.Fatalf("%s meshJoin reached unexpected state %+v, want pending_approval", label, mj)
		}
		return false
	})
	return pending
}

func TestFinalizeJoinedAccountKeepsOnboardingTokenUntilRefresh(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	st := shortDir(t)
	id := identity(t, st, rs.URL, "joiner")
	if _, err := mesh.Found(st, id, "joiner", 1); err != nil {
		t.Fatal(err)
	}
	a := startDaemonNoWait(t, ctx, Options{Store: st, MDNSDisabled: true, ZeroRelayAnonymous: true})
	f := loginFake(t)
	pre := "header." + base64.RawURLEncoding.EncodeToString([]byte(`{"relayAllowed":false}`)) + ".sig"
	post := "header." + base64.RawURLEncoding.EncodeToString([]byte(`{"relayAllowed":true}`)) + ".sig"
	tok := &login.Token{Account: login.Account{AccountID: testSub}, Assertion: &login.Assertion{}, Entitlement: pre}
	if err := a.d.finalizeJoinedAccount(ctx, 0, login.New(f.URL), tok, login.ProviderGoogle, f.URL, a.d.mesh()); err != nil {
		t.Fatal(err)
	}
	if got := a.d.entitlementToken(); got != pre {
		t.Fatal("finalize dropped onboarding token")
	}
	if a.d.allowRelayUplinks() {
		t.Fatal("onboarding token allowed uplinks")
	}
	a.d.upMu.Lock()
	count := len(a.d.slots)
	a.d.upMu.Unlock()
	if count != 0 {
		t.Fatalf("onboarding token left %d uplinks", count)
	}
	a.d.SetEntitlementToken(post)
	if !a.d.allowRelayUplinks() {
		t.Fatal("allowed token did not permit uplinks")
	}
	a.d.upMu.Lock()
	count = len(a.d.slots)
	a.d.upMu.Unlock()
	if count == 0 {
		t.Fatal("allowed token did not open uplink slots")
	}
}

func TestDaemonAccountLoginAutoJoinUnlockedMesh(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()

	rs := relaytest.New()
	defer rs.Close()

	f := loginFake(t)
	f.Interval = 1
	acct := login.Account{
		AccountID: "acct_autojoin_01",
		Sub:       "google-sub-autojoin-01",
		Email:     "owner@trygoat.ai",
		Provider:  login.ProviderGoogle,
	}
	f.AutoApprove = &acct

	a := founder(t, ctx, rs, "machine-a", nil)
	b := founder(t, ctx, rs, "machine-b", nil)

	// Machine A signs in first: binds its mesh and registers with the login service.
	resA, err := a.d.AccountLoginComplete(ctx, login.ProviderGoogle, f.URL)
	if err != nil {
		t.Fatalf("machine A login failed: %v", err)
	}
	if !resA.Account.SignedIn {
		t.Fatalf("machine A expected signedIn=true, got %+v", resA.Account)
	}
	meshA := a.ls(t).MeshID
	if meshA == b.ls(t).MeshID {
		t.Fatalf("expected distinct initial solo meshes, both %s", meshA)
	}

	// Explicitly unlock Machine A's mesh so Machine B auto-joins without approval.
	unlockMesh(t, a)

	// Machine B signs into the SAME Google account -> MUST automatically join Machine A's mesh.
	resB, err := b.d.AccountLoginComplete(ctx, login.ProviderGoogle, f.URL)
	if err != nil {
		t.Fatalf("machine B login failed: %v", err)
	}
	if resB.MeshJoin == nil || resB.MeshJoin.State != "joined" {
		t.Fatalf("machine B meshJoin = %+v, want state=joined", resB.MeshJoin)
	}
	if got := b.ls(t).MeshID; got != meshA {
		t.Fatalf("machine B meshId = %s, want %s (auto-joined machine A)", got, meshA)
	}
	if len(b.ls(t).Members) != 2 {
		t.Fatalf("machine B members = %d, want 2", len(b.ls(t).Members))
	}
	if !resB.Account.SignedIn {
		t.Fatalf("machine B expected signedIn=true after join, got %+v", resB.Account)
	}
}

func TestDaemonAccountLoginLockedMeshQueuesWatchesApprovesAndJoins(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()

	rs := relaytest.New()
	defer rs.Close()

	f := loginFake(t)
	f.Interval = 1
	acct := login.Account{
		AccountID: "acct_locked_01",
		Sub:       "google-sub-locked-01",
		Email:     "locked@trygoat.ai",
		Provider:  login.ProviderGoogle,
	}
	f.AutoApprove = &acct

	a := founder(t, ctx, rs, "machine-a", nil)
	b := founderWith(t, ctx, rs, "machine-b", func(o *Options) {
		o.AccountJoinRetry = 50 * time.Millisecond
		o.AccountJoinInitialWait = 3 * time.Second
	})

	// Machine A signs in and stays LOCKED (Pen 2 default).
	if _, err := a.d.AccountLoginComplete(ctx, login.ProviderGoogle, f.URL); err != nil {
		t.Fatalf("machine A login failed: %v", err)
	}
	meshA := a.ls(t).MeshID
	if !a.ls(t).Locked {
		t.Fatal("expected newly founded mesh A to start locked by default")
	}

	// Open a live pending.watch connection on Machine A.
	watchConn, err := net.Dial("unix", SocketPath(a.st))
	if err != nil {
		t.Fatalf("dial machine A control socket: %v", err)
	}
	defer watchConn.Close()
	if _, err := watchConn.Write([]byte(`{"op":"pending.watch"}` + "\n")); err != nil {
		t.Fatalf("write pending.watch: %v", err)
	}
	watchReader := bufio.NewReader(watchConn)
	_ = watchConn.SetReadDeadline(time.Now().Add(5 * time.Second))
	firstLine, err := watchReader.ReadString('\n')
	if err != nil {
		t.Fatalf("read initial pending.watch line: %v", err)
	}
	if !strings.Contains(firstLine, `"t":"account-pending"`) || !strings.Contains(firstLine, `"requests":[]`) {
		t.Fatalf("unexpected initial pending.watch line: %s", firstLine)
	}

	// Machine B signs into the same account -> queued cleanly, SignedIn stays false until approved.
	resB, err := b.d.AccountLoginComplete(ctx, login.ProviderGoogle, f.URL)
	if err != nil {
		t.Fatalf("machine B login failed: %v", err)
	}
	pendingB := waitForPendingApproval(t, b.d, resB.MeshJoin, 10*time.Second, "machine B")
	if b.d.AccountStatus().SignedIn {
		t.Fatal("machine B must NOT report SignedIn=true while pending_approval (P0 #2)")
	}
	if pendingB.QueuedBy != "machine-a" {
		t.Fatalf("queuedBy = %q, want machine-a", pendingB.QueuedBy)
	}
	wantFP := ident.Fingerprint(b.id.NoisePub)
	if pendingB.Fingerprint != wantFP {
		t.Fatalf("fingerprint = %q, want %q", pendingB.Fingerprint, wantFP)
	}

	// Machine A's watcher MUST receive the sanitized pending request immediately (T5: no Card/assertion leak).
	_ = watchConn.SetReadDeadline(time.Now().Add(5 * time.Second))
	queuedLine, err := watchReader.ReadString('\n')
	if err != nil {
		t.Fatalf("read queued pending.watch line: %v", err)
	}
	for _, forbidden := range []string{`"card"`, `"sig"`, `"assertion"`, `"signPub"`, `"eyJ"`} {
		if strings.Contains(queuedLine, forbidden) {
			t.Fatalf("pending.watch leaked forbidden field %s in %s", forbidden, queuedLine)
		}
	}
	var watchPayload struct {
		T        string        `json:"t"`
		Requests []PendingView `json:"requests"`
	}
	if err := json.Unmarshal([]byte(queuedLine), &watchPayload); err != nil {
		t.Fatalf("unmarshal pending.watch: %v", err)
	}
	if len(watchPayload.Requests) != 1 || watchPayload.Requests[0].Name != "machine-b" ||
		watchPayload.Requests[0].Fingerprint != wantFP || watchPayload.Requests[0].Email != "locked@trygoat.ai" {
		t.Fatalf("unexpected pending.watch payload: %+v", watchPayload)
	}

	// Machine A approves via control op "account.approve" using the short ID.
	var approveRes ApproveResult
	if err := Call(a.st, Request{Op: "account.approve", Subject: watchPayload.Requests[0].ID}, &approveRes); err != nil {
		t.Fatalf("machine A approve failed: %v", err)
	}

	// Watcher receives empty list after approval.
	_ = watchConn.SetReadDeadline(time.Now().Add(5 * time.Second))
	clearedLine, err := watchReader.ReadString('\n')
	if err != nil {
		t.Fatalf("read cleared pending.watch line: %v", err)
	}
	if !strings.Contains(clearedLine, `"requests":[]`) {
		t.Fatalf("expected empty pending.watch after approve, got %s", clearedLine)
	}

	// Machine B's background worker automatically completes SyncApproved -> FinishJoin -> replaceMesh -> SignedIn.
	waitUntil(t, 10*time.Second, "machine B to join mesh A after approval", func() bool {
		st := b.d.AccountStatus()
		return st.SignedIn && st.MeshJoin != nil && st.MeshJoin.State == "joined" && b.ls(t).MeshID == meshA
	})
	// #5551: the joined status still names the member that queued and admitted this machine (its name and its Pen
	// node id), so the app's Ready step can offer a thread on it; the finished request's QR secrets are not kept.
	if joined := b.d.AccountStatus().MeshJoin; joined.QueuedBy != "machine-a" ||
		joined.QRApproverNodeID == "" || joined.QRApproverNodeID != resB.MeshJoin.QRApproverNodeID {
		t.Fatalf("joined meshJoin = %+v, want queuedBy machine-a and qrApproverNodeId %q", joined, resB.MeshJoin.QRApproverNodeID)
	} else if joined.QRChallenge != "" || joined.QRVerifyCode != "" || joined.QRRequestID != "" || joined.RequestID != "" {
		t.Fatalf("joined meshJoin kept the request's QR fields: %+v", joined)
	}
	if len(b.ls(t).Members) != 2 {
		t.Fatalf("machine B members = %d, want 2", len(b.ls(t).Members))
	}
	if len(a.ls(t).Members) != 2 {
		t.Fatalf("machine A members = %d, want 2", len(a.ls(t).Members))
	}
}

func TestDaemonAccountLoginDeniedBlocksFor24hAndBlocksClientAssertion(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()

	rs := relaytest.New()
	defer rs.Close()

	f := loginFake(t)
	f.Interval = 1
	acct := login.Account{
		AccountID: "acct_deny_01",
		Sub:       "google-sub-deny-01",
		Email:     "deny@trygoat.ai",
		Provider:  login.ProviderGoogle,
	}
	f.AutoApprove = &acct

	a := founder(t, ctx, rs, "machine-a", nil)
	b := founderWith(t, ctx, rs, "machine-b", func(o *Options) {
		o.AccountJoinRetry = 50 * time.Millisecond
		o.AccountJoinInitialWait = 3 * time.Second
	})

	if _, err := a.d.AccountLoginComplete(ctx, login.ProviderGoogle, f.URL); err != nil {
		t.Fatalf("machine A login failed: %v", err)
	}
	origMeshB := b.ls(t).MeshID

	resB, err := b.d.AccountLoginComplete(ctx, login.ProviderGoogle, f.URL)
	if err != nil {
		t.Fatalf("machine B first login failed: %v", err)
	}
	pendingB := waitForPendingApproval(t, b.d, resB.MeshJoin, 10*time.Second, "machine B first login")

	// Machine A denies Machine B (24h cooldown).
	var denyRes map[string]any
	if err := Call(a.st, Request{Op: "account.deny", Subject: pendingB.RequestID}, &denyRes); err != nil {
		t.Fatalf("machine A deny failed: %v", err)
	}

	// T1: A denied key MUST ALSO be rejected by verifySameAccountClientAssertion.
	clientAssertion, err := login.IssueWithAccount(
		f.Signer(), f.URL, acct.Sub, acct.Email, acct.AccountID, acct.Provider,
		b.id.SignPub, b.id.NoisePub, time.Now(),
	)
	if err != nil {
		t.Fatalf("issue client assertion: %v", err)
	}
	if _, ok := a.d.verifySameAccountClientAssertion(b.id.NoisePub, clientAssertion); ok {
		t.Fatal("verifySameAccountClientAssertion must reject a 24h-denied key (T1)")
	}

	// Machine B signs in again -> MUST be refused by 24h cooldown and keep its original solo mesh unbound.
	resB2, err := b.d.AccountLoginComplete(ctx, login.ProviderGoogle, f.URL)
	if err != nil {
		t.Fatalf("machine B second login returned transport error: %v", err)
	}
	if resB2.MeshJoin == nil || resB2.MeshJoin.State != "refused" || !strings.Contains(strings.ToLower(resB2.MeshJoin.Reason), "denied") {
		t.Fatalf("machine B second login meshJoin = %+v, want refused/denied", resB2.MeshJoin)
	}
	if b.ls(t).MeshID != origMeshB || b.d.AccountStatus().SignedIn {
		t.Fatalf("machine B state corrupted after denial: mesh=%s signedIn=%v", b.ls(t).MeshID, b.d.AccountStatus().SignedIn)
	}
}

func TestDaemonAccountLoginFailClosedOnNonSoloMesh(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()

	rs := relaytest.New()
	defer rs.Close()

	f := loginFake(t)
	f.Interval = 1
	acct := login.Account{
		AccountID: "acct_nonsolo_01",
		Sub:       "google-sub-nonsolo-01",
		Email:     "nonsolo@trygoat.ai",
		Provider:  login.ProviderGoogle,
	}
	f.AutoApprove = &acct

	a := founder(t, ctx, rs, "machine-a", nil)
	if _, err := a.d.AccountLoginComplete(ctx, login.ProviderGoogle, f.URL); err != nil {
		t.Fatalf("machine A login failed: %v", err)
	}
	unlockMesh(t, a)
	meshA := a.ls(t).MeshID

	t.Run("multi_member_mesh", func(t *testing.T) {
		b := founder(t, ctx, rs, "machine-b", nil)
		_ = joiner(t, ctx, rs, b.invite(t, time.Minute), "machine-c")
		origMesh := b.ls(t).MeshID

		resB, err := b.d.AccountLoginComplete(ctx, login.ProviderGoogle, f.URL)
		if err != nil {
			t.Fatalf("login returned error: %v", err)
		}
		if resB.MeshJoin == nil || resB.MeshJoin.State != "conflict_non_solo" || resB.MeshJoin.Blocker != "multi_member_mesh" {
			t.Fatalf("meshJoin = %+v, want conflict_non_solo/multi_member_mesh", resB.MeshJoin)
		}
		if b.ls(t).MeshID != origMesh || len(b.ls(t).Members) != 2 {
			t.Fatalf("multi-member mesh was modified: mesh=%s members=%d", b.ls(t).MeshID, len(b.ls(t).Members))
		}
	})

	t.Run("active_join_invite", func(t *testing.T) {
		b := founder(t, ctx, rs, "machine-b-inv", nil)
		_ = b.invite(t, time.Minute)
		origMesh := b.ls(t).MeshID

		resB, err := b.d.AccountLoginComplete(ctx, login.ProviderGoogle, f.URL)
		if err != nil {
			t.Fatalf("login returned error: %v", err)
		}
		if resB.MeshJoin == nil || resB.MeshJoin.State != "conflict_non_solo" || resB.MeshJoin.Blocker != "active_join_invite" {
			t.Fatalf("meshJoin = %+v, want conflict_non_solo/active_join_invite", resB.MeshJoin)
		}
		if b.ls(t).MeshID != origMesh || b.ls(t).MeshID == meshA {
			t.Fatalf("mesh with live invite was overwritten: %s", b.ls(t).MeshID)
		}
	})

	t.Run("host_phones_json_present", func(t *testing.T) {
		b := founder(t, ctx, rs, "machine-b-phone", nil)
		origMesh := b.ls(t).MeshID

		st, err := b.d.AccountLogin(ctx, login.ProviderGoogle, f.URL)
		if err != nil {
			t.Fatalf("account login start: %v", err)
		}
		resB, err := b.d.AccountLoginCompleteDeviceWithOptions(ctx, login.ProviderGoogle, f.URL, login.Start{
			DeviceCode:      st.DeviceCode,
			UserCode:        st.UserCode,
			VerificationURI: st.VerificationURI,
			Provider:        st.Provider,
			Interval:        st.Interval,
			ExpiresIn:       st.ExpiresIn,
		}, true)
		if err != nil {
			t.Fatalf("login complete: %v", err)
		}
		if resB.MeshJoin == nil || resB.MeshJoin.State != "conflict_non_solo" || resB.MeshJoin.Blocker != "paired_devices" {
			t.Fatalf("meshJoin = %+v, want conflict_non_solo/paired_devices", resB.MeshJoin)
		}
		if b.ls(t).MeshID != origMesh || b.ls(t).MeshID == meshA {
			t.Fatalf("mesh with host phones was overwritten: %s", b.ls(t).MeshID)
		}
	})

	t.Run("mid_wait_sibling_phones_json_blocks_replace_mesh", func(t *testing.T) {
		rootDir := shortDir(t).Dir
		penDir := filepath.Join(rootDir, "pen")
		if err := os.MkdirAll(penDir, 0o700); err != nil {
			t.Fatal(err)
		}
		penStore := &state.Store{Dir: penDir}
		id := identity(t, penStore, rs.URL, "machine-b-midwait")
		if _, err := mesh.Found(penStore, id, "machine-b-midwait", 1); err != nil {
			t.Fatal(err)
		}
		b := startWith(t, ctx, rs, penStore, func(o *Options) {
			o.AccountJoinRetry = 50 * time.Millisecond
			o.AccountJoinInitialWait = 2 * time.Second
		})
		origMesh := b.ls(t).MeshID

		if err := Call(a.st, Request{Op: "lock", On: true}, &struct{}{}); err != nil {
			t.Fatalf("lock machine A: %v", err)
		}
		t.Cleanup(func() {
			_ = Call(a.st, Request{Op: "lock", On: false}, &struct{}{})
		})
		resB, err := b.d.AccountLoginComplete(ctx, login.ProviderGoogle, f.URL)
		if err != nil {
			t.Fatalf("login complete: %v", err)
		}
		waitForPendingApproval(t, b.d, resB.MeshJoin, 10*time.Second, "mid-wait machine B")

		// Mid-wait: pair a phone on Machine B (write <data_dir>/mesh/phones.json) BEFORE approval!
		meshDir := filepath.Join(rootDir, "mesh")
		if err := os.MkdirAll(meshDir, 0o700); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(filepath.Join(meshDir, "phones.json"), []byte(`{"phones":[{"id":"ph1"}]}`), 0o600); err != nil {
			t.Fatal(err)
		}

		waitUntil(t, 5*time.Second, "mid-wait phones.json to block pending join", func() bool {
			mj := b.d.AccountStatus().MeshJoin
			return mj != nil && mj.State == "conflict_non_solo" && mj.Blocker == "paired_devices"
		})
		if b.ls(t).MeshID != origMesh || b.ls(t).MeshID == meshA {
			t.Fatalf("mesh with mid-wait phones.json was overwritten: %s", b.ls(t).MeshID)
		}
	})

	t.Run("already_account_bound", func(t *testing.T) {
		b := founder(t, ctx, rs, "machine-b-bound", nil)
		bindTo(t, b, f, f.Key())
		origMesh := b.ls(t).MeshID

		resB, err := b.d.AccountLoginComplete(ctx, login.ProviderGoogle, f.URL)
		if err != nil {
			t.Fatalf("login returned error: %v", err)
		}
		if resB.MeshJoin == nil || resB.MeshJoin.State != "conflict_non_solo" || resB.MeshJoin.Blocker != "already_account_bound" {
			t.Fatalf("meshJoin = %+v, want conflict_non_solo/already_account_bound", resB.MeshJoin)
		}
		if b.ls(t).MeshID != origMesh {
			t.Fatalf("account-bound mesh was overwritten: %s", b.ls(t).MeshID)
		}
	})
}

func TestDaemonAccountLoginOfflinePeerWaitsWithoutSplitBrainThenJoins(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()

	rs := relaytest.New()
	defer rs.Close()

	f := loginFake(t)
	f.Interval = 1
	acct := login.Account{
		AccountID: "acct_offline_01",
		Sub:       "google-sub-offline-01",
		Email:     "offline@trygoat.ai",
		Provider:  login.ProviderGoogle,
	}
	f.AutoApprove = &acct

	a := founder(t, ctx, rs, "machine-a", nil)
	if _, err := a.d.AccountLoginComplete(ctx, login.ProviderGoogle, f.URL); err != nil {
		t.Fatalf("machine A login failed: %v", err)
	}
	unlockMesh(t, a)
	meshA := a.ls(t).MeshID

	// Take Machine A completely offline (stop its daemon and restore done token for t.Cleanup).
	a.d.Stop()
	<-a.done
	a.done <- nil
	waitUntil(t, 5*time.Second, "machine A offline on relay", func() bool {
		return !rs.Online(a.d.NodeID())
	})

	// Machine B signs in while Machine A is offline -> MUST enter waiting_for_online_member, NOT found a second mesh!
	b := founderWith(t, ctx, rs, "machine-b", func(o *Options) {
		o.AccountJoinRetry = 60 * time.Millisecond
		o.AccountJoinInitialWait = 1 * time.Second
	})
	origMeshB := b.ls(t).MeshID

	resB, err := b.d.AccountLoginComplete(ctx, login.ProviderGoogle, f.URL)
	if err != nil {
		t.Fatalf("machine B login failed: %v", err)
	}
	if resB.MeshJoin == nil || resB.MeshJoin.State != "waiting_for_online_member" {
		t.Fatalf("machine B meshJoin = %+v, want waiting_for_online_member", resB.MeshJoin)
	}
	if resB.Account.SignedIn {
		t.Fatal("machine B must stay SignedIn=false while waiting_for_online_member")
	}
	if b.ls(t).MeshID != origMeshB || b.ls(t).Account != nil {
		t.Fatalf("split-brain detected: meshB=%s account=%+v", b.ls(t).MeshID, b.ls(t).Account)
	}

	// Bring Machine A back online -> Machine B's background worker MUST auto-join mesh A!
	a2 := start(t, ctx, rs, a.st, nil)
	waitUntil(t, 5*time.Second, "restarted machine A online on relay", func() bool {
		return rs.Online(a2.d.NodeID())
	})

	waitUntil(t, 10*time.Second, "machine B to auto-join once machine A comes online", func() bool {
		st := b.d.AccountStatus()
		return st.SignedIn && st.MeshJoin != nil && st.MeshJoin.State == "joined" && b.ls(t).MeshID == meshA
	})
	if len(b.ls(t).Members) != 2 {
		t.Fatalf("machine B members = %d, want 2", len(b.ls(t).Members))
	}
}

func TestDaemonAccountLoginLogoutCancelsBackgroundWorkerAndKeepsZeroRelay(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()

	rs := relaytest.New()
	defer rs.Close()

	f := loginFake(t)
	f.Interval = 1
	acct := login.Account{
		AccountID: "acct_logout_01",
		Sub:       "google-sub-logout-01",
		Email:     "logout@trygoat.ai",
		Provider:  login.ProviderGoogle,
	}
	f.AutoApprove = &acct

	a := founder(t, ctx, rs, "machine-a", nil)
	if _, err := a.d.AccountLoginComplete(ctx, login.ProviderGoogle, f.URL); err != nil {
		t.Fatalf("machine A login failed: %v", err)
	}
	meshA := a.ls(t).MeshID

	stB := shortDir(t)
	idB := identity(t, stB, rs.URL, "machine-b")
	if _, err := mesh.Found(stB, idB, "machine-b", 1); err != nil {
		t.Fatal(err)
	}
	b := startDaemonNoWait(t, ctx, Options{
		Store:                  stB,
		HostKeyGlob:            "none",
		KnownHosts:             "none",
		MDNSDisabled:           true,
		ZeroRelayAnonymous:     true,
		AccountJoinRetry:       40 * time.Millisecond,
		AccountJoinInitialWait: 3 * time.Second,
		Logf:                   t.Logf,
	})
	origMeshB := b.ls(t).MeshID

	resB, err := b.d.AccountLoginComplete(ctx, login.ProviderGoogle, f.URL)
	if err != nil {
		t.Fatalf("machine B login failed: %v", err)
	}
	waitForPendingApproval(t, b.d, resB.MeshJoin, 10*time.Second, "logout machine B")

	// Machine B logs out while pending_approval -> must NOT deadlock, must cancel worker & clear status.
	logoutRes, err := b.d.AccountLogoutContext(ctx)
	if err != nil {
		t.Fatalf("machine B logout failed: %v", err)
	}
	if !logoutRes.SignedOut || logoutRes.Account.MeshJoin != nil {
		t.Fatalf("unexpected logout result: %+v", logoutRes)
	}

	// Now Machine A approves the stale pending request -> Machine B MUST ignore it and keep its solo mesh signed out!
	var approveRes ApproveResult
	if err := Call(a.st, Request{Op: "account.approve", Subject: resB.MeshJoin.RequestID}, &approveRes); err != nil {
		t.Fatalf("machine A approve: %v", err)
	}

	// discipline-allow: test-fixed-sleep negative proof that cancelled join worker ignores late approval across multiple retry ticks
	time.Sleep(250 * time.Millisecond)
	if got := b.ls(t).MeshID; got != origMeshB || got == meshA {
		t.Fatalf("logged-out machine B adopted mesh %s (want original %s)", got, origMeshB)
	}
	if b.d.AccountStatus().SignedIn {
		t.Fatal("logged-out machine B became SignedIn=true after late approval")
	}
	if rs.Online(b.d.NodeID()) {
		t.Fatal("logged-out ZeroRelayAnonymous machine B opened a relay uplink")
	}
}

func TestDaemonAccountLoginPreRegisterOnboardingJWTJoinsSameAccount(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()

	rs := relaytest.New()
	defer rs.Close()

	_, entPriv, err := ed25519.GenerateKey(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	entPub := entPriv.Public().(ed25519.PublicKey)
	rs.Relay.Entitlements = &relayserver.EntitlementVerifier{
		Keys:   map[string]ed25519.PublicKey{"k1": entPub},
		Issuer: "https://auth.trygoat.ai",
	}
	// The sign-in's pre-register token (relayAllowed:false) carries the onboarding capability goat-cloud grants a
	// node not registered yet of an entitled account with a free slot: node-bound, 10 minutes, scope "onboarding". It
	// admits only client sockets to the same account's hosts, which is what the join needs.
	onboardingJWT := func(nodeID string) string {
		tok, err := relayserver.SignEntitlement(entPriv, "k1", relayserver.Entitlement{
			AccountID:    "acct_preent_01",
			JTI:          "jti_preent_onboarding_" + nodeID,
			NodeID:       nodeID,
			Scopes:       []string{"account", "onboarding"},
			Tier:         "free",
			RelayAllowed: false,
			IssuedAt:     time.Now().Unix(),
			ExpiresAt:    time.Now().Add(10 * time.Minute).Unix(),
			Issuer:       "https://auth.trygoat.ai",
		})
		if err != nil {
			t.Fatal(err)
		}
		return tok
	}
	signActive := func(nodeID, jti string) string {
		tok, err := relayserver.SignEntitlement(entPriv, "k1", relayserver.Entitlement{
			AccountID:    "acct_preent_01",
			JTI:          jti,
			NodeID:       nodeID,
			Scopes:       []string{"uplink", "relay"},
			Tier:         "free",
			RelayAllowed: true,
			IssuedAt:     time.Now().Unix(),
			ExpiresAt:    time.Now().Add(time.Hour).Unix(),
			Issuer:       "https://auth.trygoat.ai",
		})
		if err != nil {
			t.Fatal(err)
		}
		return tok
	}

	f := loginFake(t)
	f.Interval = 1
	acct := login.Account{
		AccountID: "acct_preent_01",
		Sub:       "google-sub-preent-01",
		Email:     "preent@trygoat.ai",
		Provider:  login.ProviderGoogle,
	}
	f.AutoApprove = &acct

	a := founder(t, ctx, rs, "machine-a", nil)
	f.SetEntitlement(onboardingJWT(a.d.NodeID()))
	f.SetRegisterEntitlement(signActive(a.d.NodeID(), "jti_preent_a"))
	if _, err := a.d.AccountLoginComplete(ctx, login.ProviderGoogle, f.URL); err != nil {
		t.Fatalf("machine A login failed: %v", err)
	}
	unlockMesh(t, a)
	meshA := a.ls(t).MeshID
	waitUntil(t, 5*time.Second, "machine A online with post-register entitlement", func() bool {
		return rs.Online(a.d.NodeID())
	})

	b := founder(t, ctx, rs, "machine-b", nil)
	f.SetEntitlement(onboardingJWT(b.d.NodeID()))
	f.SetRegisterEntitlement(signActive(b.d.NodeID(), "jti_preent_b"))
	resB, err := b.d.AccountLoginComplete(ctx, login.ProviderGoogle, f.URL)
	if err != nil {
		t.Fatalf("machine B login failed with pre-register onboarding JWT: %v", err)
	}
	if resB.MeshJoin == nil || resB.MeshJoin.State != "joined" || b.ls(t).MeshID != meshA {
		t.Fatalf("machine B did not join cleanly: meshJoin=%+v mesh=%s want=%s", resB.MeshJoin, b.ls(t).MeshID, meshA)
	}
	if resB.Account.EarlyAccess == nil || !resB.Account.EarlyAccess.RelayAllowed {
		t.Fatalf("machine B expected post-register relayAllowed=true JWT, got %+v", resB.Account.EarlyAccess)
	}
}

func sendRawControlJSON(t *testing.T, st *state.Store, payload map[string]any) string {
	t.Helper()
	conn, err := net.DialTimeout("unix", SocketPath(st), 3*time.Second)
	if err != nil {
		t.Fatalf("dial control socket: %v", err)
	}
	defer conn.Close()
	_ = conn.SetDeadline(time.Now().Add(10 * time.Second))
	raw, err := json.Marshal(payload)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := conn.Write(append(raw, '\n')); err != nil {
		t.Fatalf("write control request: %v", err)
	}
	line, err := bufio.NewReader(conn).ReadString('\n')
	if err != nil {
		t.Fatalf("read control response: %v", err)
	}
	return line
}

func TestDaemonAccountApproveAndDenyWireFormat(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 25*time.Second)
	defer cancel()

	rs := relaytest.New()
	defer rs.Close()

	f := loginFake(t)
	f.Interval = 1
	acct := login.Account{
		AccountID: "acct_wire_01",
		Sub:       "google-sub-wire-01",
		Email:     "wire@trygoat.ai",
		Provider:  login.ProviderGoogle,
	}
	f.AutoApprove = &acct

	a := founder(t, ctx, rs, "machine-a", nil)
	if _, err := a.d.AccountLoginComplete(ctx, login.ProviderGoogle, f.URL); err != nil {
		t.Fatalf("machine A login failed: %v", err)
	}
	meshA := a.ls(t).MeshID

	// 1. Approve via raw JSON {"op":"account.approve","subject":"<9-char>"} (host wire format).
	b1 := founderWith(t, ctx, rs, "machine-b-subject", func(o *Options) {
		o.AccountJoinRetry = 40 * time.Millisecond
		o.AccountJoinInitialWait = 1 * time.Second
	})
	resB1, err := b1.d.AccountLoginComplete(ctx, login.ProviderGoogle, f.URL)
	if err != nil {
		t.Fatalf("b1 login: %v", err)
	}
	pendingB1 := waitForPendingApproval(t, b1.d, resB1.MeshJoin, 10*time.Second, "b1")
	resp1 := sendRawControlJSON(t, a.st, map[string]any{
		"op":      "account.approve",
		"subject": pendingB1.RequestID,
	})
	if strings.Contains(resp1, `"error"`) || !strings.Contains(resp1, `"member"`) {
		t.Fatalf("approve(subject) failed: %s", resp1)
	}
	waitUntil(t, 10*time.Second, "b1 joined after subject approve", func() bool {
		st := b1.d.AccountStatus()
		return st.SignedIn && st.MeshJoin != nil && st.MeshJoin.State == "joined" && b1.ls(t).MeshID == meshA
	})

	// 2. Approve via raw JSON {"op":"account.approve","id":"<9-char>"} (compatibility fallback).
	byName := map[string]*state.Store{
		"machine-a":         a.st,
		"machine-b-subject": b1.st,
	}
	b2 := founderWith(t, ctx, rs, "machine-b-id", func(o *Options) {
		o.AccountJoinRetry = 40 * time.Millisecond
		o.AccountJoinInitialWait = 1 * time.Second
	})
	resB2, err := b2.d.AccountLoginComplete(ctx, login.ProviderGoogle, f.URL)
	if err != nil {
		t.Fatalf("b2 login: %v", err)
	}
	pendingB2 := waitForPendingApproval(t, b2.d, resB2.MeshJoin, 10*time.Second, "b2")
	approver2 := byName[pendingB2.QueuedBy]
	if approver2 == nil {
		t.Fatalf("unknown QueuedBy %q for b2", pendingB2.QueuedBy)
	}
	resp2 := sendRawControlJSON(t, approver2, map[string]any{
		"op": "account.approve",
		"id": pendingB2.RequestID,
	})
	if strings.Contains(resp2, `"error"`) || !strings.Contains(resp2, `"member"`) {
		t.Fatalf("approve(id) failed: %s", resp2)
	}
	waitUntil(t, 10*time.Second, "b2 joined after id approve", func() bool {
		st := b2.d.AccountStatus()
		return st.SignedIn && st.MeshJoin != nil && st.MeshJoin.State == "joined" && b2.ls(t).MeshID == meshA
	})
	byName["machine-b-id"] = b2.st

	// 3. Deny via raw JSON {"op":"account.deny","subject":"<9-char>"} returns sanitized PendingView (no card/assertion/signPub).
	b3 := founderWith(t, ctx, rs, "machine-b-deny", func(o *Options) {
		o.AccountJoinRetry = 40 * time.Millisecond
		o.AccountJoinInitialWait = 1 * time.Second
	})
	resB3, err := b3.d.AccountLoginComplete(ctx, login.ProviderGoogle, f.URL)
	if err != nil {
		t.Fatalf("b3 login: %v", err)
	}
	pendingB3 := waitForPendingApproval(t, b3.d, resB3.MeshJoin, 10*time.Second, "b3")
	denier3 := byName[pendingB3.QueuedBy]
	if denier3 == nil {
		t.Fatalf("unknown QueuedBy %q for b3", pendingB3.QueuedBy)
	}
	resp3 := sendRawControlJSON(t, denier3, map[string]any{
		"op":      "account.deny",
		"subject": pendingB3.RequestID,
	})
	if strings.Contains(resp3, `"error"`) || !strings.Contains(resp3, `"denied"`) {
		t.Fatalf("deny(subject) failed: %s", resp3)
	}
	for _, forbidden := range []string{`"card"`, `"assertion"`, `"signPub"`, `"sig"`} {
		if strings.Contains(resp3, forbidden) {
			t.Fatalf("account.deny leaked forbidden field %s: %s", forbidden, resp3)
		}
	}
}

// Sanity check that our test helper can issue assertions via logintest's private key.
var _ = mesh.ViaGoogle
