package daemon

import (
	"context"
	"crypto/ed25519"
	"encoding/base64"
	"fmt"
	"net/http"
	"net/http/httptest"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/login"
	"github.com/goat-si/goat/apps/pen/internal/relayserver"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
	"github.com/goat-si/goat/apps/pen/internal/state"
)

func TestForgetQueuedDuringForgetSurvivesCompletion(t *testing.T) {
	b, err := loadForgets(shortDir(t))
	if err != nil {
		t.Fatal(err)
	}
	f := PendingForget{NodeID: "member", LoginURL: "https://login.example"}
	if err := b.add([]PendingForget{f}); err != nil {
		t.Fatal(err)
	}
	if err := b.add([]PendingForget{f}); err != nil {
		t.Fatal(err)
	}
	if err := b.done(f); err != nil {
		t.Fatal(err)
	}
	if len(b.pending()) != 1 {
		t.Fatal("forget queued during the first request was lost")
	}
}

func TestVouchRemovalRaceQueuesAnotherForget(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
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
	b := startDaemonNoWait(t, ctx, Options{Store: st, MDNSDisabled: true})
	eventually(t, 10*time.Second, "member version missing", func() bool { a.d.mu.Lock(); defer a.d.mu.Unlock(); return a.d.versions[noiseText(b.id)] != "" })
	f := loginFake(t)
	clk := &clock{}
	clk.ms.Store(time.Now().UnixMilli())
	f.SetNow(clk.now)
	f.RegisterNode(testSub, a.d.view().MeshID, a.id, "leader")
	bindTo(t, a, f, f.Key())
	hookDone := make(chan error, 1)
	a.d.afterVouch = func(nodeID string) {
		var journal meshVouchFile
		if _, err := a.st.ReadJSON(meshVouchFileName, &journal); err != nil || journal.Nodes[nodeID].State != "sending" {
			hookDone <- fmt.Errorf("vouch was sent without durable sending record: %+v, %v", journal.Nodes[nodeID], err)
			return
		}
		var result map[string]any
		if err := Call(a.st, Request{Op: "revoke", Subject: ident.B64.EncodeToString(id.SignPub)}, &result); err != nil {
			hookDone <- err
			return
		}
		select {
		case <-f.Forgotten():
		case <-ctx.Done():
			hookDone <- ctx.Err()
			return
		}
		// Model the successful request taking effect after the first forget.
		f.RegisterNode(testSub, a.d.view().MeshID, id, "member")
		hookDone <- nil
	}
	token := "header." + base64.RawURLEncoding.EncodeToString([]byte(`{"tier":"free","relayAllowed":true}`)) + ".sig"
	a.d.SetLocalAccountState(&LocalAccountState{AccountID: testSub, LoginURL: f.URL, EntitlementRaw: []byte(token)})
	select {
	case err := <-hookDone:
		if err != nil {
			t.Fatal(err)
		}
	case <-ctx.Done():
		t.Fatal("vouch hook did not run")
	}
	select {
	case <-f.Forgotten():
	case <-time.After(2 * time.Second):
		t.Fatal("late vouch was not forgotten")
	}
	if _, nodes := f.Registry(testSub); len(nodes) != 1 {
		t.Fatalf("registry still has %d hosts", len(nodes))
	}
	a.d.vouchMu.Lock()
	entry := a.d.vouchState.Nodes[id.NodeID()]
	a.d.vouchMu.Unlock()
	if entry.State == "vouched" {
		t.Fatal("removed member recorded as vouched")
	}
}

