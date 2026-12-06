package daemon

import (
	"context"
	"crypto/ed25519"
	"crypto/rand"
	"os"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/login"
	"github.com/goat-si/goat/apps/pen/internal/logintest"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relayserver"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
	"github.com/goat-si/goat/apps/pen/internal/state"
)

func TestDaemonRedeemEarlyAccessCodePersistsEntitlementAndConnectsUplink(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
	defer cancel()

	pub, priv, err := ed25519.GenerateKey(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}

	rs := relaytest.New()
	defer rs.Close()

	lt := logintest.New()
	lt.Start()
	defer lt.Close()

	st := shortDir(t)
	id, _, err := st.EnsureIdentity()
	if err != nil {
		t.Fatal(err)
	}
	if err := st.SaveConfig(state.Config{Relay: rs.URL, Name: "a"}); err != nil {
		t.Fatal(err)
	}
	ms, err := mesh.Found(st, id, "a", 1)
	if err != nil {
		t.Fatal(err)
	}
	meshID := ms.View().MeshID

	rs.Relay.Entitlements = &relayserver.EntitlementVerifier{
		Keys:         map[string]ed25519.PublicKey{"k1": pub},
		Issuer:       "https://auth.trygoat.ai",
		ExpectedRoom: meshID,
	}
	rs.Relay.RequireEntitlement = true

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
	done := make(chan error, 1)
	go func() { done <- d.Run(ctx) }()
	<-ready
	t.Cleanup(func() { d.Stop(); <-done })

	tok, err := relayserver.SignEntitlement(priv, "k1", relayserver.Entitlement{
		AccountID:    "acct_ea_daemon_1",
		Room:         meshID,
		Tier:         "free",
		RelayAllowed: true,
		NodeID:       d.NodeID(),
		ExpiresAt:    time.Now().Add(time.Hour).Unix(),
		Issuer:       "https://auth.trygoat.ai",
	})
	if err != nil {
		t.Fatal(err)
	}

	lt.RegisterNode("acct_ea_daemon_1", meshID, id, "a")
	lt.RegisterBearerToken("waitlist-jwt-initial", "acct_ea_daemon_1")
	d.SetLocalAccountState(&LocalAccountState{
		AccountID: "acct_ea_daemon_1",
		LoginURL:  lt.URL,
	})
	d.SetEntitlementToken("waitlist-jwt-initial")
	lt.AddEarlyAccessCode(logintest.EarlyAccessCode{
		Code:        "GOAT-EA01-9999",
		MaxUses:     1,
		Tier:        "free",
		Entitlement: tok,
	})

	// Negative security test: non-loopback plain http:// loginUrl must be refused fail-closed.
	var badReply login.EarlyAccessStatus
	if err := Call(st, Request{
		Op:       "account.early_access.redeem",
		Code:     "GOAT-EA01-9999",
		LoginURL: "http://evil.example",
	}, &badReply); err == nil {
		t.Fatal("account.early_access.redeem accepted cleartext non-loopback http:// loginUrl")
	}

	// Redeem via control socket op "account.early_access.redeem".
	var reply login.EarlyAccessStatus
	if err := Call(st, Request{
		Op:       "account.early_access.redeem",
		Code:     "goat-ea01-9999",
		LoginURL: lt.URL,
	}, &reply); err != nil {
		t.Fatalf("account.early_access.redeem failed: %v", err)
	}
	if reply.Status != "early_access" || !reply.RelayAllowed || reply.Tier != "free" ||
		reply.MaxHosts == nil || *reply.MaxHosts != 3 ||
		reply.MaxPhones == nil || *reply.MaxPhones != 2 ||
		reply.AllowProxy || reply.CapBytes != 200<<30 {
		t.Fatalf("reply = %+v, want free (3 hosts, 2 phones, 200GiB, allowProxy=false)", reply)
	}
	if reply.Entitlement != "" {
		t.Fatal("control socket reply leaked raw entitlement JWT")
	}

	// Daemon persisted the entitlement token (0600) and brought the uplink online under RequireEntitlement=true.
	if err := rs.WaitOnline(ctx, d.NodeID()); err != nil {
		t.Fatalf("uplink did not come online after early-access redeem: %v", err)
	}
	raw, err := os.ReadFile(st.Path(entitlementTokenFile))
	if err != nil || string(raw) != tok {
		t.Fatalf("persisted entitlement.token = %q (err=%v), want signed JWT", string(raw), err)
	}
}
