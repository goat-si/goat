package daemon

import (
	"context"
	"errors"
	"net/http"
	"slices"
	"strings"
	"sync"
	"testing"
	"time"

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
		RoomKey:        roomKey,
	})

	// Check account.status before deletion.
	var beforeStatus AccountStatus
	if err := Call(a.st, Request{Op: "account.status"}, &beforeStatus); err != nil {
		t.Fatalf("account.status before delete: %v", err)
	}
	if !beforeStatus.Bound || beforeStatus.AccountID != "acct_01DELETE" || len(beforeStatus.Identities) != 3 || len(beforeStatus.PushDevices) != 2 {
		t.Fatalf("unexpected beforeStatus: %+v", beforeStatus)
	}

	// Run 6-step account.delete via control socket with DisconnectRelay=true.
	var res DeleteAccountResult
	err = Call(a.st, Request{
		Op: "account.delete",
		DeleteAccount: &DeleteAccountOptions{
			DisconnectRelay: true,
			PushDeviceIDs:   []string{"ipad-3"},
		},
	}, &res)
	if err != nil {
		t.Fatalf("account.delete: %v", err)
	}
	if !res.Completed || res.AccountID != "acct_01DELETE" {
		t.Fatalf("unexpected DeleteAccountResult: %+v", res)
	}

	wantSteps := []string{
		"freeze_admissions",
		"revoke_devices_and_push",
		"unbind_mesh_account",
		"delete_remote_account",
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

	// Verify mesh unbound, pending cleared, forgets cleared, invites cancelled, secrets zeroed.
	if ls := a.ls(t); ls.Account != nil || ls.Pending != 0 {
		t.Fatalf("after delete ls: Account=%v Pending=%d", ls.Account, ls.Pending)
	}
	if left := a.d.forgets.pending(); len(left) != 0 {
		t.Fatalf("forgets still pending after delete: %v", left)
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

	// Verify account.status after deletion reflects clean unbound zero-relay state.
	var afterStatus AccountStatus
	if err := Call(a.st, Request{Op: "account.status"}, &afterStatus); err != nil {
		t.Fatalf("account.status after delete: %v", err)
	}
	if afterStatus.Bound || afterStatus.AccountID != "" || len(afterStatus.Identities) != 0 || len(afterStatus.PushDevices) != 0 || afterStatus.Uplink != "account-deleted" {
		t.Fatalf("unexpected afterStatus: %+v", afterStatus)
	}
}

func TestDeleteAccountCascadePartialFailureRetryIdempotencyAndConcurrency(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	f := loginFake(t)
	a := founder(t, ctx, rs, "a", nil)
	bindTo(t, a, f, f.Key())

	// Simulate transient 503 on remote DELETE /v1/account.
	f.DeleteStatus.Store(http.StatusServiceUnavailable)
	res, err := a.d.DeleteAccountCascade(ctx, DeleteAccountOptions{AccountID: testSub, LoginURL: f.URL})
	if err == nil || res.Completed {
		t.Fatalf("expected partial failure on 503: res=%+v err=%v", res, err)
	}
	if len(res.Steps) != 6 || res.Steps[2].Status != "ok" || res.Steps[3].Status != "failed" {
		t.Fatalf("unexpected partial failure steps: %+v", res.Steps)
	}

	// Retry once remote recovers -> unbind is skipped (already unbound), remote delete succeeds.
	f.DeleteStatus.Store(0)
	res2, err := a.d.DeleteAccountCascade(ctx, DeleteAccountOptions{AccountID: testSub, LoginURL: f.URL})
	if err != nil || !res2.Completed {
		t.Fatalf("retry after recovery failed: res=%+v err=%v", res2, err)
	}
	if res2.Steps[2].Status != "skipped" || res2.Steps[3].Status != "ok" {
		t.Fatalf("unexpected retry steps: %+v", res2.Steps)
	}

	// Third call is idempotent (remote returns 404 -> treated as ok).
	res3, err := a.d.DeleteAccountCascade(ctx, DeleteAccountOptions{AccountID: testSub, LoginURL: f.URL})
	if err != nil || !res3.Completed || res3.Steps[3].Status != "ok" || !strings.Contains(res3.Steps[3].Detail, "404") {
		t.Fatalf("idempotent 3rd delete: res=%+v err=%v", res3, err)
	}

	// Concurrent deletion returns ErrAccountDeleting, and checkAssertion refuses admissions while deleting.
	a.d.accountDeleting.Store(true)
	defer a.d.accountDeleting.Store(false)
	if _, err := a.d.DeleteAccountCascade(ctx, DeleteAccountOptions{}); !errors.Is(err, login.ErrAccountDeleting) {
		t.Fatalf("concurrent delete = %v, want ErrAccountDeleting", err)
	}
	if _, err := a.d.checkAssertion(nil, &mesh.View{}); err == nil || !strings.Contains(err.Error(), "deletion is in progress") {
		t.Fatalf("checkAssertion during delete = %v, want deletion in progress error", err)
	}
}
