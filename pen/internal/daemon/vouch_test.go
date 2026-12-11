package daemon

import (
	"context"
	"crypto/ed25519"
	"encoding/base64"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/relayserver"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
	"github.com/goat-si/goat/apps/pen/internal/state"
)

func TestSignedInLeaderVouchesInviteMember(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a := founder(t, ctx, rs, "leader", nil)
	tok := a.invite(t, time.Minute)
	st := shortDir(t)
	id := identity(t, st, rs.URL, "member")
	joined, err := Join(ctx, st, id, tok, "member")
	if err != nil {
		t.Fatal(err)
	}
	if err := joined.Save(); err != nil {
		t.Fatal(err)
	}
	b := startDaemonNoWait(t, ctx, Options{Store: st, MDNSDisabled: true, ZeroRelayAnonymous: true, EntitlementRefreshMinBackoff: 50 * time.Millisecond, EntitlementRefreshMaxBackoff: 100 * time.Millisecond})
	eventually(t, 10*time.Second, "member version missing", func() bool { a.d.mu.Lock(); defer a.d.mu.Unlock(); return a.d.versions[noiseText(b.id)] != "" })
	f := loginFake(t)
	f.SetMaxHosts(testSub, 1)
	f.RegisterNode(testSub, a.d.view().MeshID, a.id, "leader")
	bindTo(t, a, f, f.Key())
	token := "header." + base64.RawURLEncoding.EncodeToString([]byte(`{"tier":"free","relayAllowed":true}`)) + ".sig"
	a.d.SetLocalAccountState(&LocalAccountState{AccountID: testSub, LoginURL: f.URL, EntitlementRaw: []byte(token)})
	eventually(t, 3*time.Second, "vouch limit not recorded", func() bool {
		status := a.d.AccountStatus().MeshVouch
		return status != nil && status.LimitReached == 1
	})
	f.SetMaxHosts(testSub, 2)
	a.d.vouchViewChanged.Store(true)
	a.d.pokeVouch()
	eventually(t, 3*time.Second, "member was not vouched", func() bool { _, members := f.Registry(testSub); return len(members) == 2 })
	eventually(t, 3*time.Second, "vouch was not persisted", func() bool {
		var state meshVouchFile
		ok, _ := a.st.ReadJSON(meshVouchFileName, &state)
		return ok && state.Nodes[b.id.NodeID()].State == "vouched"
	})
	var revoke map[string]any
	if err := Call(a.st, Request{Op: "revoke", Subject: ident.B64.EncodeToString(b.id.SignPub)}, &revoke); err != nil {
		t.Fatal(err)
	}
	select {
	case node := <-f.Forgotten():
		if node != b.id.NodeID() {
			t.Fatalf("forgot %s", node)
		}
	case <-ctx.Done():
		t.Fatal("vouched member was not forgotten")
	}
	if _, nodes := f.Registry(testSub); len(nodes) != 1 {
		t.Fatalf("registry still contains %d hosts", len(nodes))
	}
	if _, err := a.d.AccountLogout(); err != nil {
		t.Fatal(err)
	}
	var after meshVouchFile
	if _, err := a.st.ReadJSON(meshVouchFileName, &after); err != nil {
		t.Fatal(err)
	}
	if after.AccountID != "" || len(after.Nodes) != 0 {
		t.Fatalf("logout left vouches: %+v", after)
	}
}

