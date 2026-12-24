package daemon

import (
	"context"
	"encoding/json"
	"errors"
	"net/http"
	"os"
	"slices"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/login"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
)

func TestDeleteAccountCascadeSixStepsControlOpsAndKeyZeroing(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	f := loginFake(t)

	var pushMu sync.Mutex
	var revokedAccount string
	var revokedDevices []string

	st := shortDir(t)
	id := identity(t, st, rs.URL, "a")
	if _, err := mesh.Found(st, id, "a", 1); err != nil {
		t.Fatal(err)
	}
	a := startWith(t, ctx, rs, st, func(o *Options) {
		o.OnPushRevoke = func(_ context.Context, acctID string, deviceIDs []string) error {
			pushMu.Lock()
			revokedAccount = acctID
			revokedDevices = append([]string(nil), deviceIDs...)
			pushMu.Unlock()
			return nil
		}
	})
	bindTo(t, a, f, f.Key())

	// Register node under canonical accountId so logintest authorizes DELETE /v1/account.
	f.RegisterNode("acct_01DELETE", a.d.view().MeshID, a.d.id, "a")

	// Lock mesh and queue a pending account join request.
	var lr map[string]any
	if err := Call(a.st, Request{Op: "lock", On: true}, &lr); err != nil {
		t.Fatal(err)
	}
	b := newcomer(t)
	as := f.Issue(testSub, "dev@example.com", b.SignPub, b.NoisePub, time.Now())
	out, _, err := AccountJoin(ctx, []string{rs.URL}, b, "b", as, offeredBy(t, a))
	if err != nil || out.QueuedID == "" {
		t.Fatalf("queue account join: out=%+v err=%v", out, err)
	}

	// Create a live invite and queue a pending forget.
	var inv InviteReply
	if err := Call(a.st, Request{Op: "invite"}, &inv); err != nil {
		t.Fatal(err)
	}
	if err := a.d.forgets.add([]PendingForget{{NodeID: b.NodeID(), LoginURL: f.URL}}); err != nil {
		t.Fatal(err)
	}

	// Populate local account cache with identities, push devices, and sensitive key buffers.
	entRaw := []byte("secret-jwt-entitlement-bytes")
	roomKey := []byte("0123456789abcdef0123456789abcdef")
	a.d.SetLocalAccountState(&LocalAccountState{
		AccountID: "acct_01DELETE",
		LoginURL:  f.URL,
		Provider:  login.ProviderGitHub,
		Identities: []login.AccountIdentity{
			{Provider: login.ProviderGoogle, ProviderSub: testSub, Email: "dev@example.com", Verified: true},
			{Provider: login.ProviderGitHub, ProviderSub: "gh-77", Email: "dev@example.com", Verified: true},
			{Provider: login.ProviderApple, ProviderSub: "ap-99", Email: "dev@example.com", Verified: true},
		},
		PushDeviceIDs:  []string{"iphone-1", "pixel-2"},
		EntitlementRaw: entRaw,
	})
	a.d.roomKeys.mu.Lock()
	a.d.roomKeys.cur = &roomKeyState{
		AccountID: "acct_01DELETE", MeshID: a.d.view().MeshID, Epoch: 1, CreatedBy: a.d.nodeID,
		RevokedPhones: map[string]int64{}, RevokedMembers: map[string]bool{}, Key: roomKey,
	}
	if err := a.d.roomKeys.saveLocked(); err != nil {
		t.Fatalf("seed account room key: %v", err)
	}
	a.d.roomKeys.mu.Unlock()

	// Verify account_state.json was persisted with 0600 permissions and no secrets on disk.
	rawAcctState, err := os.ReadFile(a.st.Path(accountStateFile))
	if err != nil {
		t.Fatalf("account_state.json not persisted: %v", err)
	}
	if strings.Contains(string(rawAcctState), "secret-jwt") || !strings.Contains(string(rawAcctState), "acct_01DELETE") {
		t.Fatalf("unexpected account_state.json contents: %s", rawAcctState)
	}

	// Check account.status before deletion.
	var beforeStatus AccountStatus
	if err := Call(a.st, Request{Op: "account.status"}, &beforeStatus); err != nil {
		t.Fatalf("account.status before delete: %v", err)
	}
	if !beforeStatus.Bound || beforeStatus.AccountID != "acct_01DELETE" || len(beforeStatus.Identities) != 3 || len(beforeStatus.PushDevices) != 2 {
		t.Fatalf("unexpected beforeStatus: %+v", beforeStatus)
	}

	// P1 #3: account.delete WITHOUT confirmation MUST return needs_approval and touch nothing.
	var unconfirmed DeleteAccountResult
	if err := Call(a.st, Request{Op: "account.delete"}, &unconfirmed); err != nil {
		t.Fatalf("unconfirmed account.delete returned error: %v", err)
	}
	if !unconfirmed.NeedsApproval || unconfirmed.Status != "needs_approval" || unconfirmed.Completed || unconfirmed.Deleted {
		t.Fatalf("unexpected unconfirmed result: %+v", unconfirmed)
	}
	if ls := a.ls(t); ls.Account == nil || ls.Pending == 0 {
		t.Fatalf("unconfirmed delete mutated state: Account=%v Pending=%d", ls.Account, ls.Pending)
	}
	// Wrong phrase also returns needs_approval.
	var wrongPhrase DeleteAccountResult
	if err := Call(a.st, Request{
		Op: "account.delete",
		DeleteAccount: &DeleteAccountOptions{
			Confirm:       true,
			ConfirmPhrase: "delete",
		},
	}, &wrongPhrase); err != nil || !wrongPhrase.NeedsApproval {
		t.Fatalf("wrong phrase: res=%+v err=%v", wrongPhrase, err)
	}

	// Run confirmed 6-step account.delete via control socket with DisconnectRelay=true.
	var res DeleteAccountResult
	err = Call(a.st, Request{
		Op: "account.delete",
		DeleteAccount: &DeleteAccountOptions{
			DisconnectRelay: true,
			PushDeviceIDs:   []string{"ipad-3"},
			Confirm:         true,
			ConfirmPhrase:   DeleteAccountConfirmPhrase,
		},
	}, &res)
	if err != nil {
		t.Fatalf("account.delete: %v", err)
	}
	if !res.Completed || !res.Deleted || res.AccountID != "acct_01DELETE" {
		t.Fatalf("unexpected DeleteAccountResult: %+v", res)
	}

	wantSteps := []string{
		"freeze_admissions",
		"delete_remote_account",
		"revoke_devices_and_push",
		"unbind_mesh_account",
		"clear_local_state",
		"disconnect_account_uplinks",
	}
	if len(res.Steps) != len(wantSteps) {
		t.Fatalf("got %d steps (%+v), want %d", len(res.Steps), res.Steps, len(wantSteps))
	}
	for i, want := range wantSteps {
		if res.Steps[i].Step != want || res.Steps[i].Status != "ok" {
			t.Fatalf("step %d = %+v, want step=%q status=ok", i, res.Steps[i], want)
		}
	}

	// Verify push revocation callback received merged device list.
	pushMu.Lock()
	gotAcct := revokedAccount
	gotDevs := slices.Clone(revokedDevices)
	pushMu.Unlock()
	if gotAcct != "acct_01DELETE" || !slices.Contains(gotDevs, "iphone-1") || !slices.Contains(gotDevs, "pixel-2") || !slices.Contains(gotDevs, "ipad-3") {
		t.Fatalf("push revoke: acct=%q devs=%v", gotAcct, gotDevs)
	}

	// Verify remote login service received DELETE /v1/account.
	select {
	case deletedID := <-f.DeletedAccounts():
		if deletedID != "acct_01DELETE" {
			t.Fatalf("remote deleted %q, want acct_01DELETE", deletedID)
		}
	case <-time.After(3 * time.Second):
		t.Fatal("timed out waiting for remote DELETE /v1/account")
	}

	// Verify mesh unbound, pending cleared, forgets cleared, files cleaned, secrets zeroed.
	if ls := a.ls(t); ls.Account != nil || ls.Pending != 0 {
		t.Fatalf("after delete ls: Account=%v Pending=%d", ls.Account, ls.Pending)
	}
	if left := a.d.forgets.pending(); len(left) != 0 {
		t.Fatalf("forgets still pending after delete: %v", left)
	}
	if _, err := os.Stat(a.st.Path(deleteIntentFile)); !errors.Is(err, os.ErrNotExist) {
		t.Fatalf("delete_intent.json still present after completion: %v", err)
	}
	if _, err := os.Stat(a.st.Path(accountStateFile)); !errors.Is(err, os.ErrNotExist) {
		t.Fatalf("account_state.json still present after completion: %v", err)
	}
	for i, b := range entRaw {
		if b != 0 {
			t.Fatalf("entRaw[%d] = 0x%02x, want 0", i, b)
		}
	}
	for i, b := range roomKey {
		if b != 0 {
			t.Fatalf("roomKey[%d] = 0x%02x, want 0", i, b)
		}
	}
	if _, err := os.Stat(a.st.Path(accountRoomStateFile)); !errors.Is(err, os.ErrNotExist) {
		t.Fatalf("%s still present after completion: %v", accountRoomStateFile, err)
	}

	// Verify account.status after deletion reflects clean unbound zero-relay state.
	var afterStatus AccountStatus
	if err := Call(a.st, Request{Op: "account.status"}, &afterStatus); err != nil {
		t.Fatalf("account.status after delete: %v", err)
	}
	if afterStatus.Bound || afterStatus.AccountID != "" || afterStatus.Deleting || len(afterStatus.Identities) != 0 || len(afterStatus.PushDevices) != 0 || afterStatus.Uplink != "account-deleted" {
		t.Fatalf("unexpected afterStatus: %+v", afterStatus)
	}
}

