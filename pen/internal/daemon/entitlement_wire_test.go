package daemon

import (
	"context"
	"crypto/ed25519"
	"crypto/rand"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"slices"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/login"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relayserver"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
)

func genEntKey(t *testing.T) (ed25519.PublicKey, ed25519.PrivateKey) {
	t.Helper()
	pub, priv, err := ed25519.GenerateKey(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	return pub, priv
}

func startDaemonNoWait(t *testing.T, ctx context.Context, opt Options) *node {
	t.Helper()
	ready := make(chan struct{})
	opt.HostKeyGlob = "none"
	opt.KnownHosts = "none"
	opt.Ready = func() { close(ready) }
	if opt.Logf == nil {
		opt.Logf = t.Logf
	}
	d, err := New(opt)
	if err != nil {
		t.Fatal(err)
	}
	n := &node{st: opt.Store, id: d.id, d: d, done: make(chan error, 1)}
	go func() { n.done <- d.Run(ctx) }()
	<-ready
	t.Cleanup(func() { d.Stop(); <-n.done })
	return n
}

func TestDaemonUplinkCarriesSignedEntitlementUnderRequireEntitlement(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
	defer cancel()

	pub, priv := genEntKey(t)
	rs := relaytest.NewUnstarted()
	rs.Relay.Entitlements = &relayserver.EntitlementVerifier{
		Keys:   map[string]ed25519.PublicKey{"k1": pub},
		Issuer: "https://auth.example",
	}
	rs.Relay.RequireEntitlement = true
	rs.Start()
	defer rs.Close()

	st := shortDir(t)
	id := identity(t, st, rs.URL, "a")
	if _, err := mesh.Found(st, id, "a", 1); err != nil {
		t.Fatal(err)
	}

	tok1, err := relayserver.SignEntitlement(priv, "k1", relayserver.Entitlement{
		AccountID:    "acct_wire_01",
		JTI:          "jti_wire_01",
		NodeID:       id.NodeID(),
		Room:         id.NodeID(),
		Scopes:       []string{"uplink"},
		Tier:         "pro",
		RelayAllowed: true,
		IssuedAt:     time.Now().Unix(),
		ExpiresAt:    time.Now().Add(time.Hour).Unix(),
		Issuer:       "https://auth.example",
	})
	if err != nil {
		t.Fatal(err)
	}

	// Boot daemon with signed entitlement pre-loaded: uplink MUST succeed against RequireEntitlement=true (no 403 deadlock).
	ready := make(chan struct{})
	d, err := New(Options{
		Store:       st,
		HostKeyGlob: "none",
		KnownHosts:  "none",
		Ready:       func() { close(ready) },
		Logf:        t.Logf,
	})
	if err != nil {
		t.Fatal(err)
	}
	d.SetLocalAccountState(&LocalAccountState{
		AccountID:      "acct_wire_01",
		EntitlementRaw: []byte(tok1),
	})
	done := make(chan error, 1)
	go func() { done <- d.Run(ctx) }()
	<-ready
	t.Cleanup(func() { d.Stop(); <-done })

	if err := rs.WaitOnline(ctx, d.NodeID()); err != nil {
		t.Fatalf("daemon uplink failed under RequireEntitlement=true: %v", err)
	}
	if got := rs.Relay.RoomAccount(d.NodeID()); got != "acct_wire_01" {
		t.Fatalf("relay RoomAccount = %q, want acct_wire_01", got)
	}

	// Rotate entitlement via control op "entitlement.set" to a new account/jti and revoke the old jti:
	// daemon immediately redials with the rotated token and stays online under the new account.
	tok2, err := relayserver.SignEntitlement(priv, "k1", relayserver.Entitlement{
		AccountID:    "acct_wire_02",
		JTI:          "jti_wire_02",
		NodeID:       id.NodeID(),
		Room:         id.NodeID(),
		Scopes:       []string{"relay"},
		Tier:         "pro",
		RelayAllowed: true,
		IssuedAt:     time.Now().Unix(),
		ExpiresAt:    time.Now().Add(time.Hour).Unix(),
		Issuer:       "https://auth.example",
	})
	if err != nil {
		t.Fatal(err)
	}
	// Drain the initial uplink notification so NextUplink observes the redial.
	_ = rs.NextUplink(ctx, d.NodeID())

	var stReply AccountStatus
	if err := Call(st, Request{Op: "entitlement.set", Token: tok2}, &stReply); err != nil {
		t.Fatalf("entitlement.set: %v", err)
	}
	if err := rs.NextUplink(ctx, d.NodeID()); err != nil {
		t.Fatalf("rotated uplink did not reconnect: %v", err)
	}
	if got := rs.Relay.RoomAccount(d.NodeID()); got != "acct_wire_02" {
		t.Fatalf("relay RoomAccount after token rotation = %q, want acct_wire_02", got)
	}
}

func TestZeroRelayAnonymousBootGateSignInLogoutAndDeleteLifecycle(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
	defer cancel()

	pub, priv := genEntKey(t)
	var dialAttempts atomic.Int64
	rs := relaytest.NewUnstarted()
	rs.Relay.Entitlements = &relayserver.EntitlementVerifier{
		Keys:   map[string]ed25519.PublicKey{"k1": pub},
		Issuer: "https://auth.example",
	}
	rs.Relay.RequireEntitlement = true
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if strings.HasPrefix(r.URL.Path, "/v1/node/") {
			dialAttempts.Add(1)
		}
		rs.Relay.ServeHTTP(w, r)
	}))
	defer func() {
		rs.Relay.Close()
		srv.Close()
	}()
	rs.URL = srv.URL

	st := shortDir(t)
	id := identity(t, st, rs.URL, "anon-node")
	if _, err := mesh.Found(st, id, "anon-node", 1); err != nil {
		t.Fatal(err)
	}

	// 1. Boot anonymous with ZeroRelayAnonymous=true -> ZERO uplink dial attempts!
	n := startDaemonNoWait(t, ctx, Options{
		Store:              st,
		ZeroRelayAnonymous: true,
	})
	if n.d.uplinkState() != "anonymous" {
		t.Fatalf("anonymous boot uplinkState = %q, want anonymous", n.d.uplinkState())
	}
	// Even calling op "relays" and op "reconnect" while anonymous MUST keep zero relay uplinks!
	var status Status
	if err := Call(st, Request{Op: "relays", Relays: []string{rs.URL}}, &status); err != nil {
		t.Fatalf("relays op while anonymous: %v", err)
	}
	if err := Call(st, Request{Op: "reconnect"}, &status); err != nil {
		t.Fatalf("reconnect op while anonymous: %v", err)
	}
	if got := dialAttempts.Load(); got != 0 {
		t.Fatalf("anonymous mode made %d relay uplink dial attempt(s), want 0", got)
	}
	if rs.Online(n.d.NodeID()) {
		t.Fatal("anonymous node came online despite ZeroRelayAnonymous=true")
	}

	// 2. Sign in with a signed entitlement -> uplinks start immediately and come online!
	tok, err := relayserver.SignEntitlement(priv, "k1", relayserver.Entitlement{
		AccountID:    "acct_boot_gate_01",
		JTI:          "jti_boot_gate_01",
		NodeID:       id.NodeID(),
		Tier:         "pro",
		RelayAllowed: true,
		ExpiresAt:    time.Now().Add(time.Hour).Unix(),
		Issuer:       "https://auth.example",
	})
	if err != nil {
		t.Fatal(err)
	}
	n.d.SetLocalAccountState(&LocalAccountState{
		AccountID:      "acct_boot_gate_01",
		Provider:       login.ProviderGoogle,
		EntitlementRaw: []byte(tok),
	})
	if err := rs.WaitOnline(ctx, n.d.NodeID()); err != nil {
		t.Fatalf("signed-in node did not come online: %v", err)
	}
	if got := rs.Relay.RoomAccount(n.d.NodeID()); got != "acct_boot_gate_01" {
		t.Fatalf("RoomAccount after sign-in = %q, want acct_boot_gate_01", got)
	}

	// 3. Logout tears down uplinks and returns to zero-relay anonymous mode.
	var logoutRes AccountLogoutResult
	if err := Call(st, Request{Op: "account.logout"}, &logoutRes); err != nil {
		t.Fatalf("account.logout: %v", err)
	}
	if !logoutRes.SignedOut || logoutRes.RelayMode != "zero-relay-anonymous" || n.d.uplinkState() != "signed-out" {
		t.Fatalf("unexpected logout result: %+v uplink=%q", logoutRes, n.d.uplinkState())
	}
	waitOffline := func() {
		t.Helper()
		deadline := time.Now().Add(3 * time.Second)
		for rs.Online(n.d.NodeID()) {
			if time.Now().After(deadline) {
				t.Fatal("node stayed online on relay after disconnect")
			}
			time.Sleep(10 * time.Millisecond)
		}
	}
	waitOffline()

	// 4. Sign in again, then DeleteAccountCascade tears down uplinks cleanly.
	n.d.SetLocalAccountState(&LocalAccountState{
		AccountID:      "acct_boot_gate_01",
		Provider:       login.ProviderGoogle,
		EntitlementRaw: []byte(tok),
	})
	if err := rs.WaitOnline(ctx, n.d.NodeID()); err != nil {
		t.Fatalf("re-signed-in node did not come online: %v", err)
	}
	var delRes DeleteAccountResult
	if err := Call(st, Request{
		Op: "account.delete",
		DeleteAccount: &DeleteAccountOptions{
			Confirm:       true,
			ConfirmPhrase: DeleteAccountConfirmPhrase,
		},
	}, &delRes); err != nil || !delRes.Completed || !delRes.Deleted {
		t.Fatalf("account.delete: res=%+v err=%v", delRes, err)
	}
	if n.d.uplinkState() != "account-deleted" {
		t.Fatalf("uplinkState after delete = %q, want account-deleted", n.d.uplinkState())
	}
	waitOffline()
}