func TestVouchedInviteMemberConnectsStrictEntitledRelay(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	bootstrap := relaytest.New()
	defer bootstrap.Close()
	a := founder(t, ctx, bootstrap, "leader", nil)
	f := loginFake(t)
	f.RegisterNode(testSub, a.d.view().MeshID, a.id, "leader")
	bindTo(t, a, f, f.Key())
	pub, priv := genEntKey(t)
	strict := relaytest.NewUnstarted()
	strict.Relay.RequireEntitlement = true
	strict.Relay.Entitlements = &relayserver.EntitlementVerifier{Keys: map[string]ed25519.PublicKey{"k1": pub}, Issuer: f.URL}
	strict.Start()
	defer strict.Close()
	mint := func(nodeID string) string {
		now := time.Now()
		tok, err := relayserver.SignEntitlement(priv, "k1", relayserver.Entitlement{AccountID: testSub, NodeID: nodeID, Scopes: []string{"uplink", "client"}, Tier: "free", RelayAllowed: true, Issuer: f.URL, IssuedAt: now.Unix(), ExpiresAt: now.Add(time.Hour).Unix()})
		if err != nil {
			t.Fatal(err)
		}
		return tok
	}
	invite := a.invite(t, time.Minute)
	st := shortDir(t)
	id := identity(t, st, bootstrap.URL, "member")
	joined, err := Join(ctx, st, id, invite, "member")
	if err != nil {
		t.Fatal(err)
	}
	if err := joined.Save(); err != nil {
		t.Fatal(err)
	}
	if err := st.SaveConfig(state.Config{Relays: []string{strict.URL}, Name: "member"}); err != nil {
		t.Fatal(err)
	}
	leaderToken, memberToken := mint(a.id.NodeID()), mint(id.NodeID())
	f.SetRefreshEntitlement(func(account, nodeID string) (string, int64) {
		if nodeID == id.NodeID() {
			return memberToken, time.Now().Add(time.Hour).Unix()
		}
		return leaderToken, time.Now().Add(time.Hour).Unix()
	})
	b := startDaemonNoWait(t, ctx, Options{Store: st, MDNSDisabled: true, StrictRelayEntitlement: true, ZeroRelayAnonymous: true, EntitlementRefreshMinBackoff: 50 * time.Millisecond, EntitlementRefreshMaxBackoff: 100 * time.Millisecond})
	if strict.Online(id.NodeID()) || b.d.allowRelayUplinks() {
		t.Fatal("strict relay admitted a member without entitlement")
	}
	a.d.SetLocalAccountState(&LocalAccountState{AccountID: testSub, LoginURL: f.URL, EntitlementRaw: []byte(leaderToken)})
	if err := strict.WaitOnline(ctx, id.NodeID()); err != nil {
		t.Fatalf("vouched member did not connect: %v", err)
	}
	if !b.d.allowRelayUplinks() {
		t.Fatal("vouched member has no allowed entitlement")
	}
	eventually(t, 3*time.Second, "refreshed host count missing", func() bool {
		ea := b.d.AccountStatus().EarlyAccess
		return ea != nil && ea.HostsUsed != nil && *ea.HostsUsed == 2
	})
}

func TestBoundInviteMemberRefreshesAfterVouch(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a := founder(t, ctx, rs, "leader", nil)
	tok := a.invite(t, time.Minute)
	st := shortDir(t)
	id := identity(t, st, rs.URL, "member")
	joined, err := Join(ctx, st, id, tok, "member")
	if err != nil {
		t.Fatal(err)
	}
	if err := joined.Save(); err != nil {
		t.Fatal(err)
	}
	b := startDaemonNoWait(t, ctx, Options{Store: st, MDNSDisabled: true, ZeroRelayAnonymous: true, EntitlementRefreshMinBackoff: 50 * time.Millisecond, EntitlementRefreshMaxBackoff: 100 * time.Millisecond})
	eventually(t, 10*time.Second, "member version missing", func() bool { a.d.mu.Lock(); defer a.d.mu.Unlock(); return a.d.versions[noiseText(b.id)] != "" })
	f := loginFake(t)
	f.RegisterNode(testSub, a.d.view().MeshID, a.id, "leader")
	token := "header." + base64.RawURLEncoding.EncodeToString([]byte(`{"tier":"free","relayAllowed":true}`)) + ".sig"
	f.SetRefreshEntitlement(func(accountID, nodeID string) (string, int64) { return token, time.Now().Add(time.Hour).Unix() })
	bindTo(t, a, f, f.Key())
	eventually(t, 10*time.Second, "binding did not reach member", func() bool { return b.d.view().Account != nil })
	a.d.SetLocalAccountState(&LocalAccountState{AccountID: testSub, LoginURL: f.URL, EntitlementRaw: []byte(token)})
	eventually(t, 3*time.Second, "member was not vouched", func() bool { _, members := f.Registry(testSub); return len(members) == 2 })
	eventually(t, 15*time.Second, "bound member did not refresh", func() bool { return b.d.entitlementToken() == token })
	b.d.mu.Lock()
	memberOnly := b.d.localAcct != nil && b.d.localAcct.MeshVouched
	b.d.mu.Unlock()
	if !memberOnly {
		t.Fatal("mesh-vouched member was treated as an independently signed-in voucher")
	}
}
