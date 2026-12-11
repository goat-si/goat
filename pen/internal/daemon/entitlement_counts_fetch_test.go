package daemon

import (
	"context"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/login"
	"github.com/goat-si/goat/apps/pen/internal/logintest"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relayserver"
)

// A sign-in hands the node a fresh entitlement but no host or phone counts (the sign-in, register and account-join
// answers carry none). The refresh loop fetches them once for the account instead of waiting for the token's renewal,
// and does not keep refreshing when the answer has none.
func TestSignedInNodeFetchesSlotCountsOnce(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()
	_, priv := genEntKey(t)
	st := shortDir(t)
	id := identity(t, st, "", "hub")
	ms, err := mesh.Found(st, id, "hub", 1)
	if err != nil {
		t.Fatal(err)
	}
	f := logintest.New()
	f.MinPoll = 0
	f.Start()
	defer f.Close()
	cl := login.New(f.URL)
	start, err := cl.StartWithProvider(ctx, id, "hub", login.ProviderGoogle)
	if err != nil {
		t.Fatal(err)
	}
	if !f.Approve(start.UserCode, login.Account{Sub: "google-sub-counts", AccountID: "acct_counts", Email: "c@example.com", Provider: login.ProviderGoogle}) {
		t.Fatal("approve failed")
	}
	start.Interval = 1
	tok, err := cl.Wait(ctx, id, start)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := cl.RegisterWithResult(ctx, id, tok.Assertion, ms.View().MeshID); err != nil {
		t.Fatal(err)
	}
	sign := func() string {
		now := time.Now()
		ent, err := relayserver.SignEntitlement(priv, "k1", relayserver.Entitlement{AccountID: "acct_counts", NodeID: id.NodeID(),
			Tier: "free", RelayAllowed: true, Scopes: []string{"uplink", "client"}, IssuedAt: now.Unix(),
			ExpiresAt: now.Add(30 * time.Minute).Unix(), Issuer: "https://auth.example"})
		if err != nil {
			t.Fatal(err)
		}
		return ent
	}
	f.SetRefreshEntitlement(func(accountID, nodeID string) (string, int64) {
		return sign(), time.Now().Add(30 * time.Minute).Unix()
	})
	n := startDaemonNoWait(t, ctx, Options{
		Store:                        st,
		EntitlementRefreshMinBackoff: 50 * time.Millisecond,
		EntitlementRefreshMaxBackoff: 200 * time.Millisecond,
	})
	n.d.SetLocalAccountState(&LocalAccountState{AccountID: "acct_counts", LoginURL: f.URL, EntitlementRaw: []byte(sign())})
	waitCondition(t, 5*time.Second, func() bool {
		ea := n.d.AccountStatus().EarlyAccess
		return ea != nil && ea.HostsUsed != nil
	})
	if got := *n.d.AccountStatus().EarlyAccess.HostsUsed; got != 1 {
		t.Fatalf("hostsUsed = %d, want 1", got)
	}
	calls := f.RefreshCalls()
	time.Sleep(600 * time.Millisecond) // discipline-allow: test-fixed-sleep window that must see no extra refresh (absence check, many backoffs long)
	if extra := f.RefreshCalls() - calls; extra != 0 {
		t.Fatalf("refresh loop kept refreshing a valid token after the counts arrived: %d extra calls", extra)
	}
}
