package daemon

import (
	"context"
	"crypto/ed25519"
	"fmt"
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

// legacyRelay is entitledRelay as a relay from before contract v1.21: it takes no in-band renewal, so the node
// renews by replacing the uplink socket.
func legacyRelay(t *testing.T, pub ed25519.PublicKey) *relaytest.Server {
	t.Helper()
	rs := relaytest.NewUnstarted()
	rs.Relay.Entitlements = &relayserver.EntitlementVerifier{
		ExpectedRoom: "mesh_rotate",
		Keys:         map[string]ed25519.PublicKey{"k1": pub},
		Issuer:       "https://auth.example",
	}
	rs.Relay.RequireEntitlement = true
	rs.Relay.NoAuthRefresh = true
	rs.Start()
	t.Cleanup(rs.Close)
	return rs
}

// uplinksOfferAuthRefresh reports whether every uplink's relay offered in-band renewal.
func (d *Daemon) uplinksOfferAuthRefresh() bool {
	d.upMu.Lock()
	defer d.upMu.Unlock()
	for _, sl := range d.slots {
		if !sl.up.AuthRefreshOffered() {
			return false
		}
	}
	return len(d.slots) > 0
}

// On relays that take in-band renewals, an allowed -> allowed refresh renews every uplink on its live socket: no
// relay sees a new uplink (so none replaces the old one and ends its sessions), and each runs on the new token.
func TestAllowedEntitlementRefreshRenewsUplinksInBandWithoutNewSockets(t *testing.T) {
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
	tokA := rotateToken(t, priv, id.NodeID(), "jti_inband_a")
	tokB := rotateTokenUntil(t, priv, id.NodeID(), "jti_inband_b", time.Now().Add(55*time.Minute))
	n := startDaemonNoWait(t, ctx, Options{Store: st, ZeroRelayAnonymous: true, UplinkRenewGap: 50 * time.Millisecond})
	n.d.SetLocalAccountState(&LocalAccountState{AccountID: "acct_rotate_01", EntitlementRaw: []byte(tokA)})
	for _, rs := range []*relaytest.Server{rs1, rs2} {
		if err := rs.WaitOnline(ctx, n.d.NodeID()); err != nil {
			t.Fatal(err)
		}
	}
	waitCondition(t, 5*time.Second, n.d.uplinksOfferAuthRefresh)
	rs1.DrainUplinks(n.d.NodeID())
	rs2.DrainUplinks(n.d.NodeID())

	if !n.d.applyRefreshedEntitlement("acct_rotate_01", "https://auth.example", tokB) {
		t.Fatal("refresh refused")
	}
	waitCondition(t, 5*time.Second, func() bool { return n.d.uplinksRenewedTo(tokB) })
	for i, rs := range []*relaytest.Server{rs1, rs2} {
		if got := rs.UplinkSockets(n.d.NodeID()); got != 1 {
			t.Fatalf("relay %d holds %d uplink sockets, want the one renewed in place", i+1, got)
		}
		short, stop := context.WithTimeout(ctx, 300*time.Millisecond)
		err := rs.NextUplink(short, n.d.NodeID())
		stop()
		if err == nil {
			t.Fatalf("relay %d saw a new uplink authenticate: the refresh replaced the socket", i+1)
		}
	}
}

func rotateToken(t *testing.T, priv ed25519.PrivateKey, nodeID, jti string) string {
	t.Helper()
	return rotateTokenUntil(t, priv, nodeID, jti, time.Now().Add(30*time.Minute))
}

// rotateTokenUntil is rotateToken expiring at exp.
func rotateTokenUntil(t *testing.T, priv ed25519.PrivateKey, nodeID, jti string, exp time.Time) string {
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
		ExpiresAt:    exp.Unix(),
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
	rs1, rs2 := legacyRelay(t, pub), legacyRelay(t, pub)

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
	// Take each relay's startup authentication event itself: the relay's uplink hook releases WaitOnline before it
	// queues that event, so after WaitOnline a DrainUplinks could run first and leave the event for the NextUplink
	// below, which would read it as a redial.
	for _, rs := range []*relaytest.Server{rs1, rs2} {
		if err := rs.NextUplink(ctx, n.d.NodeID()); err != nil {
			t.Fatalf("uplink did not come up: %v", err)
		}
	}
	// Every slot must be up on the node's side too, not only on the relays': a relay counts the node online once it
	// checked the challenge answer, a moment before the node marks that slot up, and the renewal redials at once a
	// slot it does not see up (it has no socket to keep). status().Uplink is "up" as soon as any one slot is.
	waitCondition(t, 5*time.Second, func() bool { return n.d.uplinksRenewedTo(tokA) })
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
			time.Sleep(time.Millisecond) // discipline-allow: test-fixed-sleep sampling period of the offline watcher; no result is read after it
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
	// Every retired uplink socket has ended, and each relay holds exactly the renewed one: no late close is pending
	// and no two uplinks of the node compete on a relay.
	waitCondition(t, 5*time.Second, func() bool {
		return rs1.UplinkSockets(n.d.NodeID()) == 1 && rs2.UplinkSockets(n.d.NodeID()) == 1
	})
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

// A second refresh while a renewal still waits for its relay supersedes it: the first renewal's fresh uplink is given
// up before the second starts, so a relay never holds two fresh uplinks of the node that replace each other, and every
// relay ends with one uplink on the newest token without the node going offline there.
func TestAnEntitlementRefreshDuringARenewalSupersedesItWithoutTakingARelayOffline(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()

	pub, priv := genEntKey(t)
	rs1, rs2 := legacyRelay(t, pub), legacyRelay(t, pub)
	st := shortDir(t)
	id := identity(t, st, rs1.URL, "hub")
	if err := st.SaveConfig(state.Config{Relays: []string{rs1.URL, rs2.URL}, Name: "hub"}); err != nil {
		t.Fatal(err)
	}
	if _, err := mesh.Found(st, id, "hub", 1); err != nil {
		t.Fatal(err)
	}
	tokA := rotateToken(t, priv, id.NodeID(), "jti_overlap_a")
	tokB := rotateToken(t, priv, id.NodeID(), "jti_overlap_b")
	tokC := rotateToken(t, priv, id.NodeID(), "jti_overlap_c")

	n := startDaemonNoWait(t, ctx, Options{
		Store:              st,
		ZeroRelayAnonymous: true,
		UplinkRenewGap:     50 * time.Millisecond,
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
	waitCondition(t, 5*time.Second, func() bool { return n.d.uplinksRenewedTo(tokA) })

	var offline atomic.Value
	stopWatch, watched := make(chan struct{}), make(chan struct{})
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
			time.Sleep(time.Millisecond) // discipline-allow: test-fixed-sleep sampling period of the offline watcher; no result is read after it
		}
	}()
	stop := func() {
		select {
		case <-stopWatch:
		default:
			close(stopWatch)
		}
		<-watched
	}
	defer stop()

	// Relay 1 holds the first renewal's answer; the second refresh comes while it waits.
	release := rs1.HoldNextUplinkMessage()
	if !n.d.applyRefreshedEntitlement("acct_rotate_01", "https://auth.example", tokB) {
		t.Fatal("first refresh refused")
	}
	waitCondition(t, 5*time.Second, func() bool { return rs1.UplinkSockets(n.d.NodeID()) == 2 })
	if !n.d.applyRefreshedEntitlement("acct_rotate_01", "https://auth.example", tokC) {
		t.Fatal("second refresh refused")
	}
	release()

	// The first renewal finishes on relay 1 once its answer goes through; the second then moves both relays to tokC.
	// Each relay settles on one uplink on tokC and the node never left either.
	waitCondition(t, 10*time.Second, func() bool {
		return rs1.UplinkSockets(n.d.NodeID()) == 1 && rs2.UplinkSockets(n.d.NodeID()) == 1 && n.d.uplinksRenewedTo(tokC)
	})
	stop()
	if who := offline.Load(); who != nil {
		t.Fatalf("the node went offline on %v while one renewal superseded another", who)
	}
}

// A relay may take a renewal uplink the node already gave up (its answer was on the way when the renewal timed out):
// the relay then replaces the node's live uplink with a socket the node has closed. The evicted uplink dials again at
// once instead of waiting out the replaced backoff, so the relay has the node back within a dial.
func TestARenewalUplinkTheRelayTakesAfterItWasGivenUpDoesNotStrandTheRelay(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()

	pub, priv := genEntKey(t)
	rs1 := legacyRelay(t, pub)
	st := shortDir(t)
	id := identity(t, st, rs1.URL, "hub")
	if _, err := mesh.Found(st, id, "hub", 1); err != nil {
		t.Fatal(err)
	}
	tokA := rotateToken(t, priv, id.NodeID(), "jti_late_a")
	tokB := rotateToken(t, priv, id.NodeID(), "jti_late_b")

	var abandoned atomic.Bool
	n := startDaemonNoWait(t, ctx, Options{
		Store:              st,
		ZeroRelayAnonymous: true,
		Logf: func(format string, args ...any) {
			if msg := fmt.Sprintf(format, args...); strings.Contains(msg, "did not take the renewed uplink in time") {
				abandoned.Store(true)
			}
			t.Logf(format, args...)
		},
		UplinkRenewTimeout: 300 * time.Millisecond,
		// A replaced uplink would wait 20 s: the test's bound only lets the at-once redial through.
		ReplacedBackoff:    20 * time.Second,
		ReplacedMaxBackoff: 20 * time.Second,
	})
	n.d.SetLocalAccountState(&LocalAccountState{AccountID: "acct_rotate_01", EntitlementRaw: []byte(tokA)})
	if err := rs1.WaitOnline(ctx, n.d.NodeID()); err != nil {
		t.Fatal(err)
	}
	waitCondition(t, 5*time.Second, func() bool { return n.d.uplinksRenewedTo(tokA) })

	release := rs1.HoldNextUplinkMessage()
	if !n.d.applyRefreshedEntitlement("acct_rotate_01", "https://auth.example", tokB) {
		t.Fatal("refresh refused")
	}
	// The renewal times out and gives its fresh uplink up; the old uplink stays.
	waitCondition(t, 5*time.Second, abandoned.Load)
	if !rs1.Online(n.d.NodeID()) {
		t.Fatal("the relay lost the node when the renewal timed out")
	}
	rs1.DrainUplinks(n.d.NodeID())

	// The held answer now authenticates the closed socket: the relay evicts the live uplink for it.
	release()
	if err := rs1.NextUplink(ctx, n.d.NodeID()); err != nil {
		t.Fatal(err)
	}
	// Within a few seconds (not the 20 s replaced backoff) the node is back on the relay, on the new token.
	waitCondition(t, 5*time.Second, func() bool {
		return rs1.Online(n.d.NodeID()) && rs1.UplinkSockets(n.d.NodeID()) == 1 && n.d.uplinksRenewedTo(tokB)
	})
}

// A waitlist token is sent intact, so an entitlement-aware relay rejects it rather than accepting an anonymous uplink.
func TestAnUplinkWithWaitlistEntitlementIsRejected(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
	defer cancel()
	pub, priv := genEntKey(t)
	rs := relaytest.NewUnstarted()
	rs.Relay.Entitlements = &relayserver.EntitlementVerifier{Keys: map[string]ed25519.PublicKey{"k1": pub}, Issuer: "https://auth.example"}
	rs.Start()
	defer rs.Close()
	st := shortDir(t)
	id := identity(t, st, rs.URL, "hub")
	if _, err := mesh.Found(st, id, "hub", 1); err != nil {
		t.Fatal(err)
	}
	waitlisted, err := relayserver.SignEntitlement(priv, "k1", relayserver.Entitlement{
		AccountID: "acct_waitlist", NodeID: id.NodeID(), Scopes: []string{"account"}, Tier: "waitlist",
		RelayAllowed: false, IssuedAt: time.Now().Unix(), ExpiresAt: time.Now().Add(30 * time.Minute).Unix(),
		Issuer: "https://auth.example",
	})
	if err != nil {
		t.Fatal(err)
	}
	rejected := make(chan struct{}, 1)
	n := startDaemonNoWait(t, ctx, Options{Store: st, Logf: func(format string, args ...any) {
		if strings.Contains(fmt.Sprintf(format, args...), "uplink rejected with HTTP 403") {
			select {
			case rejected <- struct{}{}:
			default:
			}
		}
	}})
	n.d.SetLocalAccountState(&LocalAccountState{AccountID: "acct_waitlist", EntitlementRaw: []byte(waitlisted)})
	n.d.redialUplinks()
	select {
	case <-rejected:
	case <-ctx.Done():
		t.Fatal("relay did not reject waitlist token")
	}
	if rs.Online(n.d.NodeID()) {
		t.Fatal("relay accepted a waitlist uplink")
	}
}
