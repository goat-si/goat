package daemon

import (
	"context"
	"encoding/base64"
	"testing"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/relay"
)

func TestAccountJoinRelayContextCarriesOnboardingEntitlement(t *testing.T) {
	token := "header." + base64.RawURLEncoding.EncodeToString([]byte(`{"relayAllowed":false}`)) + ".sig"
	d := &Daemon{}
	if got := relay.EntitlementOf(d.accountJoinRelayContext(context.Background(), token)); got != token {
		t.Fatal("join dropped onboarding entitlement")
	}
}

func TestWaitlistUplinkSendsToken(t *testing.T) {
	token := "header." + base64.RawURLEncoding.EncodeToString([]byte(`{"relayAllowed":false}`)) + ".sig"
	id, err := ident.Generate(nil)
	if err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithCancel(context.Background())
	cancel()
	d := &Daemon{runCtx: ctx, id: id, opt: Options{Logf: func(string, ...any) {}}, localAcct: &LocalAccountState{AccountID: "acct", EntitlementRaw: []byte(token)}}
	slot := d.newSlotLocked("https://relay.example", "", nil)
	defer slot.cancel()
	if got := slot.up.Entitlement(); got != token {
		t.Fatalf("uplink token = %q; want the waitlist token", got)
	}
}

func TestWaitlistTokenDoesNotPermitGatedUplinks(t *testing.T) {
	token := "header." + base64.RawURLEncoding.EncodeToString([]byte(`{"relayAllowed":false}`)) + ".sig"
	d := &Daemon{opt: Options{ZeroRelayAnonymous: true}, localAcct: &LocalAccountState{AccountID: "acct", EntitlementRaw: []byte(token)}}
	if d.allowRelayUplinks() {
		t.Fatal("waitlisted account allowed relay uplinks")
	}
}

func TestStrictRelayRequiresAllowedEntitlement(t *testing.T) {
	d := &Daemon{opt: Options{StrictRelayEntitlement: true}, localAcct: &LocalAccountState{AccountID: "acct"}}
	if d.allowRelayUplinks() {
		t.Fatal("strict mode allowed account without entitlement")
	}
	d.localAcct.EntitlementRaw = []byte("header." + base64.RawURLEncoding.EncodeToString([]byte(`{"relayAllowed":true}`)) + ".sig")
	if !d.allowRelayUplinks() {
		t.Fatal("strict mode refused allowed entitlement")
	}
}
