package relay_test

import (
	"context"
	"crypto/ed25519"
	"crypto/rand"
	"errors"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/relayserver"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
)

func entitledRelay(t *testing.T, legacy bool) (*relaytest.Server, ed25519.PrivateKey) {
	t.Helper()
	pub, priv, err := ed25519.GenerateKey(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	rs := relaytest.NewUnstarted()
	rs.Relay.Entitlements = &relayserver.EntitlementVerifier{Keys: map[string]ed25519.PublicKey{"k1": pub}, Skew: 50 * time.Millisecond}
	rs.Relay.RequireEntitlement = true
	rs.Relay.NoAuthRefresh = legacy
	rs.Start()
	t.Cleanup(rs.Close)
	return rs, priv
}

func uplinkToken(t *testing.T, priv ed25519.PrivateKey, id *ident.Identity, exp time.Time) string {
	t.Helper()
	tok, err := relayserver.SignEntitlement(priv, "k1", relayserver.Entitlement{AccountID: "acct_up", Tier: "pro",
		RelayAllowed: true, NodeID: id.NodeID(), Scopes: []string{"uplink", "client"}, IssuedAt: time.Now().Unix(),
		ExpiresAt: exp.Unix()})
	if err != nil {
		t.Fatal(err)
	}
	return tok
}

// An uplink hands its relay a renewed entitlement on the live socket: no new socket, no 4409, and the uplink and the
// session it carries outlive the token it dialed with.
func TestAnUplinkRenewsItsEntitlementOnTheLiveSocket(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()
	rs, priv := entitledRelay(t, false)
	id := newID(t)
	oldExp := time.Now().Add(1500 * time.Millisecond)
	tok := uplinkToken(t, priv, id, oldExp)
	u := relay.NewUplink(rs.URL, id)
	u.Entitlement = func() string { return tok }
	ev := make(chan bool, 16)
	u.OnState = func(up bool) { ev <- up }
	go u.Run(ctx)
	if !<-ev {
		t.Fatal("uplink did not come up")
	}
	if err := rs.WaitOnline(ctx, id.NodeID()); err != nil {
		t.Fatal(err)
	}
	eventually(t, "the relay's renewal capability", u.AuthRefreshOffered)
	c, n := session(t, relay.WithEntitlement(ctx, uplinkToken(t, priv, id, time.Now().Add(time.Hour))), rs.URL, id.NodeID(), u)

	if err := u.RefreshAuth(ctx, uplinkToken(t, priv, id, time.Now().Add(time.Hour))); err != nil {
		t.Fatalf("RefreshAuth: %v", err)
	}
	time.Sleep(time.Until(oldExp.Add(500 * time.Millisecond))) // discipline-allow: test-fixed-sleep waits out the old entitlement's expiry, which the relay enforces on its own timer
	select {
	case up := <-ev:
		t.Fatalf("uplink state changed to %v at the old token's expiry", up)
	default:
	}
	if err := c.Send([]byte("still here")); err != nil {
		t.Fatal(err)
	}
	if got, err := n.Recv(ctx); err != nil || string(got) != "still here" {
		t.Fatalf("session after the renewal: %q %v", got, err)
	}
	if got := rs.UplinkSockets(id.NodeID()); got != 1 {
		t.Fatalf("%d uplink sockets at the relay, want the one renewed in place", got)
	}
}

// A relay that does not take renewals (before contract v1.21) offers none, and RefreshAuth says so without sending
// anything the relay would end the uplink for.
func TestRefreshAuthOnARelayWithoutTheCapabilitySendsNothing(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()
	rs, priv := entitledRelay(t, true)
	id := newID(t)
	tok := uplinkToken(t, priv, id, time.Now().Add(time.Hour))
	u := relay.NewUplink(rs.URL, id)
	u.PingInterval = 200 * time.Millisecond
	u.Entitlement = func() string { return tok }
	ev := make(chan bool, 16)
	u.OnState = func(up bool) { ev <- up }
	go u.Run(ctx)
	if !<-ev {
		t.Fatal("uplink did not come up")
	}
	if err := rs.NextUplinkPing(ctx, id.NodeID()); err != nil {
		t.Fatal(err)
	}
	if err := u.RefreshAuth(ctx, tok); !errors.Is(err, relay.ErrAuthRefreshUnsupported) {
		t.Fatalf("RefreshAuth on a relay without the capability: %v, want ErrAuthRefreshUnsupported", err)
	}
	if err := rs.NextUplinkPing(ctx, id.NodeID()); err != nil {
		t.Fatal(err)
	}
	select {
	case up := <-ev:
		t.Fatalf("uplink state changed to %v", up)
	default:
	}
}

// A relay that ends a live uplink 4403 (its entitlement expired, or was refused on renewal) asks the node for a fresh
// one, as a 401 or 403 on the upgrade does: otherwise the uplink would redial with the same expired token.
func TestAnUplinkEnded4403AsksForAFreshEntitlement(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()
	rs, priv := entitledRelay(t, true)
	id := newID(t)
	tok := uplinkToken(t, priv, id, time.Now().Add(1500*time.Millisecond))
	u := relay.NewUplink(rs.URL, id)
	// No redial within the test: only the live socket's 4403 can ask.
	u.MinBackoff, u.MaxBackoff = time.Hour, time.Hour
	u.Entitlement = func() string { return tok }
	rejected := make(chan int, 4)
	u.OnAuthRejected = func(status int) { rejected <- status }
	ev := make(chan bool, 16)
	u.OnState = func(up bool) { ev <- up }
	go u.Run(ctx)
	if !<-ev {
		t.Fatal("uplink did not come up")
	}
	if <-ev {
		t.Fatal("uplink came up twice")
	}
	select {
	case status := <-rejected:
		if status != 403 {
			t.Fatalf("OnAuthRejected(%d), want 403", status)
		}
	case <-time.After(5 * time.Second):
		t.Fatal("an uplink the relay ended 4403 did not ask for a fresh entitlement")
	}
}
