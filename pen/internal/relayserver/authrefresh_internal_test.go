package relayserver

import (
	"context"
	"crypto/ed25519"
	"strconv"
	"strings"
	"testing"
	"time"

	"github.com/coder/websocket"
	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// refreshLive is a relay that checks entitlements signed by priv, with a 50 ms skew so expiries show quickly.
func refreshLive(t *testing.T) (*live, ed25519.PrivateKey) {
	t.Helper()
	pub, priv := genEd25519(t)
	lv := newLive(t, DefaultLimits())
	lv.s.Entitlements = &EntitlementVerifier{Keys: map[string]ed25519.PublicKey{"k1": pub}, Skew: 50 * time.Millisecond}
	return lv, priv
}

func refreshToken(t *testing.T, priv ed25519.PrivateKey, id *ident.Identity, account string, exp time.Time, relayAllowed bool) string {
	t.Helper()
	tok, err := SignEntitlement(priv, "k1", Entitlement{
		AccountID:    account,
		Tier:         "pro",
		RelayAllowed: relayAllowed,
		NodeID:       id.NodeID(),
		IssuedAt:     time.Now().Unix(),
		ExpiresAt:    exp.Unix(),
	})
	if err != nil {
		t.Fatal(err)
	}
	return tok
}

// nextText is the next text message other than pong the relay sends n.
func (n *liveNode) nextText(t *testing.T) string {
	t.Helper()
	select {
	case s := <-n.texts:
		return s
	case err := <-n.end:
		t.Fatalf("uplink ended (%v) before the relay's text", err)
	case <-time.After(failsafe):
		t.Fatal("no text from the relay")
	}
	return ""
}

func (n *liveNode) sendText(t *testing.T, s string) {
	t.Helper()
	if err := n.ws.Write(context.Background(), websocket.MessageText, []byte(s)); err != nil {
		t.Fatal(err)
	}
}

// waitPast sleeps until at, the moment an entitlement the relay checks on a timer has run out.
func waitPast(at time.Time) {
	time.Sleep(time.Until(at)) // discipline-allow: test-fixed-sleep waits out an entitlement expiry the relay enforces on its own timer
}

// An uplink renews its entitlement on the live socket: the relay advertises the capability after authentication,
// takes a refreshed token for the same node and account with a later expiry, answers auth-ok, and no longer ends the
// uplink at the old token's expiry, so the sessions it carries live on.
func TestAnUplinkRenewsItsEntitlementInBandAndOutlivesTheOldExpiry(t *testing.T) {
	lv, priv := refreshLive(t)
	id := newID(t)
	oldExp := time.Now().Add(1500 * time.Millisecond)
	n := lv.uplinkWithAuth(t, id, "Authorization", "Bearer "+refreshToken(t, priv, id, "acct_inband", oldExp, true), "")
	if got := n.nextText(t); got != AuthRefreshCap {
		t.Fatalf("relay sent %q after authentication, want %q", got, AuthRefreshCap)
	}
	c, sid := lv.answered(t, n, false, 100)
	defer c.CloseNow()

	newExp := time.Now().Add(time.Hour)
	n.sendText(t, "auth:7:"+refreshToken(t, priv, id, "acct_inband", newExp, true))
	if got, want := n.nextText(t), "auth-ok:7:"+strconv.FormatInt(newExp.Unix(), 10); got != want {
		t.Fatalf("relay answered %q, want %q", got, want)
	}

	waitPast(oldExp.Add(500 * time.Millisecond))
	select {
	case err := <-n.end:
		t.Fatalf("the uplink ended at the old entitlement's expiry: %v", err)
	default:
	}
	if !lv.s.Online(id.NodeID()) {
		t.Fatal("the node went offline at the old entitlement's expiry")
	}
	// The session opened before the renewal still carries data.
	n.data(t, sid, 50)
	receive(t, c, 50)
}

// A renewal the relay cannot take is refused with auth-no and changes nothing: another account, another node, an
// expiry that is not later, a token that turns relaying off or a forged one. The uplink stays up until its own token
// runs out, then ends 4403 as before.
func TestAnInBandRenewalTheRelayCannotTakeIsRefusedAndChangesNothing(t *testing.T) {
	lv, priv := refreshLive(t)
	id, other := newID(t), newID(t)
	oldExp := time.Now().Add(2 * time.Second)
	n := lv.uplinkWithAuth(t, id, "Authorization", "Bearer "+refreshToken(t, priv, id, "acct_inband", oldExp, true), "")
	if got := n.nextText(t); got != AuthRefreshCap {
		t.Fatalf("relay sent %q, want %q", got, AuthRefreshCap)
	}
	later := time.Now().Add(time.Hour)
	_, forger := genEd25519(t)
	forged, err := SignEntitlement(forger, "k1", Entitlement{AccountID: "acct_inband", Tier: "pro", RelayAllowed: true,
		NodeID: id.NodeID(), IssuedAt: time.Now().Unix(), ExpiresAt: later.Unix()})
	if err != nil {
		t.Fatal(err)
	}
	for seq, tok := range []string{
		refreshToken(t, priv, id, "acct_other", later, true),
		refreshToken(t, priv, other, "acct_inband", later, true),
		refreshToken(t, priv, id, "acct_inband", oldExp, true),
		refreshToken(t, priv, id, "acct_inband", later, false),
		forged,
		"not-a-jwt",
	} {
		n.sendText(t, "auth:"+strconv.Itoa(seq)+":"+tok)
		if got := n.nextText(t); !strings.HasPrefix(got, "auth-no:"+strconv.Itoa(seq)+":") {
			t.Fatalf("refresh %d answered %q, want auth-no", seq, got)
		}
	}
	if !lv.s.Online(id.NodeID()) {
		t.Fatal("a refused renewal took the node offline")
	}
	select {
	case err := <-n.end:
		if got := websocket.CloseStatus(err); got != websocket.StatusCode(wire.CodeRelayAuth) {
			t.Fatalf("uplink ended %d (%v), want %d at the old expiry", got, err, wire.CodeRelayAuth)
		}
	case <-time.After(failsafe):
		t.Fatal("the old entitlement's expiry no longer ends the uplink")
	}
}

// A relay that does not offer the renewal (one that also checks a separate JWT expiry, or a test relay set so)
// advertises nothing, and a renewal sent anyway ends the uplink as an unknown message did before.
func TestARelayWithoutInBandRenewalAdvertisesNothing(t *testing.T) {
	lv, priv := refreshLive(t)
	lv.s.NoAuthRefresh = true
	id := newID(t)
	n := lv.uplinkWithAuth(t, id, "Authorization", "Bearer "+refreshToken(t, priv, id, "acct_inband", time.Now().Add(time.Hour), true), "")
	n.sendText(t, "ping")
	select {
	case <-n.pongs:
	case <-time.After(failsafe):
		t.Fatal("no pong")
	}
	select {
	case s := <-n.texts:
		t.Fatalf("relay without the renewal sent %q", s)
	default:
	}
}