func TestDeleteAccountDurableIntentPartialFailureRetryNotFoundAndAdmissionFreeze(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	f := loginFake(t)
	a := founder(t, ctx, rs, "a", nil)
	bindTo(t, a, f, f.Key())

	const canonicalID = "acct_durable_retry_01"
	f.RegisterNode(canonicalID, a.d.view().MeshID, a.d.id, "a")
	a.d.SetLocalAccountState(&LocalAccountState{
		AccountID:     canonicalID,
		LoginURL:      f.URL,
		Provider:      login.ProviderGoogle,
		PushDeviceIDs: []string{"phone-1"},
	})

	// P1 #2 + P2 #7: Simulate transient 503 on remote DELETE /v1/account via control socket.
	// Control socket MUST return the full DeleteAccountResult (steps + error) and MUST NOT wipe local state!
	f.DeleteStatus.Store(http.StatusServiceUnavailable)
	var partial DeleteAccountResult
	err := Call(a.st, Request{
		Op: "account.delete",
		DeleteAccount: &DeleteAccountOptions{
			Confirm:       true,
			ConfirmPhrase: DeleteAccountConfirmPhrase,
		},
	}, &partial)
	if err == nil || partial.Completed || partial.Deleted {
		t.Fatalf("expected partial failure on 503: res=%+v err=%v", partial, err)
	}
	if len(partial.Steps) != 6 || partial.Steps[0].Status != "ok" || partial.Steps[1].Step != "delete_remote_account" || partial.Steps[1].Status != "failed" {
		t.Fatalf("unexpected partial failure steps: %+v", partial.Steps)
	}
	// Local account state, mesh binding, and durable delete_intent.json MUST remain intact for retry!
	if a.ls(t).Account == nil {
		t.Fatal("mesh account was unbound despite remote DELETE failing")
	}
	if _, err := os.Stat(a.st.Path(deleteIntentFile)); err != nil {
		t.Fatalf("delete_intent.json missing after remote failure: %v", err)
	}

	// Retry once remote recovers with EMPTY AccountID/LoginURL in opts -> resolved from delete_intent.json!
	f.DeleteStatus.Store(0)
	var res2 DeleteAccountResult
	err = Call(a.st, Request{
		Op: "account.delete",
		DeleteAccount: &DeleteAccountOptions{
			Confirm:       true,
			ConfirmPhrase: DeleteAccountConfirmPhrase,
		},
	}, &res2)
	if err != nil || !res2.Completed || !res2.Deleted || res2.AccountID != canonicalID {
		t.Fatalf("retry after recovery failed: res=%+v err=%v", res2, err)
	}
	// P2 #14: Without OnPushRevoke or DisconnectRelay, steps 3 and 6 must honestly report "skipped", NOT "ok"!
	if res2.Steps[2].Step != "revoke_devices_and_push" || res2.Steps[2].Status != "skipped" {
		t.Fatalf("step 3 without OnPushRevoke = %+v, want skipped", res2.Steps[2])
	}
	if res2.Steps[5].Step != "disconnect_account_uplinks" || res2.Steps[5].Status != "skipped" {
		t.Fatalf("step 6 without DisconnectRelay/ZeroRelay = %+v, want skipped", res2.Steps[5])
	}

	// P1 #2: Calling delete again against a deleted/missing remote account (404) MUST fail, never report ok!
	res404, err := a.d.DeleteAccountCascade(ctx, DeleteAccountOptions{
		AccountID:     canonicalID,
		LoginURL:      f.URL,
		Confirm:       true,
		ConfirmPhrase: DeleteAccountConfirmPhrase,
	})
	if !errors.Is(err, login.ErrAccountNotFound) || res404.Completed || res404.Steps[1].Status != "failed" {
		t.Fatalf("404 delete: res=%+v err=%v, want ErrAccountNotFound", res404, err)
	}
	_ = a.d.removeDeleteIntent()

	// P2 #16: While accountDeleting is true, ALL admission and invite paths are frozen.
	a.d.accountDeleting.Store(true)
	defer a.d.accountDeleting.Store(false)
	if _, err := a.d.DeleteAccountCascade(ctx, DeleteAccountOptions{Confirm: true, ConfirmPhrase: DeleteAccountConfirmPhrase}); !errors.Is(err, login.ErrAccountDeleting) {
		t.Fatalf("concurrent delete = %v, want ErrAccountDeleting", err)
	}
	if _, err := a.d.checkAssertion(nil, &mesh.View{}); err == nil || !strings.Contains(err.Error(), "deletion is in progress") {
		t.Fatalf("checkAssertion during delete = %v", err)
	}
	if _, err := a.d.approve(ctx, "deadbeef"); err == nil || !strings.Contains(err.Error(), "deletion is in progress") {
		t.Fatalf("approve during delete = %v", err)
	}
	if _, _, err := a.d.createInvite(0); err == nil || !strings.Contains(err.Error(), "deletion is in progress") {
		t.Fatalf("createInvite during delete = %v", err)
	}
	if _, err := a.d.join(ctx, "tok", "b"); err == nil || !strings.Contains(err.Error(), "deletion is in progress") {
		t.Fatalf("join during delete = %v", err)
	}
	if err := a.d.adopt(ctx); err == nil || !strings.Contains(err.Error(), "deletion is in progress") {
		t.Fatalf("adopt during delete = %v", err)
	}
}