func TestOnPushRevokeWiredAcrossLogoutMemberRevokeAndDroppedServiceClientsWithoutHoldingLocks(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()

	type revokeCall struct {
		accountID string
		devices   []string
	}
	var mu sync.Mutex
	var calls []revokeCall
	var a *node

	st := shortDir(t)
	id := identity(t, st, rs.URL, "a")
	if _, err := mesh.Found(st, id, "a", 1); err != nil {
		t.Fatal(err)
	}
	a = startWith(t, ctx, rs, st, func(o *Options) {
		o.OnPushRevoke = func(_ context.Context, accountID string, deviceIDs []string) error {
			// Proves no daemon locks are held during OnPushRevoke (would deadlock under d.mu/d.svc.mu).
			_ = a.d.AccountStatus()
			_ = a.d.ls()
			mu.Lock()
			calls = append(calls, revokeCall{
				accountID: accountID,
				devices:   slices.Clone(deviceIDs),
			})
			mu.Unlock()
			return nil
		}
	})

	// Join a second member b so we can test op "revoke".
	b := joiner(t, ctx, rs, a.invite(t, time.Minute), "b")
	bSignPub := ident.B64.EncodeToString(b.d.id.SignPub)

	const phoneID = "aaaaaaaaaaaaaaaaaaaaaaaaaa"
	a.d.SetLocalAccountState(&LocalAccountState{
		AccountID:     "acct_revoke_wire_01",
		Provider:      login.ProviderGoogle,
		PushDeviceIDs: []string{b.d.NodeID(), phoneID, "tablet-stay-1"},
	})

	// 1. Member revocation via op "revoke" invokes OnPushRevoke with b's nodeID and removes it from PushDeviceIDs.
	var revRes struct{ Results []PushResult }
	if err := Call(a.st, Request{Op: "revoke", Subject: bSignPub}, &revRes); err != nil {
		t.Fatalf("op revoke: %v", err)
	}
	mu.Lock()
	if len(calls) != 1 || calls[0].accountID != "acct_revoke_wire_01" || !slices.Equal(calls[0].devices, []string{b.d.NodeID()}) {
		mu.Unlock()
		t.Fatalf("revoke OnPushRevoke calls = %+v, want [{acct_revoke_wire_01 [%s]}]", calls, b.d.NodeID())
	}
	mu.Unlock()
	if devs := a.d.AccountStatus().PushDevices; slices.Contains(devs, b.d.NodeID()) {
		t.Fatalf("revoked member %s still in PushDevices: %v", b.d.NodeID(), devs)
	}

	// 2. Dropping a phone client via service.clients invokes OnPushRevoke with the dropped client ID.
	phoneKey := ident.B64.EncodeToString(newcomer(t).NoisePub)
	cl, err := Dial(a.st)
	if err != nil {
		t.Fatal(err)
	}
	defer cl.Close()
	if err := cl.Send(Request{Op: "service.register", Name: clientsService, Port: 12345, Key: ident.B64.EncodeToString(make([]byte, 32))}); err != nil {
		t.Fatal(err)
	}
	var regReply map[string]any
	if err := cl.Next(&regReply); err != nil {
		t.Fatalf("service.register: %v", err)
	}
	sendOp := func(v any) {
		t.Helper()
		b, _ := json.Marshal(v)
		b = append(b, '\n')
		if _, err := cl.Write(b); err != nil {
			t.Fatal(err)
		}
		var rep map[string]any
		if err := cl.Next(&rep); err != nil {
			t.Fatalf("op reply: %v", err)
		}
		if rep["t"] != "clients" {
			t.Fatalf("unexpected op reply: %+v", rep)
		}
	}
	sendOp(map[string]any{
		"op":      "service.clients",
		"gen":     1,
		"clients": []map[string]string{{"id": phoneID, "noisePub": phoneKey}},
	})
	sendOp(map[string]any{
		"op":      "service.clients",
		"gen":     2,
		"clients": []map[string]string{},
	})
	mu.Lock()
	if len(calls) != 2 || calls[1].accountID != "acct_revoke_wire_01" || !slices.Equal(calls[1].devices, []string{phoneID}) {
		mu.Unlock()
		t.Fatalf("dropped client OnPushRevoke calls = %+v, want second call [{acct_revoke_wire_01 [%s]}]", calls, phoneID)
	}
	mu.Unlock()
	if devs := a.d.AccountStatus().PushDevices; slices.Contains(devs, phoneID) {
		t.Fatalf("dropped phone %s still in PushDevices: %v", phoneID, devs)
	}

	// 3. AccountLogout invokes OnPushRevoke for remaining cached push devices ("tablet-stay-1").
	var logoutRes AccountLogoutResult
	if err := Call(a.st, Request{Op: "account.logout"}, &logoutRes); err != nil {
		t.Fatalf("account.logout: %v", err)
	}
	mu.Lock()
	if len(calls) != 3 || calls[2].accountID != "acct_revoke_wire_01" || !slices.Equal(calls[2].devices, []string{"tablet-stay-1"}) {
		mu.Unlock()
		t.Fatalf("logout OnPushRevoke calls = %+v, want third call [{acct_revoke_wire_01 [tablet-stay-1]}]", calls)
	}
	mu.Unlock()
}

