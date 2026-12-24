package relayserver_test

import (
	"encoding/json"
	"net/http"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/relayserver"
)

// These tests delete an account the way goat-cloud does (POST /revocations/push with reason account_deleted) and
// check that the relay forgets every push registration of that account, and only of that account.

const (
	eraseAdminToken = "erase-admin"
	otherAcct       = "acct_push_other"
	otherToken      = "0f0e0d0c0b0a09080f0e0d0c0b0a09080f0e0d0c0b0a09080f0e0d0c0b0a0908"
)

func (e *pushEnv) revoke(sub, reason string) int {
	e.t.Helper()
	e.rs.RevocationAdminToken = eraseAdminToken
	b, err := json.Marshal(map[string]string{"sub": sub, "reason": reason,
		"revokedAt": time.Now().UTC().Format(time.RFC3339Nano), "expiresAt": time.Now().Add(24 * time.Hour).UTC().Format(time.RFC3339Nano)})
	if err != nil {
		e.t.Fatal(err)
	}
	code, _ := e.do(http.MethodPost, "/revocations/push", b, map[string]string{"Authorization": "Bearer " + eraseAdminToken})
	return code
}

func (e *pushEnv) registerFor(phone *ident.Identity, account, device, token string) {
	e.t.Helper()
	if code, body := e.put(signedReg(phone, account, device, "ios", token, "production", now()), e.ent(account, "", "client")); code != 200 {
		e.t.Fatalf("register %s for %s: %d %s", device, account, code, body)
	}
}

// freshHostEnt is a host entitlement issued after the revocation, as this relay's clock sees it.
func (e *pushEnv) freshHostEnt(account string, host *ident.Identity) string {
	e.t.Helper()
	tok, err := relayserver.SignEntitlement(e.entPriv, "k1", relayserver.Entitlement{AccountID: account, Tier: "pro", RelayAllowed: true,
		NodeID: host.NodeID(), Scopes: []string{"uplink"}, IssuedAt: time.Now().Add(time.Minute).Unix(), ExpiresAt: time.Now().Add(time.Hour).Unix()})
	if err != nil {
		e.t.Fatal(err)
	}
	return tok
}

// storeText is everything the push store keeps on disk for registrations.
func storeText(t *testing.T, path string) string {
	t.Helper()
	var all strings.Builder
	for _, p := range []string{path, path + ".journal"} {
		b, err := os.ReadFile(p)
		if err != nil {
			t.Fatal(err)
		}
		all.Write(b)
	}
	return all.String()
}

func TestAccountDeletedErasesOnlyThatAccountsPushRegistrations(t *testing.T) {
	path := filepath.Join(t.TempDir(), "push.json")
	e := newPushEnv(t, relayserver.PushConfig{StorePath: path}, false)
	phone, tablet, other := newIdent(t), newIdent(t), newIdent(t)
	e.registerFor(phone, acct, "dev-1", iosToken)
	e.registerFor(tablet, acct, "dev-2", iosToken)
	e.registerFor(other, otherAcct, "dev-1", otherToken)

	if code := e.revoke(acct, "account_deleted"); code != 200 {
		t.Fatalf("account_deleted: %d", code)
	}
	if n := e.push.Stats().Registered; n != 1 {
		t.Fatalf("%d registrations after the deletion, want only the other account's", n)
	}
	if disk := storeText(t, path); strings.Contains(disk, iosToken) || !strings.Contains(disk, otherToken) {
		t.Fatalf("store after the deletion: deleted token present %v, other token present %v",
			strings.Contains(disk, iosToken), strings.Contains(disk, otherToken))
	}

	host := newIdent(t)
	if code, _ := e.notify(signedNotify(host, acct, "ev-1", relayserver.PushKindNeedsYou, nil, nil, nil, now()), e.freshHostEnt(acct, host)); code != 403 {
		t.Fatalf("notify with an entitlement newer than the deletion: %d, want 403", code)
	}
	code, res := e.notify(signedNotify(host, otherAcct, "ev-2", relayserver.PushKindNeedsYou, nil, nil, nil, now()), e.ent(otherAcct, host.NodeID(), "uplink"))
	if code != 202 || res.Accepted != 1 {
		t.Fatalf("other account's notify: %d %+v", code, res)
	}
	if s := e.ios.next(t); s.target.Token != otherToken {
		t.Fatal("the alert went to another registration")
	}
	e.ios.none(t)
}

