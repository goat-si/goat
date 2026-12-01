package relayserver

import (
	"crypto/ed25519"
	"encoding/base64"
	"encoding/json"
	"errors"
	"fmt"
	"math"
	"net/http"
	"strings"
	"time"
)

const (
	// DefaultEntitlementSkew is the default clock skew tolerance for JWT nbf/iat/exp checks.
	DefaultEntitlementSkew = 60 * time.Second
	maxEntitlementTokenLen = 8192
	minAccountIDLen        = 1
	maxAccountIDLen        = 128
	maxEntitlementKeyIDLen = 128
)

var (
	// ErrEntitlementMalformed reports a syntactically invalid or unsupported JWT entitlement.
	ErrEntitlementMalformed = errors.New("relayserver: malformed entitlement token")
	// ErrEntitlementUntrusted reports an unknown key id or invalid Ed25519 signature.
	ErrEntitlementUntrusted = errors.New("relayserver: untrusted entitlement signature")
	// ErrEntitlementExpired reports an expired or not-yet-valid entitlement.
	ErrEntitlementExpired = errors.New("relayserver: entitlement expired or not yet valid")
	// ErrEntitlementIssuer reports a mismatched issuer claim.
	ErrEntitlementIssuer = errors.New("relayserver: entitlement issuer mismatch")
	// ErrEntitlementAudience reports a mismatched audience (aud) claim.
	ErrEntitlementAudience = errors.New("relayserver: entitlement audience mismatch")
	// ErrEntitlementDenied reports an entitlement that does not permit relay usage (e.g. anonymous).
	ErrEntitlementDenied = errors.New("relayserver: relay access denied by entitlement")
)

var rawURLB64 = base64.RawURLEncoding