func TestVouchReconcilesAfterSixHours(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	clk := &clock{}
	clk.ms.Store(time.Now().UnixMilli())
	a := founder(t, ctx, rs, "leader", clk)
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
	b := startDaemonNoWait(t, ctx, Options{Store: st, MDNSDisabled: true})
	eventually(t, 10*time.Second, "member version missing", func() bool { a.d.mu.Lock(); defer a.d.mu.Unlock(); return a.d.versions[noiseText(b.id)] != "" })
	f := loginFake(t)
	f.SetNow(clk.now)
	f.RegisterNode(testSub, a.d.view().MeshID, a.id, "leader")
	bindTo(t, a, f, f.Key())
	token := "header." + base64.RawURLEncoding.EncodeToString([]byte(`{"tier":"free","relayAllowed":true}`)) + ".sig"
	a.d.SetLocalAccountState(&LocalAccountState{AccountID: testSub, LoginURL: f.URL, EntitlementRaw: []byte(token)})
	eventually(t, 3*time.Second, "member was not vouched", func() bool { _, nodes := f.Registry(testSub); return len(nodes) == 2 })
	eventually(t, 3*time.Second, "vouch was not recorded", func() bool {
		a.d.vouchMu.Lock()
		defer a.d.vouchMu.Unlock()
		return a.d.vouchState.Nodes[id.NodeID()].State == "vouched"
	})
	if err := login.New(f.URL).Forget(ctx, a.id, id.NodeID(), clk.now()); err != nil {
		t.Fatal(err)
	}
	clk.advance(6*time.Hour + time.Millisecond)
	if _, failed, _ := a.d.vouchMembers(ctx, false, ""); failed {
		t.Fatal("reconciliation failed")
	}
	if _, nodes := f.Registry(testSub); len(nodes) != 2 {
		t.Fatalf("reconciliation left %d hosts", len(nodes))
	}
}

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

func vouchEntitlement(t *testing.T, priv ed25519.PrivateKey, issuer, nodeID string) string {
	t.Helper()
	now := time.Now()
	tok, err := relayserver.SignEntitlement(priv, "k1", relayserver.Entitlement{AccountID: testSub, NodeID: nodeID, Scopes: []string{"uplink", "client"}, Tier: "free", RelayAllowed: true, Issuer: issuer, IssuedAt: now.Unix(), ExpiresAt: now.Add(time.Hour).Unix()})
	if err != nil {
		t.Fatal(err)
	}
	return tok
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
	leaderToken := vouchEntitlement(t, priv, f.URL, a.id.NodeID())
	memberToken := vouchEntitlement(t, priv, f.URL, id.NodeID())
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
	// The leader can refresh before pushing the binding. Allow anonymous bootstrap,
	// then verify the node-specific tokens used by both the push and uplink redials.
	f := loginFake(t)
	pub, priv := genEntKey(t)
	rs := relaytest.NewUnstarted()
	rs.Relay.Entitlements = &relayserver.EntitlementVerifier{Keys: map[string]ed25519.PublicKey{"k1": pub}, Issuer: f.URL}
	rs.Start()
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
	f.RegisterNode(testSub, a.d.view().MeshID, a.id, "leader")
	leaderToken := vouchEntitlement(t, priv, f.URL, a.id.NodeID())
	memberToken := vouchEntitlement(t, priv, f.URL, id.NodeID())
	f.SetRefreshEntitlement(func(accountID, nodeID string) (string, int64) {
		if nodeID == id.NodeID() {
			return memberToken, time.Now().Add(time.Hour).Unix()
		}
		return leaderToken, time.Now().Add(time.Hour).Unix()
	})
	bindTo(t, a, f, f.Key())
	eventually(t, 10*time.Second, "binding did not reach member", func() bool { return b.d.view().Account != nil })
	a.d.SetLocalAccountState(&LocalAccountState{AccountID: testSub, LoginURL: f.URL, EntitlementRaw: []byte(leaderToken)})
	eventually(t, 3*time.Second, "member was not vouched", func() bool { _, members := f.Registry(testSub); return len(members) == 2 })
	eventually(t, 15*time.Second, "bound member did not refresh", func() bool { return b.d.entitlementToken() == memberToken })
	b.d.mu.Lock()
	memberOnly := b.d.localAcct != nil && b.d.localAcct.MeshVouched
	b.d.mu.Unlock()
	if !memberOnly {
		t.Fatal("mesh-vouched member was treated as an independently signed-in voucher")
	}
}