func TestOtherAccountRevocationsKeepPushRegistrations(t *testing.T) {
	e := newPushEnv(t, relayserver.PushConfig{}, false)
	e.registerFor(newIdent(t), acct, "dev-1", iosToken)
	for _, reason := range []string{"admin_revoke", "", "account_deleted_later"} {
		if code := e.revoke(acct, reason); code != 200 {
			t.Fatalf("reason %q: %d", reason, code)
		}
		if n := e.push.Stats().Registered; n != 1 {
			t.Fatalf("reason %q removed the registration", reason)
		}
	}
}

func TestAccountDeletedRefusesReRegistration(t *testing.T) {
	e := newPushEnv(t, relayserver.PushConfig{}, false)
	phone := newIdent(t)
	ent := e.ent(acct, "", "client")
	if code, _ := e.put(signedReg(phone, acct, "dev-1", "ios", iosToken, "production", now()), ent); code != 200 {
		t.Fatalf("register: %d", code)
	}
	if code := e.revoke(acct, "account_deleted"); code != 200 {
		t.Fatalf("account_deleted: %d", code)
	}
	for _, device := range []string{"dev-1", "dev-new"} {
		code, body := e.put(signedReg(phone, acct, device, "ios", iosToken, "production", now()+10), ent)
		if code != 403 || !strings.Contains(body, "relay entitlement revoked") {
			t.Fatalf("register %s after the deletion: %d %s, want 403 revoked", device, code, body)
		}
	}
	if n := e.push.Stats().Registered; n != 0 {
		t.Fatalf("%d registrations after refused registers", n)
	}
}

func TestAccountDeletedDropsQueuedAlerts(t *testing.T) {
	bp := &blockingProvider{started: make(chan string, 16), release: make(chan struct{})}
	e := newPushEnv(t, relayserver.PushConfig{Workers: 1,
		Providers: map[string]relayserver.PushProvider{relayserver.PushPlatformIOS: bp}}, false)
	host := newIdent(t)
	e.registerFor(newIdent(t), acct, "dev-1", iosToken)
	e.registerFor(newIdent(t), otherAcct, "dev-1", otherToken)
	send := func(account, ev string) relayserver.PushNotifyResult {
		t.Helper()
		code, res := e.notify(signedNotify(host, account, ev, relayserver.PushKindNeedsYou, nil, nil, nil, now()), e.ent(account, host.NodeID(), "uplink"))
		if code != 202 {
			t.Fatalf("%s: %d", ev, code)
		}
		return res
	}
	started := func() string {
		t.Helper()
		select {
		case ev := <-bp.started:
			return ev
		case <-time.After(pushWait):
			t.Fatal("no delivery started")
			return ""
		}
	}
	send(otherAcct, "other-1")
	if ev := started(); ev != "other-1" { // holds the only worker
		t.Fatalf("first delivery %s", ev)
	}
	if res := send(acct, "queued"); res.Accepted != 1 {
		t.Fatalf("queued: %+v", res)
	}
	if code := e.revoke(acct, "account_deleted"); code != 200 {
		t.Fatalf("account_deleted: %d", code)
	}
	send(otherAcct, "other-2")
	bp.release <- struct{}{}
	if ev := started(); ev != "other-2" {
		t.Errorf("delivery %s started for a deleted account", ev)
	}
	if n := e.push.Stats().Dropped; n != 1 {
		t.Errorf("%d alerts counted as dropped, want 1", n)
	}
	close(bp.release)
}