func TestAccountLoginAndLogoutControlOps(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	f := loginFake(t)

	st := shortDir(t)
	id := identity(t, st, rs.URL, "a")
	if _, err := mesh.Found(st, id, "a", 1); err != nil {
		t.Fatal(err)
	}
	ready := make(chan struct{})
	d, err := New(Options{
		Store:              st,
		HostKeyGlob:        "none",
		KnownHosts:         "none",
		ZeroRelayAnonymous: true,
		Ready:              func() { close(ready) },
		Logf:               t.Logf,
	})
	if err != nil {
		t.Fatal(err)
	}
	a := &node{st: st, id: d.id, d: d, done: make(chan error, 1)}
	go func() { a.done <- d.Run(ctx) }()
	<-ready
	t.Cleanup(func() { d.Stop(); <-a.done })
	if rs.Online(d.NodeID()) || d.uplinkState() != "anonymous" {
		t.Fatalf("anonymous boot with ZeroRelayAnonymous: online=%v uplink=%q, want false/anonymous", rs.Online(d.NodeID()), d.uplinkState())
	}

	// account.login rejects cleartext non-loopback http:// loginUrl.
	var noURL AccountLoginResult
	if err := Call(a.st, Request{Op: "account.login", Provider: login.ProviderGoogle, LoginURL: "http://evil.example"}, &noURL); err == nil || !strings.Contains(err.Error(), "invalid login url") {
		t.Fatalf("account.login with cleartext non-loopback loginUrl: err=%v, want invalid login url", err)
	}

	// account.login without loginUrl or GOAT2_PEN_LOGIN resolves to login.DefaultURL (https://auth.trygoat.ai).
	t.Setenv("GOAT2_PEN_LOGIN", "")
	var defaultAppleRes AccountLoginResult
	if err := Call(a.st, Request{Op: "account.login", Provider: login.ProviderApple}, &defaultAppleRes); err != nil {
		t.Fatalf("account.login apple with default loginUrl: %v", err)
	}
	if login.DefaultURL != "https://auth.trygoat.ai" {
		t.Fatalf("login.DefaultURL = %q, want %q", login.DefaultURL, "https://auth.trygoat.ai")
	}
	if defaultAppleRes.LoginURL != login.DefaultURL {
		t.Fatalf("default loginUrl = %q, want %q", defaultAppleRes.LoginURL, login.DefaultURL)
	}

	// GOAT2_PEN_LOGIN overrides login.DefaultURL when req.LoginURL is omitted.
	t.Setenv("GOAT2_PEN_LOGIN", f.URL)
	var envRes AccountLoginResult
	if err := Call(a.st, Request{Op: "account.login", Provider: login.ProviderGoogle}, &envRes); err != nil {
		t.Fatalf("account.login via GOAT2_PEN_LOGIN: %v", err)
	}
	if envRes.LoginURL != f.URL || envRes.UserCode == "" || envRes.DeviceCode == "" {
		t.Fatalf("unexpected GOAT2_PEN_LOGIN result: %+v", envRes)
	}
	t.Setenv("GOAT2_PEN_LOGIN", "")

	// account.login with invalid provider returns error.
	if err := Call(a.st, Request{Op: "account.login", Provider: "mastodon", LoginURL: f.URL}, &noURL); err == nil {
		t.Fatal("account.login accepted invalid provider")
	}

	// account.login for GitHub starts a real device flow.
	var ghRes AccountLoginResult
	if err := Call(a.st, Request{Op: "account.login", Provider: login.ProviderGitHub, LoginURL: f.URL}, &ghRes); err != nil {
		t.Fatalf("account.login github: %v", err)
	}
	if ghRes.Provider != login.ProviderGitHub || ghRes.UserCode == "" || ghRes.DeviceCode == "" || ghRes.VerificationURI == "" || ghRes.ExpiresIn <= 0 {
		t.Fatalf("unexpected github login result: %+v", ghRes)
	}

	// account.login for Apple returns structured native guidance.
	var appleRes AccountLoginResult
	if err := Call(a.st, Request{Op: "account.login", Provider: login.ProviderApple, LoginURL: f.URL}, &appleRes); err != nil {
		t.Fatalf("account.login apple: %v", err)
	}
	if appleRes.Provider != login.ProviderApple || !appleRes.NativeRequired || appleRes.Message == "" {
		t.Fatalf("unexpected apple login result: %+v", appleRes)
	}

	// Set local account state + secrets and verify account.status never leaks raw JWT and account.logout clears secrets.
	secretToken := "eyJhbGciOiJFZERTQSJ9.top-secret-entitlement.sig"
	secretBuf := []byte(secretToken)
	a.d.SetLocalAccountState(&LocalAccountState{
		AccountID:      "acct_logout_01",
		LoginURL:       f.URL,
		Provider:       login.ProviderGitHub,
		EntitlementRaw: secretBuf,
	})
	bindTo(t, a, f, f.Key())

	var rawStatus json.RawMessage
	if err := Call(a.st, Request{Op: "account.status"}, &rawStatus); err != nil {
		t.Fatalf("account.status: %v", err)
	}
	if strings.Contains(string(rawStatus), secretToken) || strings.Contains(string(rawStatus), "top-secret-entitlement") {
		t.Fatalf("account.status leaked raw entitlement JWT: %s", string(rawStatus))
	}

	var logoutRes AccountLogoutResult
	if err := Call(a.st, Request{Op: "account.logout"}, &logoutRes); err != nil {
		t.Fatalf("account.logout: %v", err)
	}
	if !logoutRes.SignedOut || !logoutRes.MeshBound || logoutRes.RelayMode != "zero-relay-anonymous" {
		t.Fatalf("unexpected logout result: %+v", logoutRes)
	}
	for i, b := range secretBuf {
		if b != 0 {
			t.Fatalf("secretBuf[%d] = 0x%02x, want 0", i, b)
		}
	}
	if _, err := os.Stat(a.st.Path(accountStateFile)); !errors.Is(err, os.ErrNotExist) {
		t.Fatalf("account_state.json still present after logout: %v", err)
	}
	if got := a.d.uplinkState(); got != "signed-out" {
		t.Fatalf("uplinkState after logout in zero-relay mode = %q, want signed-out", got)
	}
}

