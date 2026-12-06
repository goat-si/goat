package daemon

import (
	"bytes"
	"context"
	"crypto/ed25519"
	"encoding/binary"
	"os"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/login"
	"github.com/goat-si/goat/apps/pen/internal/logintest"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relayserver"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
)

func waitCondition(t *testing.T, timeout time.Duration, pred func() bool) {
	t.Helper()
	deadline := time.Now().Add(timeout)
	for time.Now().Before(deadline) {
		if pred() {
			return
		}
		time.Sleep(25 * time.Millisecond)
	}
	t.Fatalf("condition not satisfied within %v", timeout)
}

func TestEntitlementRefreshMessageMatchesGoatCloudBytes(t *testing.T) {
	const accountID = "acct_c7c1db28c7e8800027425fdb"
	const tsMs uint64 = 1796571281778
	got := login.EntitlementRefreshMessage(accountID, tsMs)

	want := append([]byte("pen-login/1 entitlement-refresh"), accountID...)
	want = binary.BigEndian.AppendUint64(want, tsMs)
	if !bytes.Equal(got, want) {
		t.Fatalf("EntitlementRefreshMessage mismatch:\ngot  %x\nwant %x", got, want)
	}
}

func TestPostRegisterEntitlementReplacesPreRegisterTokenAndUnlocksRelay(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()

	pub, priv := genEntKey(t)
	rs := relaytest.NewUnstarted()
	rs.Relay.Entitlements = &relayserver.EntitlementVerifier{
		ExpectedRoom: "mesh_postreg",
		Keys:         map[string]ed25519.PublicKey{"k1": pub},
		Issuer:       "https://auth.example",
	}
	rs.Relay.RequireEntitlement = true
	rs.Start()
	defer rs.Close()

	st := shortDir(t)
	id := identity(t, st, rs.URL, "hub")
	if _, err := mesh.Found(st, id, "hub", 1); err != nil {
		t.Fatal(err)
	}

	// Pre-register fail-closed JWT returned by /v1/device/token (relayAllowed: false).
	preRegTok, err := relayserver.SignEntitlement(priv, "k1", relayserver.Entitlement{
		Room:         "mesh_postreg",
		AccountID:    "acct_ultra_hub",
		JTI:          "jti_prereg",
		NodeID:       id.NodeID(),
		Scopes:       []string{"account"},
		Tier:         "ultra",
		RelayAllowed: false,
		IssuedAt:     time.Now().Unix(),
		ExpiresAt:    time.Now().Add(30 * time.Minute).Unix(),
		Issuer:       "https://auth.example",
	})
	if err != nil {
		t.Fatal(err)
	}

	// Post-register relay-authorized JWT returned by POST /v1/mesh/register (relayAllowed: true).
	postRegTok, err := relayserver.SignEntitlement(priv, "k1", relayserver.Entitlement{
		Room:         "mesh_postreg",
		AccountID:    "acct_ultra_hub",
		JTI:          "jti_postreg",
		NodeID:       id.NodeID(),
		Scopes:       []string{"uplink", "client"},
		Tier:         "ultra",
		RelayAllowed: true,
		CapBytes:     0,
		IssuedAt:     time.Now().Unix(),
		ExpiresAt:    time.Now().Add(30 * time.Minute).Unix(),
		Issuer:       "https://auth.example",
	})
	if err != nil {
		t.Fatal(err)
	}

	f := logintest.New()
	f.MinPoll = 0
	f.Start()
	defer f.Close()
	f.SetEntitlement(preRegTok)
	f.SetRegisterEntitlement(postRegTok)

	n := startDaemonNoWait(t, ctx, Options{Store: st, ZeroRelayAnonymous: true})

	// Step 1: start device login
	var startRes AccountLoginResult
	if err := Call(st, Request{Op: "account.login", Provider: login.ProviderGoogle, LoginURL: f.URL}, &startRes); err != nil {
		t.Fatalf("account.login start: %v", err)
	}
	if !f.Approve(startRes.UserCode, login.Account{
		Sub:       "google-sub-1",
		AccountID: "acct_ultra_hub",
		Email:     "jun@lidgeai.com",
		Provider:  login.ProviderGoogle,
	}) {
		t.Fatalf("approve userCode %q failed", startRes.UserCode)
	}

	// Step 2: complete login -> RegisterWithResult MUST replace preRegTok with postRegTok!
	var completeRes AccountLoginResult
	if err := Call(st, Request{
		Op:         "account.login.complete",
		Provider:   login.ProviderGoogle,
		LoginURL:   f.URL,
		DeviceCode: startRes.DeviceCode,
		UserCode:   startRes.UserCode,
		Interval:   1,
		ExpiresIn:  60,
	}, &completeRes); err != nil {
		t.Fatalf("account.login.complete: %v", err)
	}

	if got := n.d.entitlementToken(); got != postRegTok {
		t.Fatalf("daemon kept stale pre-register entitlement instead of post-register token")
	}
	diskRaw, err := os.ReadFile(st.Path(entitlementTokenFile))
	if err != nil {
		t.Fatalf("read entitlement.token: %v", err)
	}
	if strings.TrimSpace(string(diskRaw)) != postRegTok {
		t.Fatalf("entitlement.token on disk does not contain post-register token")
	}
	if completeRes.EarlyAccess == nil || completeRes.EarlyAccess.Tier != "ultra" || !completeRes.EarlyAccess.RelayAllowed || completeRes.EarlyAccess.MaxHosts != 100 || completeRes.EarlyAccess.AllowProxy {
		t.Fatalf("unexpected completeRes.EarlyAccess: %+v", completeRes.EarlyAccess)
	}
	acctSt := n.d.AccountStatus()
	if acctSt.EarlyAccess == nil || acctSt.EarlyAccess.Tier != "ultra" || !acctSt.EarlyAccess.RelayAllowed {
		t.Fatalf("unexpected AccountStatus.EarlyAccess: %+v", acctSt.EarlyAccess)
	}

	// Uplink MUST come online cleanly against RequireEntitlement=true relay (no 403!).
	waitCondition(t, 8*time.Second, func() bool {
		return n.d.status().Uplink == "up"
	})
}