func TestHTTPPushRevokerSignsDeleteAndValidatesURL(t *testing.T) {
	id, err := ident.Generate(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := NewHTTPPushRevoker("http://push.example.com", id, nil); err == nil {
		t.Fatal("non-loopback plain http push url was accepted")
	}

	var mu sync.Mutex
	var gotDevices []string
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Method != http.MethodDelete || !strings.HasPrefix(r.URL.Path, "/v1/push/devices/") {
			http.Error(w, "bad route", http.StatusBadRequest)
			return
		}
		devID := strings.TrimPrefix(r.URL.Path, "/v1/push/devices/")
		acctID := r.Header.Get("X-Pen-Account-Id")
		tsStr := r.Header.Get("X-Pen-Timestamp")
		sigB64 := r.Header.Get("X-Pen-Signature")
		pubB64 := r.Header.Get("X-Pen-Sign-Pub")

		tsMs, err := strconv.ParseInt(tsStr, 10, 64)
		if err != nil || tsMs <= 0 {
			http.Error(w, "bad ts", http.StatusBadRequest)
			return
		}
		pub, err := ident.DecodeKey(pubB64)
		if err != nil || !slices.Equal(pub, id.SignPub) {
			http.Error(w, "bad pub", http.StatusForbidden)
			return
		}
		sig, err := ident.B64.DecodeString(sigB64)
		if err != nil {
			http.Error(w, "bad sig", http.StatusForbidden)
			return
		}
		msg := "pen-push/1 unregister\x00" + devID + "\x00" + acctID + "\x00" + tsStr
		if !ed25519.Verify(pub, []byte(msg), sig) {
			http.Error(w, "invalid signature", http.StatusForbidden)
			return
		}
		mu.Lock()
		gotDevices = append(gotDevices, devID)
		mu.Unlock()
		if devID == "already-gone" {
			w.WriteHeader(http.StatusNotFound)
			return
		}
		w.WriteHeader(http.StatusNoContent)
	}))
	defer srv.Close()

	revoker, err := NewHTTPPushRevoker(srv.URL, id, func() time.Time { return time.UnixMilli(1700000000000) })
	if err != nil {
		t.Fatal(err)
	}
	if err := revoker(context.Background(), "acct_http_push_1", []string{"iphone-1", "already-gone"}); err != nil {
		t.Fatalf("HTTPPushRevoker: %v", err)
	}
	mu.Lock()
	defer mu.Unlock()
	if !slices.Equal(gotDevices, []string{"iphone-1", "already-gone"}) {
		t.Fatalf("server received %v, want [iphone-1 already-gone]", gotDevices)
	}
}
