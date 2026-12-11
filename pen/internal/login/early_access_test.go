package login_test

import (
	"bytes"
	"context"
	"crypto/sha256"
	"encoding/binary"
	"errors"
	"net/http"
	"net/http/httptest"
	"sync/atomic"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/login"
	"github.com/goat-si/goat/apps/pen/internal/logintest"
)

func TestEarlyAccessCodeValidation(t *testing.T) {
	for _, good := range []string{"GOAT-AB12-CD34", "  goat-9z0a-xy78  ", "GoAt-0000-ZZZZ"} {
		if !login.ValidEarlyAccessCode(good) {
			t.Fatalf("ValidEarlyAccessCode(%q) = false, want true", good)
		}
	}
	for _, bad := range []string{"", "GOAT-123-4567", "GOAT-12345-6789", "TEST-1234-5678", "GOAT-1234-567!", "GOAT_1234_5678"} {
		if login.ValidEarlyAccessCode(bad) {
			t.Fatalf("ValidEarlyAccessCode(%q) = true, want false", bad)
		}
	}
}

func TestRedeemEarlyAccessMessageMatchesGoatCloudTranscript(t *testing.T) {
	const accountID = "acct_interop_01"
	const code = "  goat-ab12-cd34 "
	const ts uint64 = 1_796_558_400_123

	got := login.RedeemEarlyAccessMessage(accountID, code, ts)
	codeSum := sha256.Sum256([]byte("GOAT-AB12-CD34"))
	var want []byte
	want = append(want, "pen-login/1 early-access-redeem"...)
	want = append(want, accountID...)
	want = append(want, 0)
	want = append(want, codeSum[:]...)
	want = binary.BigEndian.AppendUint64(want, ts)

	if !bytes.Equal(got, want) {
		t.Fatalf("RedeemEarlyAccessMessage mismatch:\n got %x\nwant %x", got, want)
	}
}