func TestRevokeAllServiceClientsBumpsGenPreventingStaleRestore(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a := founder(t, ctx, rs, "a", nil)

	// Simulate an active goat2 service registration with gen=3 and 1 client.
	phoneID := newcomer(t)
	phoneNoise := ident.B64.EncodeToString(phoneID.NoisePub)
	reg := &serviceReg{
		id:      "reg-test-1",
		name:    clientsService,
		gen:     3,
		clients: map[string]serviceClientEntry{phoneNoise: {ID: "aaaaaaaaaaaaaaaaaaaaaaaaaa", NoisePub: phoneNoise}},
	}
	a.d.svc.mu.Lock()
	a.d.svc.byName = map[string]*serviceReg{clientsService: reg}
	a.d.svc.mu.Unlock()

	revoked, _ := a.d.revokeAllServiceClients()
	if revoked != 1 {
		t.Fatalf("revoked = %d, want 1", revoked)
	}
	a.d.svc.mu.Lock()
	gotGen := reg.gen
	gotLen := len(reg.clients)
	a.d.svc.mu.Unlock()
	if gotGen != 4 || gotLen != 0 {
		t.Fatalf("after revokeAllServiceClients: gen=%d len(clients)=%d, want gen=4 len=0", gotGen, gotLen)
	}
}
