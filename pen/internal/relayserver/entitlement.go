package relayserver

import (
	"container/heap"
	"crypto/ed25519"
	"encoding/base64"
	"encoding/json"
	"errors"
	"fmt"
	"math"
	"net/http"
	"slices"
	"strings"
	"sync"
	"time"
)

const (
	// DefaultEntitlementSkew is the default clock skew tolerance for JWT nbf/iat/exp checks (±5m).
	DefaultEntitlementSkew           = 5 * time.Minute
	maxEntitlementTokenLen           = 8192
	minAccountIDLen                  = 1
	maxAccountIDLen                  = 128
	maxEntitlementKeyIDLen           = 128
	maxEntitlementClaimLen           = 128
	maxEntitlementScopes             = 64
	maxEntitlementScopeLen           = 64
	DefaultMaxEntitlementRevocations = DefaultMaxRevocations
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
	// ErrEntitlementRevoked reports an entitlement whose jti, account, or node has been revoked.
	ErrEntitlementRevoked = errors.New("relayserver: entitlement revoked")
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

// ValidJTI reports whether id is a valid entitlement JWT identifier:
// 1..=128 ASCII chars in [A-Za-z0-9._:-], no "..".
func ValidJTI(id string) bool {
	if len(id) < 1 || len(id) > maxEntitlementClaimLen || strings.Contains(id, "..") {
		return false
	}
	for i := 0; i < len(id); i++ {
		c := id[i]
		ok := isASCIIAlphaNum(c) || c == '_' || c == '-' || c == '.' || c == ':'
		if !ok {
			return false
		}
	}
	return true
}

// ValidRoomID reports whether id is a valid entitlement room identifier:
// 1..=128 ASCII chars, first char [A-Za-z0-9], remaining chars [A-Za-z0-9._:-], no "..".
func ValidRoomID(id string) bool {
	return ValidAccountID(id)
}

// ValidVMID reports whether id is a valid entitlement VM identifier:
// 1..=128 ASCII chars, first char [A-Za-z0-9], remaining chars [A-Za-z0-9._:-], no "..".
func ValidVMID(id string) bool {
	return ValidAccountID(id)
}

func validEntitlementScope(s string) bool {
	if len(s) < 1 || len(s) > maxEntitlementScopeLen || strings.Contains(s, "..") {
		return false
	}
	for i := 0; i < len(s); i++ {
		c := s[i]
		ok := isASCIIAlphaNum(c) || c == '_' || c == '-' || c == '.' || c == ':' || c == '*'
		if !ok {
			return false
		}
	}
	return true
}

// Entitlement is the verified payload of an Ed25519-signed compact JWS (alg="EdDSA") granting
// relay access and per-account metering limits.
type Entitlement struct {
	AccountID          string   `json:"accountId,omitempty"`
	Sub                string   `json:"sub,omitempty"`
	JTI                string   `json:"jti,omitempty"`
	Room               string   `json:"room,omitempty"`
	Scopes             []string `json:"scopes,omitempty"`
	VM                 string   `json:"vm,omitempty"`
	Tier               string   `json:"tier,omitempty"`
	CapBytes           uint64   `json:"capBytes,omitempty"`
	ControlRate        float64  `json:"controlRate,omitempty"`
	ControlBurst       float64  `json:"controlBurst,omitempty"`
	MaxRateBytesPerSec float64  `json:"maxRateBytesPerSec,omitempty"`
	MaxRateMiBS        float64  `json:"maxRateMiBs,omitempty"`
	RelayAllowed       bool     `json:"relayAllowed"`
	BrowserWorkspace   bool     `json:"browserWorkspace,omitempty"`
	AllowProxy         bool     `json:"allowProxy,omitempty"`
	AllowProxySnake    bool     `json:"allow_proxy,omitempty"`
	NodeID             string   `json:"nodeId,omitempty"`
	RouteTokenHash     string   `json:"routeTokenHash,omitempty"`
	Audience           string   `json:"aud,omitempty"`
	IssuedAt           int64    `json:"iat,omitempty"`
	NotBefore          int64    `json:"nbf,omitempty"`
	ExpiresAt          int64    `json:"exp"`
	Issuer             string   `json:"iss,omitempty"`
	KeyID              string   `json:"-"`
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

// maxOnboardingLifetime bounds an onboarding token's iat..exp (goat-cloud mints 10 minutes).
const maxOnboardingLifetime = 15 * time.Minute

// Onboarding reports the sign-in's onboarding capability: goat-cloud grants the literal "onboarding" scope (never a
// wildcard) only to a node not registered yet, of an account that may use the relay and has a free slot, for at most
// 10 minutes. It lets that node open client and tunnel sockets to its own account's hosts to join their mesh; a
// waitlist, relay-disabled or over-quota token ("account" alone) carries no such capability.
func (e *Entitlement) Onboarding() bool {
	if e == nil || e.RelayAllowed || e.AccountID == "" || e.NodeID == "" || strings.EqualFold(e.Tier, "anonymous") {
		return false
	}
	if e.IssuedAt <= 0 || e.ExpiresAt <= e.IssuedAt || time.Duration(e.ExpiresAt-e.IssuedAt)*time.Second > maxOnboardingLifetime {
		return false
	}
	return slices.Contains(e.Scopes, "onboarding")
}

// HasScope reports whether e explicitly grants scope (or wildcard "*").
func (e *Entitlement) HasScope(scope string) bool {
	if e == nil || scope == "" {
		return false
	}
	for _, s := range e.Scopes {
		if s == "*" || s == scope {
			return true
		}
	}
	return false
}

// AllowsScope reports whether e permits at least one of the listed scopes.
// Legacy tokens with an empty scopes claim remain backward-compatible and rely on CanRelay().
func (e *Entitlement) AllowsScope(scopes ...string) bool {
	if e == nil {
		return false
	}
	if len(e.Scopes) == 0 {
		return true
	}
	for _, want := range scopes {
		if e.HasScope(want) {
			return true
		}
	}
	return false
}

// HasControlScope reports whether e explicitly grants the free control-channel allowance scope
// ("control", "relay:control", or "*"). Empty scopes do not grant free control-channel bypass.
func (e *Entitlement) HasControlScope() bool {
	return e != nil && (e.HasScope("control") || e.HasScope("relay:control") || e.HasScope("*"))
}

// HasUplinkScope reports whether e explicitly grants host uplink registration
// ("uplink", "relay:uplink", or "*"). Phone-scoped tokens (["client","control"]) return false.
func (e *Entitlement) HasUplinkScope() bool {
	return e != nil && (e.HasScope("uplink") || e.HasScope("relay:uplink") || e.HasScope("*"))
}

// HasClientScope reports whether e explicitly grants client/tunnel dialing
// ("client", "relay:client", "tunnel", "relay:tunnel", "uplink", "relay:uplink", or "*").
func (e *Entitlement) HasClientScope() bool {
	return e != nil && (e.HasScope("client") || e.HasScope("relay:client") ||
		e.HasScope("tunnel") || e.HasScope("relay:tunnel") ||
		e.HasScope("uplink") || e.HasScope("relay:uplink") ||
		e.HasScope("*"))
}

// HasProxyScope reports whether e grants proxy-relay capability ("proxy", "relay:proxy", or "*").
func (e *Entitlement) HasProxyScope() bool {
	return e != nil && (e.HasScope("proxy") || e.HasScope("relay:proxy") || e.HasScope("*"))
}

// HasForbiddenProxyClaim reports whether e carries an explicit proxy flag or proxy scope.
func (e *Entitlement) HasForbiddenProxyClaim() bool {
	return e != nil && (e.AllowProxy || e.AllowProxySnake || e.HasScope("proxy") || e.HasScope("relay:proxy"))
}

// IsUnmetered reports whether e bypasses the monthly 4430 byte cap (tier "ultra" or explicit
// "unmetered" scope). A zero CapBytes on non-ultra tiers falls back to the server default cap.
func (e *Entitlement) IsUnmetered() bool {
	if e == nil {
		return false
	}
	return strings.EqualFold(e.Tier, "ultra") || e.HasScope("unmetered")
}

// TierDefaultBytesPerSec returns the default anti-covert-proxy sustained byte rate for tier
// (free: 2 MiB/s, pro: 8 MiB/s, ultra: 16 MiB/s), or 0 when tier has no built-in rate default.
func TierDefaultBytesPerSec(tier string) float64 {
	switch strings.ToLower(strings.TrimSpace(tier)) {
	case "free":
		return 2 << 20
	case "pro":
		return 8 << 20
	case "ultra":
		return 16 << 20
	default:
		return 0
	}
}

// EffectiveRateBytesPerSec returns the per-account sustained byte rate limit from explicit JWT
// claims (maxRateBytesPerSec or maxRateMiBs), falling back to TierDefaultBytesPerSec(e.Tier).
func (e *Entitlement) EffectiveRateBytesPerSec() float64 {
	if e == nil {
		return 0
	}
	if e.MaxRateBytesPerSec > 0 {
		return e.MaxRateBytesPerSec
	}
	if e.MaxRateMiBS > 0 {
		return e.MaxRateMiBS * float64(1<<20)
	}
	return TierDefaultBytesPerSec(e.Tier)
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
	// ExpectedRoom binds signed entitlements to the operator-provisioned mesh. Empty permits legacy rooms without mesh isolation.
	ExpectedRoom string
	// Skew bounds clock skew for iat/nbf/exp (DefaultEntitlementSkew when <= 0).
	Skew time.Duration
	// Now provides the current time (time.Now when nil).
	Now func() time.Time
	// IsRevoked, when set, is called after signature verification and claim validation to check
	// external/pluggable instant revocation state. Returning true rejects with ErrEntitlementRevoked.
	IsRevoked func(ent *Entitlement) bool
	// MaxRevocations bounds each in-memory revocation table (JTIs, accounts, nodes).
	// Zero or negative uses DefaultMaxEntitlementRevocations (65536).
	MaxRevocations int

	revokeMu        sync.RWMutex
	revokedJTIs     entRevocationTable
	revokedAccounts entRevocationTable
	revokedNodes    entRevocationTable
}

type entRevocationEntry struct {
	key       string
	revokedAt time.Time
	until     time.Time // zero means indefinite (never expires)
	seq       uint64
	heapIdx   int
}

type entRevocationHeap []*entRevocationEntry

func (h entRevocationHeap) Len() int { return len(h) }

func (h entRevocationHeap) Less(i, j int) bool {
	iZero, jZero := h[i].until.IsZero(), h[j].until.IsZero()
	if iZero != jZero {
		return !iZero // finite expiry always precedes indefinite entries
	}
	if !iZero && !h[i].until.Equal(h[j].until) {
		return h[i].until.Before(h[j].until)
	}
	return h[i].seq < h[j].seq
}

func (h entRevocationHeap) Swap(i, j int) {
	h[i], h[j] = h[j], h[i]
	h[i].heapIdx = i
	h[j].heapIdx = j
}

func (h *entRevocationHeap) Push(x any) {
	e := x.(*entRevocationEntry)
	e.heapIdx = len(*h)
	*h = append(*h, e)
}

func (h *entRevocationHeap) Pop() any {
	old := *h
	n := len(old)
	e := old[n-1]
	old[n-1] = nil
	e.heapIdx = -1
	*h = old[:n-1]
	return e
}

type entRevocationTable struct {
	entries map[string]*entRevocationEntry
	order   entRevocationHeap
	nextSeq uint64
}

func (t *entRevocationTable) len() int {
	return len(t.entries)
}

func (t *entRevocationTable) pruneExpired(now time.Time) {
	for len(t.order) > 0 {
		head := t.order[0]
		if head.until.IsZero() || now.Before(head.until) {
			break
		}
		heap.Pop(&t.order)
		delete(t.entries, head.key)
	}
}

func (t *entRevocationTable) deleteIfExpired(key string, now time.Time) {
	if t.entries == nil {
		return
	}
	e, ok := t.entries[key]
	if !ok || e.until.IsZero() || now.Before(e.until) {
		return
	}
	heap.Remove(&t.order, e.heapIdx)
	delete(t.entries, key)
}

func (t *entRevocationTable) upsert(key string, revokedAt, until, now time.Time, maxEntries int, scoped bool) {
	t.pruneExpired(now)
	if !until.IsZero() && !now.Before(until) {
		return
	}
	if t.entries == nil {
		t.entries = make(map[string]*entRevocationEntry)
	}
	if prev, ok := t.entries[key]; ok {
		if scoped && prev.revokedAt.After(revokedAt) {
			revokedAt = prev.revokedAt
		}
		if prev.until.IsZero() || (!until.IsZero() && prev.until.After(until)) {
			until = prev.until
		}
		prev.revokedAt = revokedAt
		prev.until = until
		t.nextSeq++
		prev.seq = t.nextSeq
		heap.Fix(&t.order, prev.heapIdx)
		return
	}
	for len(t.entries) >= maxEntries && len(t.order) > 0 {
		evicted := heap.Pop(&t.order).(*entRevocationEntry)
		delete(t.entries, evicted.key)
	}
	t.nextSeq++
	e := &entRevocationEntry{
		key:       key,
		revokedAt: revokedAt,
		until:     until,
		seq:       t.nextSeq,
	}
	t.entries[key] = e
	heap.Push(&t.order, e)
}

func (v *EntitlementVerifier) maxRevocations() int {
	if v != nil && v.MaxRevocations > 0 {
		return v.MaxRevocations
	}
	return DefaultMaxEntitlementRevocations
}

// RevokeJTI marks jti as revoked until until (or indefinitely when until is zero).
// Expired entries are pruned automatically.
func (v *EntitlementVerifier) RevokeJTI(jti string, until time.Time) {
	if v == nil {
		return
	}
	v.RevokeJTIAt(jti, until, v.now())
}

// RevokeJTIAt marks jti as revoked until until (or indefinitely when until is zero) evaluated at now.
func (v *EntitlementVerifier) RevokeJTIAt(jti string, until, now time.Time) {
	if v == nil || jti == "" {
		return
	}
	nowUTC := now.UTC()
	var untilUTC time.Time
	if !until.IsZero() {
		untilUTC = until.UTC()
	}
	capLimit := v.maxRevocations()
	v.revokeMu.Lock()
	defer v.revokeMu.Unlock()
	v.revokedJTIs.upsert(jti, time.Time{}, untilUTC, nowUTC, capLimit, false)
}

// RevokeAccount marks accountID as revoked until until (or indefinitely when until is zero).
func (v *EntitlementVerifier) RevokeAccount(accountID string, until time.Time) {
	if v == nil {
		return
	}
	v.RevokeAccountAt(accountID, until, v.now())
}

// RevokeAccountAt marks accountID as revoked until until (or indefinitely when until is zero) evaluated at now.
func (v *EntitlementVerifier) RevokeAccountAt(accountID string, until, now time.Time) {
	v.RevokeAccountBefore(accountID, now, until, now)
}

// RevokeAccountBefore revokes entitlements for accountID issued at or before revokedAt (or with no iat),
// active until until (or indefinitely when until is zero). Fresh entitlements with iat > revokedAt are allowed.
func (v *EntitlementVerifier) RevokeAccountBefore(accountID string, revokedAt, until, now time.Time) {
	if v == nil || accountID == "" {
		return
	}
	nowUTC := now.UTC()
	if revokedAt.IsZero() {
		revokedAt = nowUTC
	} else {
		revokedAt = revokedAt.UTC()
	}
	var untilUTC time.Time
	if !until.IsZero() {
		untilUTC = until.UTC()
	}
	capLimit := v.maxRevocations()
	v.revokeMu.Lock()
	defer v.revokeMu.Unlock()
	v.revokedAccounts.upsert(accountID, revokedAt, untilUTC, nowUTC, capLimit, true)
}

// RevokeNode marks nodeID as revoked until until (or indefinitely when until is zero).
func (v *EntitlementVerifier) RevokeNode(nodeID string, until time.Time) {
	if v == nil {
		return
	}
	v.RevokeNodeAt(nodeID, until, v.now())
}

// RevokeNodeAt marks nodeID as revoked until until (or indefinitely when until is zero) evaluated at now.
func (v *EntitlementVerifier) RevokeNodeAt(nodeID string, until, now time.Time) {
	v.RevokeNodeBefore(nodeID, now, until, now)
}

// RevokeNodeBefore revokes entitlements for nodeID issued at or before revokedAt (or with no iat),
// active until until (or indefinitely when until is zero). Fresh entitlements minted after re-registration
// (iat > revokedAt) are allowed immediately without waiting for until.
func (v *EntitlementVerifier) RevokeNodeBefore(nodeID string, revokedAt, until, now time.Time) {
	if v == nil || nodeID == "" {
		return
	}
	nowUTC := now.UTC()
	if revokedAt.IsZero() {
		revokedAt = nowUTC
	} else {
		revokedAt = revokedAt.UTC()
	}
	var untilUTC time.Time
	if !until.IsZero() {
		untilUTC = until.UTC()
	}
	capLimit := v.maxRevocations()
	v.revokeMu.Lock()
	defer v.revokeMu.Unlock()
	v.revokedNodes.upsert(nodeID, revokedAt, untilUTC, nowUTC, capLimit, true)
}

// IsJTIRevoked reports whether jti is revoked at the verifier's current time.
func (v *EntitlementVerifier) IsJTIRevoked(jti string) bool {
	if v == nil {
		return false
	}
	return v.IsJTIRevokedAt(jti, v.now())
}

// IsJTIRevokedAt reports whether jti is revoked at now, pruning the entry if expired.
func (v *EntitlementVerifier) IsJTIRevokedAt(jti string, now time.Time) bool {
	if v == nil || jti == "" {
		return false
	}
	nowUTC := now.UTC()
	v.revokeMu.RLock()
	entry, ok := v.revokedJTIs.entries[jti]
	if !ok {
		v.revokeMu.RUnlock()
		return false
	}
	until := entry.until
	v.revokeMu.RUnlock()
	if until.IsZero() || nowUTC.Before(until) {
		return true
	}
	v.revokeMu.Lock()
	v.revokedJTIs.deleteIfExpired(jti, nowUTC)
	v.revokeMu.Unlock()
	return false
}

func (v *EntitlementVerifier) isRevokedAt(e *Entitlement, now time.Time) bool {
	if v == nil || e == nil {
		return false
	}
	nowUTC := now.UTC()
	var expiredJTI, expiredAcct, expiredNode bool

	v.revokeMu.RLock()
	if e.JTI != "" {
		if entry, ok := v.revokedJTIs.entries[e.JTI]; ok {
			if entry.until.IsZero() || nowUTC.Before(entry.until) {
				v.revokeMu.RUnlock()
				return true
			}
			expiredJTI = true
		}
	}
	if e.AccountID != "" {
		if entry, ok := v.revokedAccounts.entries[e.AccountID]; ok {
			if entry.until.IsZero() || nowUTC.Before(entry.until) {
				if e.IssuedAt <= 0 || !time.Unix(e.IssuedAt, 0).UTC().After(entry.revokedAt) {
					v.revokeMu.RUnlock()
					return true
				}
			} else {
				expiredAcct = true
			}
		}
	}
	if e.NodeID != "" {
		if entry, ok := v.revokedNodes.entries[e.NodeID]; ok {
			if entry.until.IsZero() || nowUTC.Before(entry.until) {
				if e.IssuedAt <= 0 || !time.Unix(e.IssuedAt, 0).UTC().After(entry.revokedAt) {
					v.revokeMu.RUnlock()
					return true
				}
			} else {
				expiredNode = true
			}
		}
	}
	v.revokeMu.RUnlock()

	if expiredJTI || expiredAcct || expiredNode {
		v.revokeMu.Lock()
		if expiredJTI {
			v.revokedJTIs.deleteIfExpired(e.JTI, nowUTC)
		}
		if expiredAcct {
			v.revokedAccounts.deleteIfExpired(e.AccountID, nowUTC)
		}
		if expiredNode {
			v.revokedNodes.deleteIfExpired(e.NodeID, nowUTC)
		}
		v.revokeMu.Unlock()
	}
	if v.IsRevoked != nil && v.IsRevoked(e) {
		return true
	}
	return false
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
	if e.JTI != "" && !ValidJTI(e.JTI) {
		return nil, fmt.Errorf("%w: invalid jti", ErrEntitlementMalformed)
	}
	if e.Room != "" && !ValidRoomID(e.Room) {
		return nil, fmt.Errorf("%w: invalid room", ErrEntitlementMalformed)
	}
	if v.ExpectedRoom != "" && e.Room != v.ExpectedRoom {
		return nil, fmt.Errorf("%w: room mismatch", ErrEntitlementMalformed)
	}
	if e.VM != "" && !ValidVMID(e.VM) {
		return nil, fmt.Errorf("%w: invalid vm", ErrEntitlementMalformed)
	}
	if e.RouteTokenHash != "" && !ValidRouteTokenHash(e.RouteTokenHash) {
		return nil, fmt.Errorf("%w: invalid routeTokenHash", ErrEntitlementMalformed)
	}
	if len(e.Scopes) > maxEntitlementScopes {
		return nil, fmt.Errorf("%w: too many scopes", ErrEntitlementMalformed)
	}
	if len(e.Scopes) > 0 {
		seenScopes := make(map[string]struct{}, len(e.Scopes))
		for _, sc := range e.Scopes {
			if !validEntitlementScope(sc) {
				return nil, fmt.Errorf("%w: invalid scope", ErrEntitlementMalformed)
			}
			if _, dup := seenScopes[sc]; dup {
				return nil, fmt.Errorf("%w: duplicate scope", ErrEntitlementMalformed)
			}
			seenScopes[sc] = struct{}{}
		}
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
	if math.IsNaN(e.MaxRateBytesPerSec) || math.IsInf(e.MaxRateBytesPerSec, 0) || e.MaxRateBytesPerSec < 0 {
		return nil, fmt.Errorf("%w: invalid maxRateBytesPerSec", ErrEntitlementMalformed)
	}
	if math.IsNaN(e.MaxRateMiBS) || math.IsInf(e.MaxRateMiBS, 0) || e.MaxRateMiBS < 0 {
		return nil, fmt.Errorf("%w: invalid maxRateMiBs", ErrEntitlementMalformed)
	}

	e.KeyID = hdr.Kid
	if v.isRevokedAt(&e, nowUnix) {
		return nil, ErrEntitlementRevoked
	}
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