func TestEntitlementRefreshLoopHealsRejectedAndExpiringTokens(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()

	pub, priv := genEntKey(t)
	rs := relaytest.NewUnstarted()
	rs.Relay.Entitlements = &relayserver.EntitlementVerifier{
		ExpectedRoom: "mesh_refresh",
		Keys:         map[string]ed25519.PublicKey{"k1": pub},
		Issuer:       "https://auth.example",
	}
	rs.Relay.RequireEntitlement = true
	rs.Start()
	defer rs.Close()

	st := shortDir(t)
	id := identity(t, st, rs.URL, "hub")
	ms, err := mesh.Found(st, id, "hub", 1)
	if err != nil {
		t.Fatal(err)
	}
	meshID := ms.View().MeshID

	f := logintest.New()
	f.MinPoll = 0
	f.Start()
	defer f.Close()

	// Register node in logintest registry so /v1/entitlement/refresh PoP accepts it.
	cl := login.New(f.URL)
	start, err := cl.StartWithProvider(ctx, id, "hub", login.ProviderGoogle)
	if err != nil {
		t.Fatal(err)
	}
	if !f.Approve(start.UserCode, login.Account{
		Sub:       "google-sub-refresh",
		AccountID: "acct_refresh_01",
		Email:     "jun@lidgeai.com",
		Provider:  login.ProviderGoogle,
	}) {
		t.Fatal("approve failed")
	}
	start.Interval = 1
	tok, err := cl.Wait(ctx, id, start)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := cl.RegisterWithResult(ctx, id, tok.Assertion, meshID); err != nil {
		t.Fatal(err)
	}

	// Initial token: stale pre-register (relayAllowed: false) -> relay rejects with 403!
	staleTok, err := relayserver.SignEntitlement(priv, "k1", relayserver.Entitlement{
		Room:         "mesh_refresh",
		AccountID:    "acct_refresh_01",
		JTI:          "jti_stale",
		NodeID:       id.NodeID(),
		Scopes:       []string{"account"},
		Tier:         "ultra",
		RelayAllowed: false,
		IssuedAt:     time.Now().Add(-35 * time.Minute).Unix(),
		ExpiresAt:    time.Now().Add(-5 * time.Minute).Unix(),
		Issuer:       "https://auth.example",
	})
	if err != nil {
		t.Fatal(err)
	}

	// First refresh returns a short-lived valid token (exp = now + 2s) to ALSO prove proactive refresh!
	shortExp := time.Now().Add(2 * time.Second).Unix()
	refreshedTok1, err := relayserver.SignEntitlement(priv, "k1", relayserver.Entitlement{
		Room:         "mesh_refresh",
		AccountID:    "acct_refresh_01",
		JTI:          "jti_ref1",
		NodeID:       id.NodeID(),
		Scopes:       []string{"uplink", "client"},
		Tier:         "ultra",
		RelayAllowed: true,
		IssuedAt:     time.Now().Unix(),
		ExpiresAt:    shortExp,
		Issuer:       "https://auth.example",
	})
	if err != nil {
		t.Fatal(err)
	}
	longExp := time.Now().Add(30 * time.Minute).Unix()
	refreshedTok2, err := relayserver.SignEntitlement(priv, "k1", relayserver.Entitlement{
		Room:         "mesh_refresh",
		AccountID:    "acct_refresh_01",
		JTI:          "jti_ref2",
		NodeID:       id.NodeID(),
		Scopes:       []string{"uplink", "client"},
		Tier:         "ultra",
		RelayAllowed: true,
		IssuedAt:     time.Now().Unix(),
		ExpiresAt:    longExp,
		Issuer:       "https://auth.example",
	})
	if err != nil {
		t.Fatal(err)
	}

	var calls atomic.Int32
	f.SetRefreshEntitlement(func(accountID, nodeID string) (string, int64) {
		if accountID != "acct_refresh_01" || nodeID != id.NodeID() {
			return "", 0
		}
		if calls.Add(1) == 1 {
			return refreshedTok1, shortExp
		}
		return refreshedTok2, longExp
	})

	n := startDaemonNoWait(t, ctx, Options{
		Store:                        st,
		ZeroRelayAnonymous:           true,
		EntitlementRefreshMinBackoff: 50 * time.Millisecond,
		EntitlementRefreshMaxBackoff: 200 * time.Millisecond,
		EntitlementRefreshLead:       1500 * time.Millisecond,
	})
	n.d.SetLocalAccountState(&LocalAccountState{
		AccountID:      "acct_refresh_01",
		Provider:       login.ProviderGoogle,
		LoginURL:       f.URL,
		EntitlementRaw: []byte(staleTok),
	})

	// 1. Refresh loop heals stale/403 token -> transitions to refreshedTok1 -> then proactively
	//    rotates to refreshedTok2 before shortExp!
	waitCondition(t, 8*time.Second, func() bool {
		return f.RefreshCalls() >= 2 && n.d.entitlementToken() == refreshedTok2 && n.d.status().Uplink == "up"
	})

	diskRaw, err := os.ReadFile(st.Path(entitlementTokenFile))
	if err != nil {
		t.Fatalf("read entitlement.token: %v", err)
	}
	if strings.TrimSpace(string(diskRaw)) != refreshedTok2 {
		t.Fatalf("entitlement.token on disk not updated to refreshedTok2")
	}
	if ea := n.d.AccountStatus().EarlyAccess; ea == nil || ea.Tier != "ultra" || !ea.RelayAllowed {
		t.Fatalf("unexpected AccountStatus.EarlyAccess after refresh: %+v", ea)
	}
}

