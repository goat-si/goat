package daemon

import (
	"context"
	"crypto/ed25519"
	"crypto/rand"
	"encoding/json"
	"errors"
	"net/http"
	"net/http/httptest"
	"os"
	"runtime"
	"slices"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/login"
	"github.com/goat-si/goat/apps/pen/internal/logintest"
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
		ExpectedRoom: "mesh_test",
		Keys:         map[string]ed25519.PublicKey{"k1": pub},
		Issuer:       "https://auth.example",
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
		Room:         "mesh_test",
		AccountID:    "acct_wire_01",
		JTI:          "jti_wire_01",
		NodeID:       id.NodeID(),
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
		Room:         "mesh_test",
		AccountID:    "acct_wire_02",
		JTI:          "jti_wire_02",
		NodeID:       id.NodeID(),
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
		ExpectedRoom: "mesh_test",
		Keys:         map[string]ed25519.PublicKey{"k1": pub},
		Issuer:       "https://auth.example",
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
		Room:         "mesh_test",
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

	// 4. Sign in again, then DeleteAccountCascade tears down uplinks cleanly. A sign-in records the login service it
	// came from, and a node holding an entitlement must delete the account there before wiping it locally (#4819).
	f := logintest.New()
	f.Start()
	defer f.Close()
	f.RegisterNode("acct_boot_gate_01", n.d.view().MeshID, id, "anon-node")
	n.d.SetLocalAccountState(&LocalAccountState{
		AccountID:      "acct_boot_gate_01",
		LoginURL:       f.URL,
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
	select {
	case got := <-f.DeletedAccounts():
		if got != "acct_boot_gate_01" {
			t.Fatalf("login service deleted %q, want acct_boot_gate_01", got)
		}
	default:
		t.Fatal("account.delete completed without deleting the account at the login service")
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
		accountID   string
		devices     []string
		hasDeadline bool
	}
	revokeCh := make(chan revokeCall, 8)
	blockDropped := make(chan struct{})
	var blockOnce atomic.Bool
	var a *node

	st := shortDir(t)
	id := identity(t, st, rs.URL, "a")
	if _, err := mesh.Found(st, id, "a", 1); err != nil {
		t.Fatal(err)
	}
	a = startWith(t, ctx, rs, st, func(o *Options) {
		o.OnPushRevoke = func(rctx context.Context, accountID string, deviceIDs []string) error {
			// Proves no daemon locks are held during OnPushRevoke (would deadlock under d.mu/d.svc.mu).
			_ = a.d.AccountStatus()
			_ = a.d.ls()
			_, hasDeadline := rctx.Deadline()
			if blockOnce.CompareAndSwap(true, false) {
				select {
				case <-blockDropped:
				case <-rctx.Done():
				}
			}
			revokeCh <- revokeCall{
				accountID:   accountID,
				devices:     slices.Clone(deviceIDs),
				hasDeadline: hasDeadline,
			}
			return nil
		}
	})

	waitRevoke := func(label string) revokeCall {
		t.Helper()
		select {
		case c := <-revokeCh:
			return c
		case <-time.After(5 * time.Second):
			t.Fatalf("timed out waiting for OnPushRevoke (%s)", label)
			return revokeCall{}
		}
	}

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
	c1 := waitRevoke("member revoke")
	if c1.accountID != "acct_revoke_wire_01" || !slices.Equal(c1.devices, []string{b.d.NodeID()}) || !c1.hasDeadline {
		t.Fatalf("revoke OnPushRevoke call = %+v, want {acct_revoke_wire_01 [%s] true}", c1, b.d.NodeID())
	}
	if devs := a.d.AccountStatus().PushDevices; slices.Contains(devs, b.d.NodeID()) {
		t.Fatalf("revoked member %s still in PushDevices: %v", b.d.NodeID(), devs)
	}

	// 2. Dropping a phone client via service.clients prunes local PushDeviceIDs synchronously and
	// dispatches OnPushRevoke asynchronously so slow push endpoints never stall the service op loop.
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
	blockOnce.Store(true)
	sendOp(map[string]any{
		"op":      "service.clients",
		"gen":     2,
		"clients": []map[string]string{},
	})
	// Local PushDevices is already pruned before the async OnPushRevoke even finishes!
	if devs := a.d.AccountStatus().PushDevices; slices.Contains(devs, phoneID) {
		t.Fatalf("dropped phone %s still in PushDevices: %v", phoneID, devs)
	}
	// Unblock the async remote OnPushRevoke and wait deterministically on revokeCh.
	close(blockDropped)
	c2 := waitRevoke("dropped service client")
	if c2.accountID != "acct_revoke_wire_01" || !slices.Equal(c2.devices, []string{phoneID}) || !c2.hasDeadline {
		t.Fatalf("dropped client OnPushRevoke call = %+v, want {acct_revoke_wire_01 [%s] true}", c2, phoneID)
	}

	// 3. AccountLogout invokes OnPushRevoke for remaining cached push devices ("tablet-stay-1") with a bounded deadline.
	var logoutRes AccountLogoutResult
	if err := Call(a.st, Request{Op: "account.logout"}, &logoutRes); err != nil {
		t.Fatalf("account.logout: %v", err)
	}
	c3 := waitRevoke("logout")
	if c3.accountID != "acct_revoke_wire_01" || !slices.Equal(c3.devices, []string{"tablet-stay-1"}) || !c3.hasDeadline {
		t.Fatalf("logout OnPushRevoke call = %+v, want {acct_revoke_wire_01 [tablet-stay-1] true}", c3)
	}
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

func assertOwnerOnlyFile(t *testing.T, path string) {
	t.Helper()
	fi, err := os.Stat(path)
	if err != nil {
		t.Fatalf("stat %s: %v", path, err)
	}
	if runtime.GOOS != "windows" {
		if perm := fi.Mode().Perm(); perm != 0o600 {
			t.Fatalf("%s mode = %04o, want 0600", path, perm)
		}
	}
}

func TestEntitlementPreservedAcrossAccountLoginComplete(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()

	pub, priv := genEntKey(t)
	rs := relaytest.NewUnstarted()
	rs.Relay.Entitlements = &relayserver.EntitlementVerifier{
		ExpectedRoom: "mesh_test",
		Keys:         map[string]ed25519.PublicKey{"k1": pub},
		Issuer:       "https://auth.example",
	}
	rs.Relay.RequireEntitlement = true
	rs.Start()
	defer rs.Close()

	f := loginFake(t)
	f.Interval = 1
	f.AutoApprove = &login.Account{
		AccountID: "acct_preserve_01",
		Sub:       "sub_preserve_01",
		Email:     "preserve@example.com",
		Provider:  login.ProviderGoogle,
	}

	st := shortDir(t)
	id := identity(t, st, rs.URL, "preserve-node")
	if _, err := mesh.Found(st, id, "preserve-node", 1); err != nil {
		t.Fatal(err)
	}

	tok, err := relayserver.SignEntitlement(priv, "k1", relayserver.Entitlement{
		Room:         "mesh_test",
		AccountID:    "acct_preserve_01",
		JTI:          "jti_preserve_01",
		NodeID:       id.NodeID(),
		Tier:         "pro",
		RelayAllowed: true,
		IssuedAt:     time.Now().Unix(),
		ExpiresAt:    time.Now().Add(time.Hour).Unix(),
		Issuer:       "https://auth.example",
	})
	if err != nil {
		t.Fatal(err)
	}

	n := startDaemonNoWait(t, ctx, Options{
		Store:              st,
		ZeroRelayAnonymous: true,
	})
	n.d.SetEntitlementToken(tok)
	if err := rs.WaitOnline(ctx, n.d.NodeID()); err != nil {
		t.Fatalf("uplink did not come online after SetEntitlementToken: %v", err)
	}
	if got := rs.Relay.RoomAccount(n.d.NodeID()); got != "acct_preserve_01" {
		t.Fatalf("RoomAccount before login = %q, want acct_preserve_01", got)
	}

	// Complete login against a login service that returns NO entitlement: the existing entitlement
	// MUST be preserved (not wiped) and uplinks MUST keep sending Authorization: Bearer <tok>.
	res, err := n.d.AccountLoginComplete(ctx, login.ProviderGoogle, f.URL)
	if err != nil {
		t.Fatalf("AccountLoginComplete: %v", err)
	}
	if res.Account.AccountID != "acct_preserve_01" || !res.Account.Bound {
		t.Fatalf("unexpected login result account: %+v", res.Account)
	}
	if got := n.d.entitlementToken(); got != tok {
		t.Fatalf("entitlementToken after AccountLoginComplete = %q, want preserved token", got)
	}
	assertOwnerOnlyFile(t, st.Path(entitlementTokenFile))
	rawAcct, err := os.ReadFile(st.Path(accountStateFile))
	if err != nil {
		t.Fatalf("read account_state.json: %v", err)
	}
	if strings.Contains(string(rawAcct), tok) {
		t.Fatal("account_state.json leaked raw entitlement token")
	}

	// Drain initial uplink notification, force redial, and confirm uplink still authenticates with Bearer <tok>.
	_ = rs.NextUplink(ctx, n.d.NodeID())
	n.d.redialUplinks()
	if err := rs.NextUplink(ctx, n.d.NodeID()); err != nil {
		t.Fatalf("redialed uplink failed after login without entitlement: %v", err)
	}
	if got := rs.Relay.RoomAccount(n.d.NodeID()); got != "acct_preserve_01" {
		t.Fatalf("RoomAccount after redial = %q, want acct_preserve_01", got)
	}

	// Switching to a DIFFERENT non-empty account without an entitlement MUST clear the old entitlement!
	n.d.SetLocalAccountState(&LocalAccountState{
		AccountID: "acct_other_02",
		Provider:  login.ProviderGoogle,
	})
	if got := n.d.entitlementToken(); got != "" {
		t.Fatalf("entitlementToken after switching account = %q, want empty", got)
	}
	if _, err := os.Stat(st.Path(entitlementTokenFile)); !errors.Is(err, os.ErrNotExist) {
		t.Fatalf("entitlement.token still exists after account switch: %v", err)
	}
}

func TestTwoStepAccountLoginControlFlowReceivesEntitlementAndConnects(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()

	pub, priv := genEntKey(t)
	rs := relaytest.NewUnstarted()
	rs.Relay.Entitlements = &relayserver.EntitlementVerifier{
		ExpectedRoom: "mesh_test",
		Keys:         map[string]ed25519.PublicKey{"k1": pub},
		Issuer:       "https://auth.example",
	}
	rs.Relay.RequireEntitlement = true
	rs.Start()
	defer rs.Close()

	f := loginFake(t)
	f.Interval = 1

	st := shortDir(t)
	id := identity(t, st, rs.URL, "twostep-node")
	if _, err := mesh.Found(st, id, "twostep-node", 1); err != nil {
		t.Fatal(err)
	}

	tok, err := relayserver.SignEntitlement(priv, "k1", relayserver.Entitlement{
		Room:         "mesh_test",
		AccountID:    "acct_twostep_01",
		JTI:          "jti_twostep_01",
		NodeID:       id.NodeID(),
		Tier:         "pro",
		RelayAllowed: true,
		IssuedAt:     time.Now().Unix(),
		ExpiresAt:    time.Now().Add(time.Hour).Unix(),
		Issuer:       "https://auth.example",
	})
	if err != nil {
		t.Fatal(err)
	}
	f.SetEntitlement(tok)

	n := startDaemonNoWait(t, ctx, Options{
		Store:              st,
		ZeroRelayAnonymous: true,
	})
	if n.d.uplinkState() != "anonymous" || rs.Online(n.d.NodeID()) {
		t.Fatalf("expected anonymous boot with zero uplinks, got uplink=%q online=%v", n.d.uplinkState(), rs.Online(n.d.NodeID()))
	}

	// Validate account.login.complete rejects empty deviceCode, apple, and invalid providers.
	var bad AccountLoginResult
	if err := Call(st, Request{Op: "account.login.complete", Provider: login.ProviderGoogle, LoginURL: f.URL}, &bad); err == nil {
		t.Fatal("account.login.complete accepted empty deviceCode")
	}
	if err := Call(st, Request{Op: "account.login.complete", Provider: login.ProviderApple, LoginURL: f.URL, DeviceCode: "dc"}, &bad); err == nil {
		t.Fatal("account.login.complete accepted apple provider")
	}
	if err := Call(st, Request{Op: "account.login.complete", Provider: "mastodon", LoginURL: f.URL, DeviceCode: "dc"}, &bad); err == nil {
		t.Fatal("account.login.complete accepted invalid provider")
	}

	// Step 1: account.login (Wait: false) returns verificationUri + userCode + deviceCode + interval immediately
	// without blocking on user approval.
	var startRes AccountLoginResult
	if err := Call(st, Request{
		Op:       "account.login",
		Provider: login.ProviderGitHub,
		LoginURL: f.URL,
		Wait:     false,
	}, &startRes); err != nil {
		t.Fatalf("account.login step 1: %v", err)
	}
	if startRes.VerificationURI == "" || startRes.UserCode == "" || startRes.DeviceCode == "" || startRes.Interval != 1 || startRes.ExpiresIn <= 0 {
		t.Fatalf("unexpected step 1 login result: %+v", startRes)
	}

	// Approve asynchronously after caller has printed verificationUri + userCode, then run step 2.
	if !f.Approve(startRes.UserCode, login.Account{
		AccountID: "acct_twostep_01",
		Sub:       "gh_twostep_01",
		Email:     "twostep@example.com",
		Provider:  login.ProviderGitHub,
	}) {
		t.Fatalf("failed to approve userCode %q", startRes.UserCode)
	}

	// Step 2: account.login.complete completes sign-in, stores entitlement.token (0600) automatically,
	// and connects uplink under RequireEntitlement=true with zero entitlement.set calls!
	var completeRes AccountLoginResult
	if err := Call(st, Request{
		Op:              "account.login.complete",
		Provider:        startRes.Provider,
		LoginURL:        startRes.LoginURL,
		DeviceCode:      startRes.DeviceCode,
		UserCode:        startRes.UserCode,
		VerificationURI: startRes.VerificationURI,
		Interval:        startRes.Interval,
		ExpiresIn:       startRes.ExpiresIn,
	}, &completeRes); err != nil {
		t.Fatalf("account.login.complete step 2: %v", err)
	}
	if !completeRes.Account.Bound || completeRes.Account.AccountID != "acct_twostep_01" || completeRes.Interval != 1 {
		t.Fatalf("unexpected step 2 login result: %+v", completeRes)
	}
	if err := rs.WaitOnline(ctx, n.d.NodeID()); err != nil {
		t.Fatalf("uplink did not connect under RequireEntitlement=true after two-step login: %v", err)
	}
	if got := rs.Relay.RoomAccount(n.d.NodeID()); got != "acct_twostep_01" {
		t.Fatalf("RoomAccount = %q, want acct_twostep_01", got)
	}
	assertOwnerOnlyFile(t, st.Path(entitlementTokenFile))
	diskTok, err := os.ReadFile(st.Path(entitlementTokenFile))
	if err != nil {
		t.Fatalf("read entitlement.token: %v", err)
	}
	if strings.TrimSpace(string(diskTok)) != tok {
		t.Fatalf("entitlement.token mismatch")
	}
	rawAcct, err := os.ReadFile(st.Path(accountStateFile))
	if err != nil {
		t.Fatalf("read account_state.json: %v", err)
	}
	if strings.Contains(string(rawAcct), tok) {
		t.Fatal("account_state.json must never contain entitlement token")
	}
}

func TestEntitlementPersistsAcrossDaemonRestartAndClearsOnLogoutAndDelete(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()

	pub, priv := genEntKey(t)
	var dialAttempts atomic.Int64
	rs := relaytest.NewUnstarted()
	rs.Relay.Entitlements = &relayserver.EntitlementVerifier{
		ExpectedRoom: "mesh_test",
		Keys:         map[string]ed25519.PublicKey{"k1": pub},
		Issuer:       "https://auth.example",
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
	id := identity(t, st, rs.URL, "restart-node")
	if _, err := mesh.Found(st, id, "restart-node", 1); err != nil {
		t.Fatal(err)
	}

	tok, err := relayserver.SignEntitlement(priv, "k1", relayserver.Entitlement{
		Room:         "mesh_test",
		AccountID:    "acct_restart_01",
		JTI:          "jti_restart_01",
		NodeID:       id.NodeID(),
		Tier:         "pro",
		RelayAllowed: true,
		IssuedAt:     time.Now().Unix(),
		ExpiresAt:    time.Now().Add(time.Hour).Unix(),
		Issuer:       "https://auth.example",
	})
	if err != nil {
		t.Fatal(err)
	}

	startInstance := func() (*Daemon, chan error) {
		t.Helper()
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
		return d, done
	}
	waitOffline := func(nodeID string) {
		t.Helper()
		deadline := time.Now().Add(3 * time.Second)
		for rs.Online(nodeID) {
			if time.Now().After(deadline) {
				t.Fatal("node stayed online after stop/logout/delete")
			}
			time.Sleep(10 * time.Millisecond)
		}
	}

	// 1. Start daemon 1, configure local account + entitlement, verify online & entitlement.token persisted (0600).
	d1, done1 := startInstance()
	d1.SetLocalAccountState(&LocalAccountState{
		AccountID:      "acct_restart_01",
		Provider:       login.ProviderGoogle,
		EntitlementRaw: []byte(tok),
	})
	if err := rs.WaitOnline(ctx, d1.NodeID()); err != nil {
		t.Fatalf("d1 uplink failed: %v", err)
	}
	assertOwnerOnlyFile(t, st.Path(entitlementTokenFile))
	d1.Stop()
	<-done1
	waitOffline(id.NodeID())

	// 2. Start brand-new daemon 2 on the same state.Store -> boot uplink automatically loads
	// entitlement.token and connects under RequireEntitlement=true!
	d2, done2 := startInstance()
	if err := rs.WaitOnline(ctx, d2.NodeID()); err != nil {
		d2.Stop()
		<-done2
		t.Fatalf("restarted daemon d2 did not connect with persisted entitlement: %v", err)
	}
	if got := rs.Relay.RoomAccount(d2.NodeID()); got != "acct_restart_01" {
		d2.Stop()
		<-done2
		t.Fatalf("d2 RoomAccount = %q, want acct_restart_01", got)
	}

	// 3. Logout removes entitlement.token; restarting daemon 3 MUST NOT load or send the old token.
	var logoutRes AccountLogoutResult
	if err := Call(st, Request{Op: "account.logout"}, &logoutRes); err != nil {
		d2.Stop()
		<-done2
		t.Fatalf("account.logout: %v", err)
	}
	if _, err := os.Stat(st.Path(entitlementTokenFile)); !errors.Is(err, os.ErrNotExist) {
		d2.Stop()
		<-done2
		t.Fatalf("entitlement.token still exists after logout: %v", err)
	}
	d2.Stop()
	<-done2
	waitOffline(id.NodeID())

	beforeDials := dialAttempts.Load()
	d3, done3 := startInstance()
	if d3.entitlementToken() != "" || d3.uplinkState() != "anonymous" || dialAttempts.Load() != beforeDials {
		d3.Stop()
		<-done3
		t.Fatalf("after logout restart: ent=%q uplink=%q dials=%d (before=%d)", d3.entitlementToken(), d3.uplinkState(), dialAttempts.Load(), beforeDials)
	}

	// 4. Set entitlement again, then run account.delete -> entitlement.token MUST be removed and
	// restarting daemon 4 MUST NOT send it!
	var stReply AccountStatus
	if err := Call(st, Request{Op: "entitlement.set", Token: tok}, &stReply); err != nil {
		d3.Stop()
		<-done3
		t.Fatalf("entitlement.set: %v", err)
	}
	if err := rs.WaitOnline(ctx, d3.NodeID()); err != nil {
		d3.Stop()
		<-done3
		t.Fatalf("d3 uplink failed after entitlement.set: %v", err)
	}
	assertOwnerOnlyFile(t, st.Path(entitlementTokenFile))

	var delRes DeleteAccountResult
	if err := Call(st, Request{
		Op: "account.delete",
		DeleteAccount: &DeleteAccountOptions{
			Confirm:       true,
			ConfirmPhrase: DeleteAccountConfirmPhrase,
		},
	}, &delRes); err != nil || !delRes.Completed || !delRes.Deleted {
		d3.Stop()
		<-done3
		t.Fatalf("account.delete: res=%+v err=%v", delRes, err)
	}
	if _, err := os.Stat(st.Path(entitlementTokenFile)); !errors.Is(err, os.ErrNotExist) {
		d3.Stop()
		<-done3
		t.Fatalf("entitlement.token still exists after account.delete: %v", err)
	}
	d3.Stop()
	<-done3
	waitOffline(id.NodeID())

	beforeDials = dialAttempts.Load()
	d4, done4 := startInstance()
	defer func() { d4.Stop(); <-done4 }()
	if d4.entitlementToken() != "" || d4.uplinkState() != "anonymous" || dialAttempts.Load() != beforeDials {
		t.Fatalf("after delete restart: ent=%q uplink=%q dials=%d (before=%d)", d4.entitlementToken(), d4.uplinkState(), dialAttempts.Load(), beforeDials)
	}
}

func TestStopUplinksPreservesTerminalHaltReasons(t *testing.T) {
	d := &Daemon{}
	d.stopUplinks("anonymous")
	if got := d.uplinkState(); got != "anonymous" {
		t.Fatalf("uplinkState = %q, want anonymous", got)
	}
	d.stopUplinks("stopped")
	if got := d.uplinkState(); got != "stopped" {
		t.Fatalf("uplinkState = %q, want stopped", got)
	}
	// Non-terminal reasons MUST NOT overwrite terminal "stopped".
	d.stopUplinks("anonymous")
	d.stopUplinks("signed-out")
	d.stopUplinks("account-deleted")
	if got := d.uplinkState(); got != "stopped" {
		t.Fatalf("uplinkState after non-terminal calls = %q, want stopped", got)
	}

	d2 := &Daemon{}
	d2.stopUplinks("left")
	d2.stopUplinks("anonymous")
	d2.stopUplinks("signed-out")
	d2.stopUplinks("stopped")
	if got := d2.uplinkState(); got != "left" {
		t.Fatalf("uplinkState after left = %q, want left", got)
	}
}

func TestPushRevokerDoesNotFollowCrossOriginRedirect(t *testing.T) {
	var received atomic.Int32
	dst := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) { received.Add(1) }))
	defer dst.Close()
	src := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		http.Redirect(w, r, dst.URL, http.StatusTemporaryRedirect)
	}))
	defer src.Close()
	id, err := ident.Generate(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	revoke, err := NewHTTPPushRevoker(src.URL, id, nil)
	if err != nil {
		t.Fatal(err)
	}
	if err := revoke(context.Background(), "account", []string{"device-1"}); err == nil {
		t.Fatal("redirect accepted")
	}
	if got := received.Load(); got != 0 {
		t.Fatalf("redirected requests: %d", got)
	}
}
