package daemon

import (
	"context"
	"crypto/ed25519"
	"os"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relayserver"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
	"github.com/goat-si/goat/apps/pen/internal/state"
)

// entitledRelay starts a relay that refuses uplinks without a valid relay entitlement signed by pub.
func entitledRelay(t *testing.T, pub ed25519.PublicKey) *relaytest.Server {
	t.Helper()
	rs := relaytest.NewUnstarted()
	rs.Relay.Entitlements = &relayserver.EntitlementVerifier{
		ExpectedRoom: "mesh_rotate",
		Keys:         map[string]ed25519.PublicKey{"k1": pub},
		Issuer:       "https://auth.example",
	}
	rs.Relay.RequireEntitlement = true
	rs.Start()
	t.Cleanup(rs.Close)
	return rs
}

func rotateToken(t *testing.T, priv ed25519.PrivateKey, nodeID, jti string) string {
	t.Helper()
	tok, err := relayserver.SignEntitlement(priv, "k1", relayserver.Entitlement{
		Room:         "mesh_rotate",
		AccountID:    "acct_rotate_01",
		JTI:          jti,
		NodeID:       nodeID,
		Scopes:       []string{"uplink", "client"},
		Tier:         "pro",
		RelayAllowed: true,
		IssuedAt:     time.Now().Unix(),
		ExpiresAt:    time.Now().Add(30 * time.Minute).Unix(),
		Issuer:       "https://auth.example",
	})
	if err != nil {
		t.Fatal(err)
	}
	return tok
}

// An allowed -> allowed entitlement refresh (the routine renewal before a JWT expires) must keep the node reachable
// on every relay: it renews one relay's uplink at a time, and each new uplink authenticates before the old one goes,
// so no relay ever sees the node offline (production redialed every uplink at once every 25 minutes).
func TestAllowedEntitlementRefreshRenewsUplinksOneRelayAtATimeWithoutGoingOffline(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()

	pub, priv := genEntKey(t)
	rs1, rs2 := entitledRelay(t, pub), entitledRelay(t, pub)

	st := shortDir(t)
	id := identity(t, st, rs1.URL, "hub")
	if err := st.SaveConfig(state.Config{Relays: []string{rs1.URL, rs2.URL}, Name: "hub"}); err != nil {
		t.Fatal(err)
	}
	if _, err := mesh.Found(st, id, "hub", 1); err != nil {
		t.Fatal(err)
	}
	tokA := rotateToken(t, priv, id.NodeID(), "jti_rotate_a")
	tokB := rotateToken(t, priv, id.NodeID(), "jti_rotate_b")

	n := startDaemonNoWait(t, ctx, Options{
		Store:              st,
		ZeroRelayAnonymous: true,
		UplinkRenewGap:     100 * time.Millisecond,
		UplinkRenewTimeout: 10 * time.Second,
		ReplacedBackoff:    5 * time.Second,
		ReplacedMaxBackoff: 5 * time.Second,
	})
	n.d.SetLocalAccountState(&LocalAccountState{AccountID: "acct_rotate_01", EntitlementRaw: []byte(tokA)})
	for _, rs := range []*relaytest.Server{rs1, rs2} {
		if err := rs.WaitOnline(ctx, n.d.NodeID()); err != nil {
			t.Fatalf("uplink did not come up: %v", err)
		}
	}
	waitCondition(t, 5*time.Second, func() bool { return n.d.status().Uplink == "up" })
	rs1.DrainUplinks(n.d.NodeID())
	rs2.DrainUplinks(n.d.NodeID())

	// Watch both relays for any moment the node is offline there.
	var offline atomic.Value
	stopWatch := make(chan struct{})
	watched := make(chan struct{})
	go func() {
		defer close(watched)
		for {
			select {
			case <-stopWatch:
				return
			default:
			}
			if !rs1.Online(n.d.NodeID()) {
				offline.CompareAndSwap(nil, "relay 1")
			}
			if !rs2.Online(n.d.NodeID()) {
				offline.CompareAndSwap(nil, "relay 2")
			}
			time.Sleep(time.Millisecond)
		}
	}()
	defer func() {
		select {
		case <-stopWatch:
		default:
			close(stopWatch)
		}
		<-watched
	}()

	// Relay 1 is slow to take the renewed uplink's answer.
	release := rs1.HoldNextUplinkMessage()
	if !n.d.applyRefreshedEntitlement("acct_rotate_01", "https://auth.example", tokB) {
		t.Fatal("applyRefreshedEntitlement refused a refresh for the signed-in account")
	}
	if got := n.d.entitlementToken(); got != tokB {
		t.Fatal("daemon kept the old entitlement in memory")
	}
	if raw, err := os.ReadFile(st.Path(entitlementTokenFile)); err != nil || strings.TrimSpace(string(raw)) != tokB {
		t.Fatalf("entitlement.token on disk not updated (err %v)", err)
	}

	// While relay 1 has not taken the renewed uplink, relay 2 keeps its uplink untouched and relay 1 keeps the old one.
	hold, holdCancel := context.WithTimeout(ctx, 700*time.Millisecond)
	err := rs2.NextUplink(hold, n.d.NodeID())
	holdCancel()
	if err == nil {
		t.Fatal("relay 2's uplink was redialed while relay 1's renewal was still pending: both relays renewed at once")
	}
	if who := offline.Load(); who != nil {
		t.Fatalf("the node went offline on %v during the refresh", who)
	}

	release()
	if err := rs1.NextUplink(ctx, n.d.NodeID()); err != nil {
		t.Fatalf("relay 1 never saw the renewed uplink: %v", err)
	}
	if err := rs2.NextUplink(ctx, n.d.NodeID()); err != nil {
		t.Fatalf("relay 2 never saw the renewed uplink: %v", err)
	}
	waitCondition(t, 5*time.Second, func() bool { return n.d.uplinksRenewedTo(tokB) && n.d.status().Uplink == "up" })
	// Let a late close of a retired uplink show up, if any would.
	time.Sleep(300 * time.Millisecond)
	close(stopWatch)
	<-watched
	if who := offline.Load(); who != nil {
		t.Fatalf("the node went offline on %v during the refresh", who)
	}
	for _, rs := range []*relaytest.Server{rs1, rs2} {
		if got := rs.Relay.RoomAccount(n.d.NodeID()); got != "acct_rotate_01" {
			t.Fatalf("relay RoomAccount = %q, want acct_rotate_01", got)
		}
	}
}
