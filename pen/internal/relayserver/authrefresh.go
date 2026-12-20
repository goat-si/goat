package relayserver

import (
	"fmt"

	"github.com/goat-si/goat/apps/pen/internal/wire"
	"strconv"
	"strings"
	"time"
)

// In-band entitlement renewal (contract "Entitlement renewal on the uplink", v1.21).
//
// A relay that checks entitlements reads an uplink's token on the upgrade and ends the uplink 4403 when that token
// expires (armEntitlementExpiry). Without a way to hand it a fresh token, a node had to replace its uplink with a new
// socket every renewal, and the relay ends every session of an uplink it replaces. After authentication this relay
// sends AuthRefreshCap; a node that sees it sends "auth:<seq>:<token>" on the live uplink, and the relay verifies the
// token as it would on an upgrade, requires the same node and account and a later expiry, makes it the uplink's
// entitlement and answers "auth-ok:<seq>:<exp>". Anything else is answered "auth-no:<seq>:<reason>" and changes
// nothing: the uplink runs on its current token until that expires. A relay from before v1.21 sends no capability, and
// a node sends no renewal to it (the relay would end the uplink for an unknown message).

// AuthRefreshCap is the text a relay sends an uplink after authentication when it takes in-band renewals.
const AuthRefreshCap = wire.AuthRefreshCap

const (
	authRefreshPrefix = wire.AuthRefreshPrefix
	// maxAuthRefreshSeq bounds the sequence number's digits.
	maxAuthRefreshSeq = 20
)

// authRefreshEvery is the least time between two renewal attempts of one uplink (a node renews minutes before expiry;
// each attempt costs a signature check). A variable for tests.
var authRefreshEvery = time.Second

// authRefreshOffered reports whether k, an uplink, may renew its entitlement in band: the relay checks entitlements,
// k authenticated with one, and no separate JWT expiry (JWTVerifier) bounds k, which a renewal would not move.
func (s *Server) authRefreshOffered(k *sock) bool {
	return !s.NoAuthRefresh && s.Entitlements != nil && k.ent != nil && k.jwtExpiresAt.IsZero()
}

// renewUplinkAuth handles one "auth:<seq>:<token>" from uplink k. rm.mu held.
func (rm *room) renewUplinkAuth(k *sock, text string) {
	seq, tok, ok := strings.Cut(strings.TrimPrefix(text, authRefreshPrefix), ":")
	if !ok || seq == "" || len(seq) > maxAuthRefreshSeq || strings.Trim(seq, "0123456789") != "" {
		rm.fail(k, CodeUnsupported)
		return
	}
	no := func(reason string) { k.out.text(fmt.Sprintf(wire.AuthRefreshNo+"%s:%s", seq, reason)) }
	s := rm.srv
	now := s.entitlementNow()
	if !k.lastAuthRefresh.IsZero() && now.Sub(k.lastAuthRefresh) < authRefreshEvery {
		no("too soon")
		return
	}
	k.lastAuthRefresh = now
	ent, err := s.verifyEntitlementTokenFor(strings.TrimSpace(tok), k.origin)
	switch {
	case err != nil:
		no("invalid entitlement")
		return
	case !ent.CanRelay():
		no("relay disabled for entitlement")
		return
	case !s.uplinkScopeOK(ent):
		no("entitlement scope denied")
		return
	case ent.NodeID == "" || ent.NodeID != k.nodeID:
		no("entitlement node mismatch")
		return
	case ent.AccountID != k.ent.AccountID:
		no("entitlement account mismatch")
		return
	case ent.ExpiresAt <= k.ent.ExpiresAt:
		no("entitlement not later")
		return
	case ent.RouteTokenHash != "":
		want, ok := DecodeRouteTokenHash(ent.RouteTokenHash)
		if !ok || !k.hasRouteTokenHash || !EqualRouteTokenDigest(k.routeTokenHash, want) {
			no("entitlement route token mismatch")
			return
		}
	case k.ent.RouteTokenHash != "" && ent.RouteTokenHash == "":
		no("entitlement route token mismatch")
		return
	}
	if f := s.Hooks.beforeAuthSwap; f != nil {
		f()
	}
	// kickEntitlements reads k.ent under s.mu alone, sessions under rm.mu: the swap holds both. The revocation check
	// is inside the same s.mu section: a revoker records its revocation before it looks for sockets under s.mu, so
	// either this check sees the revocation, or the revoker's look comes after the swap and finds the new token.
	s.mu.Lock()
	if s.Entitlements.isRevokedAt(ent, s.entitlementNow()) {
		s.mu.Unlock()
		no("relay entitlement revoked")
		return
	}
	k.ent = ent
	s.bindRoomQuotaLocked(rm, ent)
	s.mu.Unlock()
	if k.entExpiry != nil {
		k.entExpiry.Stop()
	}
	k.entGen++
	if !rm.armEntitlementExpiry(k) {
		return
	}
	k.out.text(wire.AuthRefreshOK + seq + ":" + strconv.FormatInt(ent.ExpiresAt, 10))
}