func TestAccountDeletedReplayedAfterRestartErasesStoredRegistrations(t *testing.T) {
	path := filepath.Join(t.TempDir(), "push.json")
	e := newPushEnv(t, relayserver.PushConfig{StorePath: path}, false)
	e.registerFor(newIdent(t), acct, "dev-1", iosToken)
	e.registerFor(newIdent(t), otherAcct, "dev-1", otherToken)
	restart := func() {
		t.Helper()
		relayserver.CrashPushService(e.push)
		p, err := relayserver.NewPushService(relayserver.PushConfig{StorePath: path,
			Providers: map[string]relayserver.PushProvider{relayserver.PushPlatformIOS: e.ios}})
		if err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { p.Close() })
		e.rs.Push, e.push = p, p
	}
	restart()
	if n := e.push.Stats().Registered; n != 2 {
		t.Fatalf("%d registrations after the first restart, want 2", n)
	}
	for i := 0; i < 2; i++ { // a second replay of the same event changes nothing
		if code := e.revoke(acct, "account_deleted"); code != 200 {
			t.Fatalf("replayed account_deleted: %d", code)
		}
	}
	restart()
	if n := e.push.Stats().Registered; n != 1 {
		t.Fatalf("%d registrations after the deletion and a crash, want only the other account's", n)
	}
	if strings.Contains(storeText(t, path), iosToken) {
		t.Fatal("the deleted account's token is still on disk")
	}
}

func TestAccountDeletedErasesWhenTheRevocationStoreIsFull(t *testing.T) {
	e := newPushEnv(t, relayserver.PushConfig{}, false)
	e.rs.MaxRevocations = 1
	e.rs.RevokeJWT(relayserver.RevocationEvent{JTI: "fills-the-store"})
	e.registerFor(newIdent(t), acct, "dev-1", iosToken)
	if code := e.revoke(acct, "account_deleted"); code != http.StatusInsufficientStorage {
		t.Fatalf("account_deleted with a full store: %d, want 507", code)
	}
	if n := e.push.Stats().Registered; n != 0 {
		t.Fatalf("%d registrations left", n)
	}
}

// A failed store write is answered 503, and the registration is gone from memory all the same.
func TestAccountDeletedAnswers503WhenTheStoreCannotBeRewritten(t *testing.T) {
	dir := t.TempDir()
	path := filepath.Join(dir, "push.json")
	e := newPushEnv(t, relayserver.PushConfig{StorePath: path, SaveEvery: time.Hour}, false)
	e.registerFor(newIdent(t), acct, "dev-1", iosToken)
	// A directory that is not empty cannot be replaced by the new snapshot.
	if err := os.Remove(path); err != nil {
		t.Fatal(err)
	}
	if err := os.MkdirAll(filepath.Join(path, "in-the-way"), 0o700); err != nil {
		t.Fatal(err)
	}
	if code := e.revoke(acct, "account_deleted"); code != http.StatusServiceUnavailable {
		t.Fatalf("account_deleted with a failing store: %d, want 503", code)
	}
	if n := e.push.Stats().Registered; n != 0 {
		t.Fatalf("%d registrations left in memory", n)
	}
	if err := os.RemoveAll(path); err != nil {
		t.Fatal(err)
	}
	if code := e.revoke(acct, "account_deleted"); code != 200 {
		t.Fatalf("resent account_deleted: %d", code)
	}
	if strings.Contains(storeText(t, path), iosToken) {
		t.Fatal("the token is still on disk")
	}
}

// The account is deleted while a register sits between its entitlement check and the registry.
func TestAccountDeletedDuringARegisterIsRefused(t *testing.T) {
	e := newPushEnv(t, relayserver.PushConfig{}, false)
	ent := e.ent(acct, "", "client")
	checks := 0
	e.rs.Entitlements.IsRevoked = func(*relayserver.Entitlement) bool {
		checks++
		if checks == 1 {
			e.rs.RevokeJWT(relayserver.RevocationEvent{Subject: acct, Reason: relayserver.RevocationReasonAccountDeleted})
		}
		return false
	}
	code, body := e.put(signedReg(newIdent(t), acct, "dev-1", "ios", iosToken, "production", now()), ent)
	if code != 403 || !strings.Contains(body, "relay entitlement revoked") {
		t.Fatalf("register: %d %s, want 403 revoked", code, body)
	}
	if n := e.push.Stats().Registered; n != 0 {
		t.Fatalf("%d registrations left", n)
	}
}
