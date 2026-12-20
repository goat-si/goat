package relayserver

import (
	"crypto/sha256"
	"crypto/subtle"
	"encoding/hex"
	"net/http"
	"strings"
)

const (
	// RouteTokenHeader carries an optional stateless publisher route preimage token ("rt-...") on
	// /v1/node/<nodeId> WebSocket upgrade requests.
	RouteTokenHeader = "X-GOAT-Route-Token"
	// RouteTokenPrefix prefixes every valid publisher route preimage token.
	RouteTokenPrefix = "rt-"

	routeTokenMinBodyLen   = 16
	routeTokenMaxBodyLen   = 256
	routeTokenDigestDomain = "goat2-pen-relay-route-token-v1\x00"
)

// ValidRouteToken reports whether token is a well-formed publisher route preimage token:
// starts with "rt-" followed by 16..=256 ASCII URL-safe bytes [A-Za-z0-9_-] with no whitespace.
func ValidRouteToken(token string) bool {
	if !strings.HasPrefix(token, RouteTokenPrefix) {
		return false
	}
	body := token[len(RouteTokenPrefix):]
	if len(body) < routeTokenMinBodyLen || len(body) > routeTokenMaxBodyLen {
		return false
	}
	for i := 0; i < len(body); i++ {
		c := body[i]
		ok := (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || (c >= '0' && c <= '9') || c == '-' || c == '_'
		if !ok {
			return false
		}
	}
	return true
}

// ValidRouteTokenHash reports whether h is a canonical 64-character lowercase hex SHA-256 digest.
func ValidRouteTokenHash(h string) bool {
	if len(h) != sha256.Size*2 {
		return false
	}
	for i := 0; i < len(h); i++ {
		c := h[i]
		if !((c >= '0' && c <= '9') || (c >= 'a' && c <= 'f')) {
			return false
		}
	}
	return true
}

// RouteTokenDigest returns the domain-separated SHA-256 commitment of a valid "rt-*" preimage.
// The digest hashes the full token bytes including the "rt-" prefix.
func RouteTokenDigest(token string) ([sha256.Size]byte, bool) {
	var zero [sha256.Size]byte
	if !ValidRouteToken(token) {
		return zero, false
	}
	h := sha256.New()
	h.Write([]byte(routeTokenDigestDomain))
	h.Write([]byte(token))
	var out [sha256.Size]byte
	copy(out[:], h.Sum(nil))
	return out, true
}

// RouteTokenHash returns the canonical lowercase hex SHA-256 commitment for a valid "rt-*" token.
func RouteTokenHash(token string) (string, bool) {
	digest, ok := RouteTokenDigest(token)
	if !ok {
		return "", false
	}
	return hex.EncodeToString(digest[:]), true
}

// DecodeRouteTokenHash parses a canonical 64-character lowercase hex route token commitment.
func DecodeRouteTokenHash(h string) ([sha256.Size]byte, bool) {
	var out [sha256.Size]byte
	if !ValidRouteTokenHash(h) {
		return out, false
	}
	n, err := hex.Decode(out[:], []byte(h))
	if err != nil || n != sha256.Size {
		return [sha256.Size]byte{}, false
	}
	return out, true
}

// EqualRouteTokenDigest compares two 32-byte route token digests in constant time.
func EqualRouteTokenDigest(a, b [sha256.Size]byte) bool {
	return subtle.ConstantTimeCompare(a[:], b[:]) == 1
}

// VerifyRouteTokenPreimage checks in constant time whether token is a valid "rt-*" preimage for expected.
func VerifyRouteTokenPreimage(token string, expected [sha256.Size]byte) bool {
	got, ok := RouteTokenDigest(token)
	if !ok {
		return false
	}
	return EqualRouteTokenDigest(got, expected)
}

// extractRouteTokenHeader inspects all X-GOAT-Route-Token header values to prevent multi-header
// smuggling. Absent -> ("" , false, true). Multiple values, blank, whitespace-padded, non-ASCII,
// or malformed tokens -> ("", true, false).
func extractRouteTokenHeader(r *http.Request) (token string, present, valid bool) {
	if r == nil {
		return "", false, true
	}
	vals := r.Header.Values(RouteTokenHeader)
	if len(vals) == 0 {
		return "", false, true
	}
	if len(vals) > 1 {
		return "", true, false
	}
	v := vals[0]
	if !ValidRouteToken(v) {
		return "", true, false
	}
	return v, true, true
}

// activeRouteTokenHash returns the route token digest bound to nodeID's live uplink, if any.
// Strict lock order: reads s.rooms under s.mu, releases s.mu, then acquires rm.mu.
func (s *Server) activeRouteTokenHash(nodeID string) ([sha256.Size]byte, bool) {
	s.mu.Lock()
	rm := s.rooms[nodeID]
	s.mu.Unlock()
	if rm == nil {
		return [sha256.Size]byte{}, false
	}
	rm.mu.Lock()
	defer rm.mu.Unlock()
	if rm.uplink == nil || !rm.uplink.hasRouteTokenHash {
		return [sha256.Size]byte{}, false
	}
	return rm.uplink.routeTokenHash, true
}

// checkUplinkRouteToken performs Stage 1 stateless preimage verification on a /v1/node/<nodeId>
// upgrade BEFORE reserve() or unauthenticated-slot eviction. Raw preimages are never retained;
// only the 32-byte digest is returned for binding onto the uplink socket.
func (s *Server) checkUplinkRouteToken(r *http.Request, nodeID string, ent *Entitlement) (digest [sha256.Size]byte, hasDigest bool, status int, msg string) {
	tok, present, valid := extractRouteTokenHeader(r)
	if present && !valid {
		return digest, false, http.StatusForbidden, "invalid route token"
	}
	if present {
		var ok bool
		digest, ok = RouteTokenDigest(tok)
		if !ok {
			return digest, false, http.StatusForbidden, "invalid route token"
		}
		hasDigest = true
	}
	if !hasDigest && s.RequireRouteToken {
		return digest, false, http.StatusForbidden, "route token required"
	}
	if ent != nil && ent.RouteTokenHash != "" {
		want, ok := DecodeRouteTokenHash(ent.RouteTokenHash)
		if !ok || !hasDigest || !EqualRouteTokenDigest(digest, want) {
			return [sha256.Size]byte{}, false, http.StatusForbidden, "invalid route token preimage"
		}
	}
	if activeHash, bound := s.activeRouteTokenHash(nodeID); bound {
		if !hasDigest || !EqualRouteTokenDigest(digest, activeHash) {
			return [sha256.Size]byte{}, false, http.StatusForbidden, "invalid route token preimage"
		}
	}
	return digest, hasDigest, 0, ""
}