func TestVouchForgottenWaitsDespiteViewChange(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	clk := &clock{}
	clk.ms.Store(time.Now().UnixMilli())
	a := founder(t, ctx, rs, "leader", clk)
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
	b := startDaemonNoWait(t, ctx, Options{Store: st, MDNSDisabled: true})
	eventually(t, 10*time.Second, "member missing", func() bool { a.d.mu.Lock(); defer a.d.mu.Unlock(); return a.d.versions[noiseText(b.id)] != "" })
	f := loginFake(t)
	f.SetNow(clk.now)
	f.RegisterNode(testSub, a.d.view().MeshID, a.id, "leader")
	bindTo(t, a, f, f.Key())
	if err := login.New(f.URL).Forget(ctx, a.id, id.NodeID(), clk.now()); err != nil {
		t.Fatal(err)
	}
	token := "header." + base64.RawURLEncoding.EncodeToString([]byte(`{"tier":"free","relayAllowed":true}`)) + ".sig"
	a.d.mu.Lock()
	a.d.localAcct = &LocalAccountState{AccountID: testSub, LoginURL: f.URL, EntitlementRaw: []byte(token)}
	a.d.mu.Unlock()
	if _, failed, _ := a.d.vouchMembers(ctx, false, ""); failed {
		t.Fatal("forgotten should not fail the pass")
	}
	a.d.vouchMu.Lock()
	first := a.d.vouchState.Nodes[id.NodeID()]
	a.d.vouchMu.Unlock()
	if first.State != "forgotten" {
		t.Fatalf("state = %+v, want forgotten", first)
	}
	clk.advance(9 * time.Minute)
	if _, failed, _ := a.d.vouchMembers(ctx, true, ""); failed {
		t.Fatal("early retry failed")
	}
	a.d.vouchMu.Lock()
	second := a.d.vouchState.Nodes[id.NodeID()]
	a.d.vouchMu.Unlock()
	if second != first {
		t.Fatalf("view change retried too early: %+v -> %+v", first, second)
	}
	clk.advance(time.Minute)
	if _, failed, _ := a.d.vouchMembers(ctx, true, ""); failed {
		t.Fatal("retry failed")
	}
	a.d.vouchMu.Lock()
	second = a.d.vouchState.Nodes[id.NodeID()]
	a.d.vouchMu.Unlock()
	if second.State != "forgotten" || second.At == first.At {
		t.Fatalf("ten-minute retry missing: %+v", second)
	}
	clk.advance(30 * time.Minute)
	if _, failed, _ := a.d.vouchMembers(ctx, false, ""); failed {
		t.Fatal("vouch after fence failed")
	}
	a.d.vouchMu.Lock()
	last := a.d.vouchState.Nodes[id.NodeID()]
	a.d.vouchMu.Unlock()
	if last.State != "vouched" {
		t.Fatalf("state after fence = %+v", last)
	}
}

func TestVouchInterruptedAfterCommitForgetsRemovedMember(t *testing.T) {
	for _, mode := range []string{"lost_reply", "rotated_token", "logout"} {
		t.Run(mode, func(t *testing.T) {
			ctx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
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
			b := startDaemonNoWait(t, ctx, Options{Store: st, MDNSDisabled: true})
			eventually(t, 10*time.Second, "member missing", func() bool { a.d.mu.Lock(); defer a.d.mu.Unlock(); return a.d.versions[noiseText(b.id)] != "" })
			f := loginFake(t)
			f.RegisterNode(testSub, a.d.view().MeshID, a.id, "leader")
			hook := make(chan error, 1)
			proxy := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
				if r.URL.Path != "/v1/mesh/vouch" {
					f.ServeHTTP(w, r)
					return
				}
				rec := httptest.NewRecorder()
				f.ServeHTTP(rec, r)
				if rec.Code != http.StatusOK {
					w.WriteHeader(rec.Code)
					_, _ = w.Write(rec.Body.Bytes())
					return
				}
				var response map[string]any
				if err := Call(a.st, Request{Op: "revoke", Subject: ident.B64.EncodeToString(id.SignPub)}, &response); err != nil {
					hook <- err
					w.WriteHeader(500)
					return
				}
				select {
				case <-f.Forgotten():
				case <-ctx.Done():
					hook <- ctx.Err()
					w.WriteHeader(500)
					return
				}
				// The committed request reaches the registry after the initial forget.
				f.RegisterNode(testSub, a.d.view().MeshID, id, "member")
				if mode == "logout" {
					if _, err := a.d.AccountLogout(); err != nil {
						hook <- err
						w.WriteHeader(500)
						return
					}
				}
				if mode == "rotated_token" {
					a.d.mu.Lock()
					a.d.localAcct.EntitlementRaw = append(a.d.localAcct.EntitlementRaw, 'x')
					a.d.mu.Unlock()
				}
				hook <- nil
				if mode == "lost_reply" {
					w.WriteHeader(http.StatusServiceUnavailable)
					return
				}
				w.WriteHeader(rec.Code)
				_, _ = w.Write(rec.Body.Bytes())
			}))
			defer proxy.Close()
			f.URL = proxy.URL
			bindTo(t, a, f, f.Key())
			token := "header." + base64.RawURLEncoding.EncodeToString([]byte(`{"tier":"free","relayAllowed":true}`)) + ".sig"
			a.d.mu.Lock()
			a.d.localAcct = &LocalAccountState{AccountID: testSub, LoginURL: f.URL, EntitlementRaw: []byte(token)}
			a.d.mu.Unlock()
			a.d.vouchMembers(ctx, false, "")
			if err := <-hook; err != nil {
				t.Fatal(err)
			}
			if _, failed, _ := a.d.vouchMembers(ctx, false, ""); failed {
				t.Fatal("reconciliation failed")
			}
			eventually(t, 3*time.Second, "committed member not forgotten", func() bool { _, nodes := f.Registry(testSub); return len(nodes) == 1 })
		})
	}
}