func isASCIIAlphaNum(c byte) bool {
	return (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || (c >= '0' && c <= '9')
}

// ValidAccountID reports whether id is a valid canonical account identifier:
// 1..=128 ASCII chars, first char [A-Za-z0-9], remaining chars [A-Za-z0-9._:-], no "..".
func ValidAccountID(id string) bool {
	if len(id) < minAccountIDLen || len(id) > maxAccountIDLen {
		return false
	}
	if !isASCIIAlphaNum(id[0]) || strings.Contains(id, "..") {
		return false
	}
	for i := 1; i < len(id); i++ {
		c := id[i]
		ok := isASCIIAlphaNum(c) || c == '_' || c == '-' || c == '.' || c == ':'
		if !ok {
			return false
		}
	}
	return true
}

// Entitlement is the verified payload of an Ed25519-signed compact JWS (alg="EdDSA") granting
// relay access and per-account metering limits.
type Entitlement struct {
	AccountID    string  `json:"accountId,omitempty"`
	Sub          string  `json:"sub,omitempty"`
	Tier         string  `json:"tier,omitempty"`
	CapBytes     uint64  `json:"capBytes,omitempty"`
	ControlRate  float64 `json:"controlRate,omitempty"`
	ControlBurst float64 `json:"controlBurst,omitempty"`
	RelayAllowed bool    `json:"relayAllowed"`
	NodeID       string  `json:"nodeId,omitempty"`
	Audience     string  `json:"aud,omitempty"`
	IssuedAt     int64   `json:"iat,omitempty"`
	NotBefore    int64   `json:"nbf,omitempty"`
	ExpiresAt    int64   `json:"exp"`
	Issuer       string  `json:"iss,omitempty"`
	KeyID        string  `json:"-"`
}

// CanRelay reports whether this entitlement authorizes relay uplinks.
func (e *Entitlement) CanRelay() bool {
	if e == nil {
		return false
	}
	if !e.RelayAllowed {
		return false
	}
	return !strings.EqualFold(e.Tier, "anonymous")
}

type jwsHeader struct {
	Alg string `json:"alg"`
	Typ string `json:"typ,omitempty"`
	Kid string `json:"kid"`
}

// EntitlementVerifier verifies compact Ed25519 JWS entitlement tokens.
type EntitlementVerifier struct {
	// Keys maps trusted key ids (kid) to Ed25519 public keys.
	Keys map[string]ed25519.PublicKey
	// Lookup optionally resolves keys dynamically when not found in Keys.
	Lookup func(kid string) (ed25519.PublicKey, bool)
	// Issuer, when non-empty, requires the token's iss claim to match exactly.
	Issuer string
	// ExpectedAudience, when non-empty, requires the token's aud claim to match exactly.
	ExpectedAudience string
	// Skew bounds clock skew for iat/nbf/exp (DefaultEntitlementSkew when <= 0).
	Skew time.Duration
	// Now provides the current time (time.Now when nil).
	Now func() time.Time
}

func (v *EntitlementVerifier) now() time.Time {
	if v != nil && v.Now != nil {
		return v.Now()
	}
	return time.Now()
}

func (v *EntitlementVerifier) skew() time.Duration {
	if v != nil && v.Skew > 0 {
		return v.Skew
	}
	return DefaultEntitlementSkew
}

func (v *EntitlementVerifier) key(kid string) (ed25519.PublicKey, bool) {
	if v == nil || kid == "" || len(kid) > maxEntitlementKeyIDLen {
		return nil, false
	}
	if pub, ok := v.Keys[kid]; ok && len(pub) == ed25519.PublicKeySize {
		return pub, true
	}
	if v.Lookup != nil {
		if pub, ok := v.Lookup(kid); ok && len(pub) == ed25519.PublicKeySize {
			return pub, true
		}
	}
	return nil, false
}

// Verify parses and verifies a compact Ed25519 JWS entitlement token at the verifier's current time.
func (v *EntitlementVerifier) Verify(token string) (*Entitlement, error) {
	return v.VerifyAt(token, v.now())
}

// VerifyAt parses and verifies a compact Ed25519 JWS entitlement token at now.
func (v *EntitlementVerifier) VerifyAt(token string, now time.Time) (*Entitlement, error) {
	if v == nil {
		return nil, ErrEntitlementUntrusted
	}
	if token == "" || len(token) > maxEntitlementTokenLen {
		return nil, ErrEntitlementMalformed
	}
	p1 := strings.IndexByte(token, '.')
	if p1 <= 0 {
		return nil, ErrEntitlementMalformed
	}
	rest := token[p1+1:]
	p2 := strings.IndexByte(rest, '.')
	if p2 <= 0 || strings.IndexByte(rest[p2+1:], '.') >= 0 {
		return nil, ErrEntitlementMalformed
	}
	hdrB64 := token[:p1]
	payB64 := rest[:p2]
	sigB64 := rest[p2+1:]
	if sigB64 == "" {
		return nil, ErrEntitlementMalformed
	}

	hdrBytes, err := rawURLB64.DecodeString(hdrB64)
	if err != nil {
		return nil, fmt.Errorf("%w: header encoding", ErrEntitlementMalformed)
	}
	var hdr jwsHeader
	if err := json.Unmarshal(hdrBytes, &hdr); err != nil {
		return nil, fmt.Errorf("%w: header json", ErrEntitlementMalformed)
	}
	if hdr.Alg != "EdDSA" {
		return nil, fmt.Errorf("%w: unsupported alg %q", ErrEntitlementMalformed, hdr.Alg)
	}
	if hdr.Typ != "" && !strings.EqualFold(hdr.Typ, "JWT") && !strings.EqualFold(hdr.Typ, "pen-entitlement+jwt") {
		return nil, fmt.Errorf("%w: unsupported typ %q", ErrEntitlementMalformed, hdr.Typ)
	}
	if hdr.Kid == "" || len(hdr.Kid) > maxEntitlementKeyIDLen {
		return nil, fmt.Errorf("%w: missing kid", ErrEntitlementMalformed)
	}

	pub, ok := v.key(hdr.Kid)
	if !ok {
		return nil, fmt.Errorf("%w: unknown kid %q", ErrEntitlementUntrusted, hdr.Kid)
	}

	sig, err := rawURLB64.DecodeString(sigB64)
	if err != nil || len(sig) != ed25519.SignatureSize {
		return nil, fmt.Errorf("%w: signature encoding", ErrEntitlementMalformed)
	}

	signingInput := token[:p1+1+p2]
	if !ed25519.Verify(pub, []byte(signingInput), sig) {
		return nil, fmt.Errorf("%w: invalid signature", ErrEntitlementUntrusted)
	}

	payBytes, err := rawURLB64.DecodeString(payB64)
	if err != nil {
		return nil, fmt.Errorf("%w: payload encoding", ErrEntitlementMalformed)
	}
	var e Entitlement
	if err := json.Unmarshal(payBytes, &e); err != nil {
		return nil, fmt.Errorf("%w: payload json", ErrEntitlementMalformed)
	}

	// Resolve canonical accountId from accountId/sub.
	switch {
	case e.AccountID != "" && e.Sub != "" && e.AccountID != e.Sub:
		return nil, fmt.Errorf("%w: conflicting accountId and sub", ErrEntitlementMalformed)
	case e.AccountID == "":
		e.AccountID = e.Sub
	}
	if !ValidAccountID(e.AccountID) {
		return nil, fmt.Errorf("%w: invalid accountId", ErrEntitlementMalformed)
	}
	if v.Issuer != "" && e.Issuer != v.Issuer {
		return nil, ErrEntitlementIssuer
	}
	if v.ExpectedAudience != "" && e.Audience != v.ExpectedAudience {
		return nil, ErrEntitlementAudience
	}
	if e.ExpiresAt <= 0 {
		return nil, fmt.Errorf("%w: missing exp", ErrEntitlementMalformed)
	}

	skew := v.skew()
	nowUnix := now.UTC()
	if !nowUnix.Before(time.Unix(e.ExpiresAt, 0).Add(skew)) {
		return nil, fmt.Errorf("%w: expired", ErrEntitlementExpired)
	}
	if e.NotBefore > 0 && time.Unix(e.NotBefore, 0).After(nowUnix.Add(skew)) {
		return nil, fmt.Errorf("%w: not yet valid", ErrEntitlementExpired)
	}
	if e.IssuedAt > 0 && time.Unix(e.IssuedAt, 0).After(nowUnix.Add(skew)) {
		return nil, fmt.Errorf("%w: issued in the future", ErrEntitlementExpired)
	}

	if e.CapBytes > maxCount {
		return nil, fmt.Errorf("%w: capBytes out of range", ErrEntitlementMalformed)
	}
	if math.IsNaN(e.ControlRate) || math.IsInf(e.ControlRate, 0) || e.ControlRate < 0 {
		return nil, fmt.Errorf("%w: invalid controlRate", ErrEntitlementMalformed)
	}
	if math.IsNaN(e.ControlBurst) || math.IsInf(e.ControlBurst, 0) || e.ControlBurst < 0 {
		return nil, fmt.Errorf("%w: invalid controlBurst", ErrEntitlementMalformed)
	}

	e.KeyID = hdr.Kid
	return &e, nil
}

// SignEntitlement signs e as a compact Ed25519 JWS ("EdDSA") using priv and kid.
func SignEntitlement(priv ed25519.PrivateKey, kid string, e Entitlement) (string, error) {
	if len(priv) != ed25519.PrivateKeySize {
		return "", errors.New("relayserver: invalid Ed25519 private key")
	}
	if kid == "" || len(kid) > maxEntitlementKeyIDLen {
		return "", errors.New("relayserver: invalid kid")
	}
	hdrBytes, err := json.Marshal(jwsHeader{Alg: "EdDSA", Typ: "JWT", Kid: kid})
	if err != nil {
		return "", err
	}
	payBytes, err := json.Marshal(e)
	if err != nil {
		return "", err
	}
	signingInput := rawURLB64.EncodeToString(hdrBytes) + "." + rawURLB64.EncodeToString(payBytes)
	sig := ed25519.Sign(priv, []byte(signingInput))
	return signingInput + "." + rawURLB64.EncodeToString(sig), nil
}

// extractEntitlementToken reads an optional entitlement JWT from Authorization: Bearer or
// X-Pen-Entitlement headers only (never from URL query parameters so tokens cannot leak into logs).
func extractEntitlementToken(r *http.Request) string {
	if auth := strings.TrimSpace(r.Header.Get("Authorization")); len(auth) > 7 && strings.EqualFold(auth[:7], "bearer ") {
		if tok := strings.TrimSpace(auth[7:]); tok != "" {
			return tok
		}
	}
	if tok := strings.TrimSpace(r.Header.Get("X-Pen-Entitlement")); tok != "" {
		return tok
	}
	return ""
}