func TestEntitlementRefreshWaitlistBacksOffAndMeshBoundNilLocalAcctInstallsToken(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()

	pub, priv := genEntKey(t)
	rs := relaytest.NewUnstarted()
	rs.Relay.Entitlements = &relayserver.EntitlementVerifier{
		ExpectedRoom: "mesh_waitlist_backoff",
		Keys:         map[string]ed25519.PublicKey{"k1": pub},
		Issuer:       "https://auth.example",
	}
	rs.Relay.RequireEntitlement = true
	rs.Start()
	defer rs.Close()

	st := shortDir(t)
	id := identity(t, st, rs.URL, "hub")
	ms, err := mesh.Found(st, id, "hub", 1)
	if err != nil {
		t.Fatal(err)
	}
	meshID := ms.View().MeshID

	f := logintest.New()
	f.MinPoll = 0
	f.Start()
	defer f.Close()

	cl := login.New(f.URL)
	start, err := cl.StartWithProvider(ctx, id, "hub", login.ProviderGoogle)
	if err != nil {
		t.Fatal(err)
	}
	if !f.Approve(start.UserCode, login.Account{
		Sub:       "google-sub-wl",
		AccountID: "acct_wl_01",
		Email:     "waitlist@example.com",
		Provider:  login.ProviderGoogle,
	}) {
		t.Fatal("approve failed")
	}
	start.Interval = 1
	tok, err := cl.Wait(ctx, id, start)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := cl.RegisterWithResult(ctx, id, tok.Assertion, meshID); err != nil {
		t.Fatal(err)
	}

	// Bind account directly in mesh.json with NO local account_state.json (d.localAcct == nil, P1-ONB1-2).
	if _, err := ms.Append(id, mesh.TypeAccount, time.Now().UnixMilli(), mesh.Fields{
		Bind: &mesh.Account{
			LoginURL:  f.URL,
			LoginKey:  mesh.LoginKey{Kid: tok.LoginKey.Kid, Pub: tok.LoginKey.Pub},
			Sub:       tok.Account.Sub,
			AccountID: "acct_wl_01",
			Provider:  login.ProviderGoogle,
		},
	}); err != nil {
		t.Fatal(err)
	}

	var seq atomic.Int64
	f.SetRefreshEntitlement(func(accountID, nodeID string) (string, int64) {
		n := seq.Add(1)
		exp := time.Now().Add(30 * time.Minute).Unix()
		wt, err := relayserver.SignEntitlement(priv, "k1", relayserver.Entitlement{
			Room:         "mesh_waitlist_backoff",
			AccountID:    accountID,
			JTI:          "jti_wl_" + time.Duration(n).String(),
			NodeID:       nodeID,
			Scopes:       []string{"account"},
			Tier:         "waitlist",
			RelayAllowed: false,
			IssuedAt:     time.Now().Unix(),
			ExpiresAt:    exp,
			Issuer:       "https://auth.example",
		})
		if err != nil {
			return "", 0
		}
		return wt, exp
	})

	n := startDaemonNoWait(t, ctx, Options{
		Store:                        st,
		ZeroRelayAnonymous:           true,
		EntitlementRefreshMinBackoff: 80 * time.Millisecond,
		EntitlementRefreshMaxBackoff: 640 * time.Millisecond,
	})

	// P1-ONB1-2: mesh-bound daemon with nil localAcct MUST install the refreshed token!
	waitCondition(t, 4*time.Second, func() bool {
		return f.RefreshCalls() >= 1 && n.d.entitlementToken() != ""
	})
	if ea := n.d.AccountStatus().EarlyAccess; ea == nil || ea.Tier != "waitlist" || ea.RelayAllowed {
		t.Fatalf("expected waitlist EarlyAccess, got %+v", ea)
	}

	// P2-ONB1-3: Waitlist must back off exponentially (80ms -> 160ms -> 320ms -> 640ms), NOT spin at 80ms!
	// Over 500ms, exponential backoff allows at most 3 more calls (vs ~6 at flat 80ms).
	before := f.RefreshCalls()
	time.Sleep(500 * time.Millisecond)
	delta := f.RefreshCalls() - before
	if delta > 3 {
		t.Fatalf("waitlist refresh spun without exponential backoff: %d calls in 500ms (want <= 3)", delta)
	}
}