// TestVouchPassesNeverOverlapAnInFlightRequest forces the interleaving behind a CI failure: while one pass's vouch is
// in flight, the member is removed and the daemon's own loop wakes. A second pass must not reconcile around the
// in-flight request: its early forget lands before the request commits, and once the "sending" entry is gone a
// sign-out also clears the journal's account, so nothing forgets the committed registration.
func TestVouchPassesNeverOverlapAnInFlightRequest(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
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
	b := startDaemonNoWait(t, ctx, Options{Store: st, MDNSDisabled: true})
	eventually(t, 10*time.Second, "member missing", func() bool { a.d.mu.Lock(); defer a.d.mu.Unlock(); return a.d.versions[noiseText(b.id)] != "" })
	f := loginFake(t)
	f.RegisterNode(testSub, a.d.view().MeshID, a.id, "leader")
	until := func(d time.Duration, ok func() bool) bool {
		tick := time.NewTicker(10 * time.Millisecond)
		defer tick.Stop()
		end := time.After(d)
		for !ok() {
			select {
			case <-tick.C:
			case <-end:
				return ok()
			}
		}
		return true
	}
	hook := make(chan error, 1)
	proxy := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path != "/v1/mesh/vouch" {
			f.ServeHTTP(w, r)
			return
		}
		rec := httptest.NewRecorder()
		f.ServeHTTP(rec, r)
		fail := func(err error) { hook <- err; w.WriteHeader(500) }
		if rec.Code != http.StatusOK {
			fail(fmt.Errorf("vouch answered %d", rec.Code))
			return
		}
		var response map[string]any
		if err := Call(a.st, Request{Op: "revoke", Subject: ident.B64.EncodeToString(id.SignPub)}, &response); err != nil {
			fail(err)
			return
		}
		select {
		case <-f.Forgotten():
		case <-ctx.Done():
			fail(ctx.Err())
			return
		}
		// Wake the daemon's loop while this request is in flight. Before the fix its pass reconciled at once,
		// dropping this request's "sending" entry and queuing a forget of the absent member.
		a.d.vouchViewChanged.Store(true)
		a.d.pokeVouch()
		until(2*time.Second, func() bool {
			a.d.vouchMu.Lock()
			defer a.d.vouchMu.Unlock()
			_, ok := a.d.vouchState.Nodes[id.NodeID()]
			return !ok
		})
		// Let every queued forget reach the registry before this request's registration does.
		if !until(10*time.Second, func() bool { return len(a.d.forgets.pending()) == 0 }) {
			fail(fmt.Errorf("forgets still queued: %+v", a.d.forgets.pending()))
			return
		}
		f.RegisterNode(testSub, a.d.view().MeshID, id, "member")
		if _, err := a.d.AccountLogout(); err != nil {
			fail(err)
			return
		}
		hook <- nil
		w.WriteHeader(rec.Code)
		_, _ = w.Write(rec.Body.Bytes())
	}))
	defer proxy.Close()
	f.URL = proxy.URL
	bindTo(t, a, f, f.Key())
	token := "header." + base64.RawURLEncoding.EncodeToString([]byte(`{"tier":"free","relayAllowed":true}`)) + ".sig"
	a.d.mu.Lock()
	a.d.localAcct = &LocalAccountState{AccountID: testSub, LoginURL: f.URL, EntitlementRaw: []byte(token)}
	a.d.mu.Unlock()
	a.d.vouchMembers(ctx, false, "")
	select {
	case err := <-hook:
		if err != nil {
			t.Fatal(err)
		}
	default:
		t.Fatal("the pass returned without sending its vouch")
	}
	eventually(t, 5*time.Second, "committed member not forgotten", func() bool { _, nodes := f.Registry(testSub); return len(nodes) == 1 })
}
