package login_test

import (
	"context"
	"errors"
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
	srv.AddEarlyAccessCode(logintest.EarlyAccessCode{
		Code:        "GOAT-A1B2-C3D4",
		MaxUses:     1,
		Tier:        "free",
		Entitlement: "signed-ea-jwt-1",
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

	// Initial status is waitlist with relayAllowed=false.
	st, err := cl.EarlyAccessStatus(ctx, id1, now)
	if err != nil {
		t.Fatalf("initial EarlyAccessStatus: %v", err)
	}
	if st.Status != "waitlist" || st.RelayAllowed {
		t.Fatalf("initial status = %+v, want waitlist / relayAllowed=false", st)
	}

	// Client-side format validation rejects malformed code before hitting server.
	if _, err := cl.RedeemEarlyAccessCode(ctx, id1, "BAD-CODE", now); !errors.Is(err, login.ErrInvalidEarlyAccessCode) {
		t.Fatalf("malformed code err = %v, want ErrInvalidEarlyAccessCode", err)
	}

	// Unknown, expired, and revoked codes fail closed.
	if _, err := cl.RedeemEarlyAccessCode(ctx, id1, "GOAT-NONE-9999", now); !errors.Is(err, login.ErrInvalidEarlyAccessCode) {
		t.Fatalf("unknown code err = %v, want ErrInvalidEarlyAccessCode", err)
	}
	if _, err := cl.RedeemEarlyAccessCode(ctx, id1, "GOAT-EXPD-0001", now); !errors.Is(err, login.ErrExpiredEarlyAccessCode) {
		t.Fatalf("expired code err = %v, want ErrExpiredEarlyAccessCode", err)
	}
	if _, err := cl.RedeemEarlyAccessCode(ctx, id1, "GOAT-REVK-0001", now); !errors.Is(err, login.ErrRevokedEarlyAccessCode) {
		t.Fatalf("revoked code err = %v, want ErrRevokedEarlyAccessCode", err)
	}

	// Unregistered node cannot redeem.
	if _, err := cl.RedeemEarlyAccessCode(ctx, unregistered, "GOAT-A1B2-C3D4", now); err == nil {
		t.Fatal("unregistered node redeemed early access, want error")
	}

	// Valid lowercase/whitespace code redeems and upgrades account to early_access (free: 3 hosts, 2 phones, 200 GiB).
	got, err := cl.RedeemEarlyAccessCode(ctx, id1, "  goat-a1b2-c3d4 ", now)
	if err != nil {
		t.Fatalf("RedeemEarlyAccessCode: %v", err)
	}
	if got.Status != "early_access" || !got.RelayAllowed || got.Tier != "free" ||
		got.MaxHosts == nil || *got.MaxHosts != 3 ||
		got.MaxPhones == nil || *got.MaxPhones != 2 ||
		got.AllowProxy || got.CapBytes != 200<<30 || got.Entitlement != "signed-ea-jwt-1" {
		t.Fatalf("redeemed status = %+v, want free (3 hosts, 2 phones, 200GiB, allowProxy=false)", got)
	}

	// Status reflects unlocked early_access.
	st2, err := cl.EarlyAccessStatus(ctx, id1, now)
	if err != nil || st2.Status != "early_access" || !st2.RelayAllowed {
		t.Fatalf("post-redeem status = %+v (err=%v), want early_access", st2, err)
	}

	// Double-redeem of same tier by same account rejected with ErrAlreadyRedeemedEarly.
	if _, err := cl.RedeemEarlyAccessCode(ctx, id1, "GOAT-A1B2-C3D4", now); !errors.Is(err, login.ErrAlreadyRedeemedEarly) {
		t.Fatalf("double redeem err = %v, want ErrAlreadyRedeemedEarly", err)
	}

	// Upgrade to ultra unlocks 100 hosts, unlimited phones, unlimited relay cap, and no proxy.
	ultra, err := cl.RedeemEarlyAccessCode(ctx, id1, "GOAT-ULTR-9999", now)
	if err != nil {
		t.Fatalf("upgrade to ultra: %v", err)
	}
	if ultra.Tier != "ultra" || !ultra.RelayAllowed ||
		ultra.MaxHosts == nil || *ultra.MaxHosts != 100 ||
		ultra.MaxPhones != nil || ultra.CapBytes != 0 || ultra.AllowProxy {
		t.Fatalf("ultra status = %+v, want ultra (100 hosts, unlimited phones/cap, allowProxy=false)", ultra)
	}

	// Exhausted single-use code rejected for second account with ErrExhaustedEarlyAccessCode.
	if _, err := cl.RedeemEarlyAccessCode(ctx, id2, "GOAT-A1B2-C3D4", now); !errors.Is(err, login.ErrExhaustedEarlyAccessCode) {
		t.Fatalf("exhausted code err = %v, want ErrExhaustedEarlyAccessCode", err)
	}
}