func TestEarlyAccessRedeemAndStatusRoundTripAndNegatives(t *testing.T) {
	srv := logintest.New()
	now := time.Date(2026, 12, 6, 12, 0, 0, 0, time.UTC)
	srv.SetNow(func() time.Time { return now })
	srv.Start()
	defer srv.Close()

	id1, err := ident.Generate(nil)
	if err != nil {
		t.Fatal(err)
	}
	id2, err := ident.Generate(nil)
	if err != nil {
		t.Fatal(err)
	}
	unregistered, err := ident.Generate(nil)
	if err != nil {
		t.Fatal(err)
	}

	srv.RegisterNode("acct_ea_1", "mesh_ea_1", id1, "mbp")
	srv.RegisterNode("acct_ea_2", "mesh_ea_2", id2, "cc-01")
	srv.RegisterBearerToken("waitlist-bearer-1", "acct_ea_1")
	srv.RegisterBearerToken("waitlist-bearer-unreg", "acct_waitlist_only")

	srv.AddEarlyAccessCode(logintest.EarlyAccessCode{
		Code:        "GOAT-A1B2-C3D4",
		MaxUses:     1,
		Tier:        "free",
		Entitlement: "signed-ea-jwt-1",
	})
	srv.AddEarlyAccessCode(logintest.EarlyAccessCode{
		Code:        "GOAT-WAIT-0001",
		MaxUses:     1,
		Tier:        "free",
		Entitlement: "signed-ea-jwt-waitlist",
	})
	srv.AddEarlyAccessCode(logintest.EarlyAccessCode{
		Code:        "GOAT-ULTR-9999",
		MaxUses:     1,
		Tier:        "ultra",
		Entitlement: "signed-ea-jwt-ultra",
	})
	srv.AddEarlyAccessCode(logintest.EarlyAccessCode{
		Code:      "GOAT-EXPD-0001",
		MaxUses:   5,
		ExpiresAt: now.Add(-time.Minute),
	})
	srv.AddEarlyAccessCode(logintest.EarlyAccessCode{
		Code:    "GOAT-REVK-0001",
		MaxUses: 5,
		Revoked: true,
	})

	cl := login.New(srv.URL)
	ctx := context.Background()

	// Initial GET /v1/early-access/status requires valid Bearer and normalizes M2's
	// {status:"active", tier:"waitlist", relayAllowed:false} to Status="waitlist".
	if _, err := cl.EarlyAccessStatus(ctx, ""); err == nil {
		t.Fatal("EarlyAccessStatus accepted empty bearer")
	}
	st, err := cl.EarlyAccessStatus(ctx, "waitlist-bearer-1")
	if err != nil {
		t.Fatalf("initial EarlyAccessStatus: %v", err)
	}
	if st.Status != "waitlist" || st.RelayAllowed || st.Tier != "waitlist" {
		t.Fatalf("initial status = %+v, want waitlist / relayAllowed=false", st)
	}

	// Non-loopback plain http:// MUST fail closed for Bearer auth.
	cleartext := login.New("http://evil.example")
	if _, err := cleartext.EarlyAccessStatus(ctx, "waitlist-bearer-1"); err == nil {
		t.Fatal("EarlyAccessStatus sent bearer over cleartext non-loopback http://")
	}
	if _, err := cleartext.RedeemEarlyAccessCode(ctx, nil, "", "waitlist-bearer-1", "GOAT-A1B2-C3D4", now); err == nil {
		t.Fatal("RedeemEarlyAccessCode sent bearer over cleartext non-loopback http://")
	}

	// Client-side format validation rejects malformed code before hitting server.
	if _, err := cl.RedeemEarlyAccessCode(ctx, id1, "acct_ea_1", "", "BAD-CODE", now); !errors.Is(err, login.ErrInvalidEarlyAccessCode) {
		t.Fatalf("malformed code err = %v, want ErrInvalidEarlyAccessCode", err)
	}

	// Unknown, expired, and revoked codes fail closed.
	if _, err := cl.RedeemEarlyAccessCode(ctx, id1, "acct_ea_1", "", "GOAT-NONE-9999", now); !errors.Is(err, login.ErrInvalidEarlyAccessCode) {
		t.Fatalf("unknown code err = %v, want ErrInvalidEarlyAccessCode", err)
	}
	if _, err := cl.RedeemEarlyAccessCode(ctx, id1, "acct_ea_1", "", "GOAT-EXPD-0001", now); !errors.Is(err, login.ErrExpiredEarlyAccessCode) {
		t.Fatalf("expired code err = %v, want ErrExpiredEarlyAccessCode", err)
	}
	if _, err := cl.RedeemEarlyAccessCode(ctx, id1, "acct_ea_1", "", "GOAT-REVK-0001", now); !errors.Is(err, login.ErrRevokedEarlyAccessCode) {
		t.Fatalf("revoked code err = %v, want ErrRevokedEarlyAccessCode", err)
	}

	// Unregistered node without valid Bearer cannot redeem via PoP.
	if _, err := cl.RedeemEarlyAccessCode(ctx, unregistered, "acct_ea_1", "", "GOAT-A1B2-C3D4", now); err == nil {
		t.Fatal("unregistered node redeemed early access via PoP, want error")
	}

	// Unregistered waitlist account CAN redeem via Bearer token (matching goat-cloud).
	waitlistRes, err := cl.RedeemEarlyAccessCode(ctx, nil, "", "waitlist-bearer-unreg", "GOAT-WAIT-0001", now)
	if err != nil {
		t.Fatalf("waitlist Bearer redeem: %v", err)
	}
	if !waitlistRes.Redeemed || waitlistRes.Status != "early_access" || !waitlistRes.RelayAllowed || waitlistRes.Entitlement != "signed-ea-jwt-waitlist" {
		t.Fatalf("waitlist redeem = %+v, want redeemed + early_access + entitlement", waitlistRes)
	}

	// Stale/expired Bearer on registered node automatically falls back to M2 PoP transcript!
	got, err := cl.RedeemEarlyAccessCode(ctx, id1, "acct_ea_1", "expired-bearer-triggers-401", "  goat-a1b2-c3d4 ", now)
	if err != nil {
		t.Fatalf("RedeemEarlyAccessCode (401 -> PoP fallback): %v", err)
	}
	if !got.Redeemed || got.Status != "early_access" || !got.RelayAllowed || got.Tier != "free" ||
		got.MaxHosts == nil || *got.MaxHosts != 3 ||
		got.MaxPhones == nil || *got.MaxPhones != 2 ||
		got.AllowProxy || got.CapBytes != 200<<30 || got.Entitlement != "signed-ea-jwt-1" {
		t.Fatalf("redeemed status = %+v, want free (3 hosts, 2 phones, 200GiB, allowProxy=false)", got)
	}

	// Status with newly minted Bearer reflects unlocked active/free account.
	st2, err := cl.EarlyAccessStatus(ctx, got.Entitlement)
	if err != nil || !st2.RelayAllowed || st2.Tier != "free" || st2.ActiveHosts == nil || *st2.ActiveHosts != 1 {
		t.Fatalf("post-redeem status = %+v (err=%v), want active/free/activeHosts=1", st2, err)
	}

	// Double-redeem of same tier by same account rejected with ErrAlreadyRedeemedEarly.
	if _, err := cl.RedeemEarlyAccessCode(ctx, id1, "acct_ea_1", got.Entitlement, "GOAT-A1B2-C3D4", now); !errors.Is(err, login.ErrAlreadyRedeemedEarly) {
		t.Fatalf("double redeem err = %v, want ErrAlreadyRedeemedEarly", err)
	}

	// Upgrade to ultra unlocks 100 hosts, unlimited phones, unlimited relay cap, and no proxy.
	ultra, err := cl.RedeemEarlyAccessCode(ctx, id1, "acct_ea_1", got.Entitlement, "GOAT-ULTR-9999", now)
	if err != nil {
		t.Fatalf("upgrade to ultra: %v", err)
	}
	if ultra.Tier != "ultra" || !ultra.RelayAllowed || !ultra.Unmetered ||
		ultra.MaxHosts == nil || *ultra.MaxHosts != 100 ||
		ultra.MaxPhones != nil || ultra.CapBytes != 0 || ultra.AllowProxy {
		t.Fatalf("ultra status = %+v, want ultra (100 hosts, unlimited phones/cap, allowProxy=false)", ultra)
	}

	// Exhausted single-use code rejected for second account with ErrExhaustedEarlyAccessCode.
	if _, err := cl.RedeemEarlyAccessCode(ctx, id2, "acct_ea_2", "", "GOAT-A1B2-C3D4", now); !errors.Is(err, login.ErrExhaustedEarlyAccessCode) {
		t.Fatalf("exhausted code err = %v, want ErrExhaustedEarlyAccessCode", err)
	}
}

func TestLoginClientRefusesRedirectsAndNeverForwardsSecrets(t *testing.T) {
	var targetHits atomic.Int32
	target := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		targetHits.Add(1)
		w.WriteHeader(http.StatusOK)
	}))
	defer target.Close()

	redirector := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		http.Redirect(w, r, target.URL+r.URL.Path, http.StatusTemporaryRedirect)
	}))
	defer redirector.Close()

	cl := login.New(redirector.URL)
	ctx := context.Background()
	if _, err := cl.EarlyAccessStatus(ctx, "secret-bearer-token"); err == nil {
		t.Fatal("EarlyAccessStatus succeeded across 307 redirect, want error")
	}
	if _, err := cl.RedeemEarlyAccessCode(ctx, nil, "", "secret-bearer-token", "GOAT-AB12-CD34", time.Now()); err == nil {
		t.Fatal("RedeemEarlyAccessCode succeeded across 307 redirect, want error")
	}
	if targetHits.Load() != 0 {
		t.Fatalf("redirect target received %d requests, want 0 (secrets must never follow redirects)", targetHits.Load())
	}
}
