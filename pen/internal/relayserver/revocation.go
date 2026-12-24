package relayserver

import (
	"container/heap"
	"crypto/ed25519"
	"crypto/hmac"
	"crypto/rand"
	"crypto/sha256"
	"crypto/subtle"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"slices"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"time"
	"unicode"
)

// Close codes for revocation and owner-lineage enforcement.
const (
	// CodeRevoked closes an active socket whose JWT, subject, or node was revoked.
	CodeRevoked uint16 = 4401
	// CodeOwnerConflict closes an active socket superseded by or conflicting with the account's canonical owner lineage.
	CodeOwnerConflict uint16 = 4409
)

// RevocationAuthorizationHeader is the dedicated HTTP header carrying bearer tokens
// ("Bearer <token>") for JWT revocation / owner-lineage verification on WebSocket upgrades and
// revocation control routes. Keeping this distinct from Authorization prevents any collision with
// relay entitlement Authorization: Bearer tokens.
const RevocationAuthorizationHeader = "X-GOAT-Revocation-Authorization"

// Revocation defaults and bounds.
const (
	DefaultMaxRevocations      = 65536
	DefaultRevocationTTL       = 24 * time.Hour
	MaxRevocationTTL           = 7 * 24 * time.Hour
	DefaultMaxJWTLifetime      = DefaultRevocationTTL
	MaxRevocationReasonLen     = 128
	MaxRevocationBodyBytes     = 8 << 10
	DefaultRevocationSubBuf    = 64
	MaxRevocationSubscribers   = 256
	DefaultRevocationKeepalive = 15 * time.Second
)

var (
	// ErrEmptyRevocationTarget is returned when a revocation event names neither jti, subject, nor nodeId.
	ErrEmptyRevocationTarget = errors.New("relayserver: revocation event requires at least one of jti, sub, or nodeId")
	// ErrRevocationExpired is returned when a revocation event's expiresAt is already in the past.
	ErrRevocationExpired = errors.New("relayserver: revocation event is already expired")
	// ErrInvalidJWT is returned when a bearer JWT is malformed, has an unsupported algorithm, or fails signature/time checks.
	ErrInvalidJWT = errors.New("relayserver: invalid JWT")
	// ErrRevocationStoreFull is returned when the bounded revocation store is at capacity with unexpired entries.
	ErrRevocationStoreFull = errors.New("relayserver: revocation store is full")
	// ErrTooManyRevocationSubscribers is returned when the revocation stream subscriber cap is reached.
	ErrTooManyRevocationSubscribers = errors.New("relayserver: too many revocation stream subscribers")
)

// RevocationEvent describes an instant revocation targeting a specific JWT ID,
// an account subject (with issued-at / RevokedBefore semantics), and/or a node ID.
type RevocationEvent struct {
	Epoch     string    `json:"epoch,omitempty"`
	EventID   uint64    `json:"eventId,omitempty"`
	JTI       string    `json:"jti,omitempty"`
	Subject   string    `json:"sub,omitempty"`
	NodeID    string    `json:"nodeId,omitempty"`
	Reason    string    `json:"reason,omitempty"`
	RevokedAt time.Time `json:"revokedAt"`
	ExpiresAt time.Time `json:"expiresAt"`
}

// JWTClaims are verified authentication claims bound to a relay WebSocket connection.
type JWTClaims struct {
	JTI            string
	Subject        string
	NodeID         string
	IssuedAt       time.Time
	ExpiresAt      time.Time
	NotBefore      time.Time
	AccountID      string
	OwnerLineageID string
}

// JWTVerifier extracts and verifies JWT claims from an HTTP upgrade request.
// Returning (nil, nil) means no bearer JWT was presented.
type JWTVerifier interface {
	VerifyRequest(r *http.Request, now time.Time) (*JWTClaims, error)
}

// JWTVerifierFunc adapts a function to JWTVerifier.
type JWTVerifierFunc func(r *http.Request, now time.Time) (*JWTClaims, error)

// VerifyRequest implements JWTVerifier.
func (f JWTVerifierFunc) VerifyRequest(r *http.Request, now time.Time) (*JWTClaims, error) {
	return f(r, now)
}

type jwtHeader struct {
	Alg string `json:"alg"`
	Typ string `json:"typ,omitempty"`
}

type jwtPayload struct {
	JTI             string `json:"jti,omitempty"`
	Sub             string `json:"sub,omitempty"`
	IAT             *int64 `json:"iat,omitempty"`
	Exp             *int64 `json:"exp,omitempty"`
	NBF             *int64 `json:"nbf,omitempty"`
	NodeID          string `json:"nodeId,omitempty"`
	NodeIDSnake     string `json:"node_id,omitempty"`
	AccountID       string `json:"accountId,omitempty"`
	AccountIDSnake  string `json:"account_id,omitempty"`
	OwnerLineage    string `json:"ownerLineageId,omitempty"`
	OwnerLineageSnk string `json:"owner_lineage_id,omitempty"`
}

// SignHMACJWT signs claims as a compact HS256 JWT.
func SignHMACJWT(secret []byte, claims JWTClaims) (string, error) {
	if len(secret) == 0 {
		return "", errors.New("relayserver: empty HMAC secret")
	}
	return signCompactJWT("HS256", claims, func(signingInput []byte) []byte {
		mac := hmac.New(sha256.New, secret)
		mac.Write(signingInput)
		return mac.Sum(nil)
	})
}

// SignEd25519JWT signs claims as a compact EdDSA (Ed25519) JWT.
func SignEd25519JWT(priv ed25519.PrivateKey, claims JWTClaims) (string, error) {
	if len(priv) != ed25519.PrivateKeySize {
		return "", errors.New("relayserver: invalid Ed25519 private key")
	}
	return signCompactJWT("EdDSA", claims, func(signingInput []byte) []byte {
		return ed25519.Sign(priv, signingInput)
	})
}

func signCompactJWT(alg string, claims JWTClaims, sign func([]byte) []byte) (string, error) {
	hdrBytes, err := json.Marshal(jwtHeader{Alg: alg, Typ: "JWT"})
	if err != nil {
		return "", err
	}
	payload := jwtPayload{
		JTI:          claims.JTI,
		Sub:          claims.Subject,
		NodeID:       claims.NodeID,
		AccountID:    claims.AccountID,
		OwnerLineage: claims.OwnerLineageID,
	}
	if !claims.IssuedAt.IsZero() {
		v := claims.IssuedAt.UTC().Unix()
		payload.IAT = &v
	}
	if !claims.ExpiresAt.IsZero() {
		v := claims.ExpiresAt.UTC().Unix()
		payload.Exp = &v
	}
	if !claims.NotBefore.IsZero() {
		v := claims.NotBefore.UTC().Unix()
		payload.NBF = &v
	}
	payBytes, err := json.Marshal(payload)
	if err != nil {
		return "", err
	}
	enc := base64.RawURLEncoding
	input := enc.EncodeToString(hdrBytes) + "." + enc.EncodeToString(payBytes)
	sig := sign([]byte(input))
	return input + "." + enc.EncodeToString(sig), nil
}

func clampMaxJWTLifetime(maxLifetime time.Duration) time.Duration {
	if maxLifetime <= 0 {
		return DefaultMaxJWTLifetime
	}
	if maxLifetime > MaxRevocationTTL {
		return MaxRevocationTTL
	}
	return maxLifetime
}

// NewHMACJWTVerifier returns a fail-closed HS256 JWT verifier that reads
// X-GOAT-Revocation-Authorization: Bearer <token> and enforces DefaultMaxJWTLifetime.
func NewHMACJWTVerifier(secret []byte) JWTVerifier {
	return NewHMACJWTVerifierWithMaxLifetime(secret, DefaultMaxJWTLifetime)
}

// NewHMACJWTVerifierWithMaxLifetime returns a fail-closed HS256 JWT verifier reading
// X-GOAT-Revocation-Authorization: Bearer <token> and enforcing maxLifetime
// (default DefaultMaxJWTLifetime, clamped to MaxRevocationTTL).
func NewHMACJWTVerifierWithMaxLifetime(secret []byte, maxLifetime time.Duration) JWTVerifier {
	key := append([]byte(nil), secret...)
	maxLife := clampMaxJWTLifetime(maxLifetime)
	return JWTVerifierFunc(func(r *http.Request, now time.Time) (*JWTClaims, error) {
		tok, present, err := extractRevocationBearerToken(r)
		if !present || err != nil {
			return nil, err
		}
		if len(key) == 0 {
			return nil, ErrInvalidJWT
		}
		return verifyCompactJWT(tok, "HS256", now, maxLife, func(signingInput, sig []byte) bool {
			mac := hmac.New(sha256.New, key)
			mac.Write(signingInput)
			return hmac.Equal(mac.Sum(nil), sig)
		})
	})
}

// NewEd25519JWTVerifier returns a fail-closed EdDSA JWT verifier that reads
// X-GOAT-Revocation-Authorization: Bearer <token> and enforces DefaultMaxJWTLifetime.
func NewEd25519JWTVerifier(pub ed25519.PublicKey) JWTVerifier {
	return NewEd25519JWTVerifierWithMaxLifetime(pub, DefaultMaxJWTLifetime)
}

// NewEd25519JWTVerifierWithMaxLifetime returns a fail-closed EdDSA JWT verifier reading
// X-GOAT-Revocation-Authorization: Bearer <token> and enforcing maxLifetime
// (default DefaultMaxJWTLifetime, clamped to MaxRevocationTTL).
func NewEd25519JWTVerifierWithMaxLifetime(pub ed25519.PublicKey, maxLifetime time.Duration) JWTVerifier {
	key := append(ed25519.PublicKey(nil), pub...)
	maxLife := clampMaxJWTLifetime(maxLifetime)
	return JWTVerifierFunc(func(r *http.Request, now time.Time) (*JWTClaims, error) {
		tok, present, err := extractRevocationBearerToken(r)
		if !present || err != nil {
			return nil, err
		}
		if len(key) != ed25519.PublicKeySize {
			return nil, ErrInvalidJWT
		}
		return verifyCompactJWT(tok, "EdDSA", now, maxLife, func(signingInput, sig []byte) bool {
			return len(sig) == ed25519.SignatureSize && ed25519.Verify(key, signingInput, sig)
		})
	})
}

func extractBearerFromHeader(r *http.Request, headerName string) (token string, present bool, err error) {
	vals := r.Header.Values(headerName)
	if len(vals) == 0 {
		return "", false, nil
	}
	if len(vals) > 1 {
		return "", true, ErrInvalidJWT
	}
	auth := strings.TrimSpace(vals[0])
	if auth == "" {
		return "", false, nil
	}
	scheme, rest, ok := strings.Cut(auth, " ")
	if !ok || !strings.EqualFold(scheme, "Bearer") {
		return "", true, ErrInvalidJWT
	}
	tok := strings.TrimSpace(rest)
	if tok == "" {
		return "", true, ErrInvalidJWT
	}
	return tok, true, nil
}

// extractRevocationBearerToken reads strictly from X-GOAT-Revocation-Authorization so WebSocket
// revocation/owner-lineage JWTs never collide with relay entitlement Authorization: Bearer tokens.
func extractRevocationBearerToken(r *http.Request) (token string, present bool, err error) {
	return extractBearerFromHeader(r, RevocationAuthorizationHeader)
}

// extractRevocationControlBearerToken reads a bearer token on dedicated revocation / owner-slot
// HTTP control routes (/revocations/*, /owner-slot*). X-GOAT-Revocation-Authorization takes
// strict fail-closed precedence when present (never falls back to Authorization); Authorization
// is accepted only when X-GOAT-Revocation-Authorization is absent.
func extractRevocationControlBearerToken(r *http.Request) (token string, present bool, err error) {
	if vals := r.Header.Values(RevocationAuthorizationHeader); len(vals) > 0 {
		tok, present, err := extractBearerFromHeader(r, RevocationAuthorizationHeader)
		if !present && err == nil {
			return "", true, ErrInvalidJWT
		}
		return tok, present, err
	}
	return extractBearerFromHeader(r, "Authorization")
}

func verifyCompactJWT(token, wantAlg string, now time.Time, maxLifetime time.Duration, verifySig func(signingInput, sig []byte) bool) (*JWTClaims, error) {
	parts := strings.Split(token, ".")
	if len(parts) != 3 || parts[0] == "" || parts[1] == "" || parts[2] == "" {
		return nil, ErrInvalidJWT
	}
	enc := base64.RawURLEncoding
	hdrBytes, err := enc.DecodeString(parts[0])
	if err != nil {
		return nil, ErrInvalidJWT
	}
	var hdr jwtHeader
	if err := json.Unmarshal(hdrBytes, &hdr); err != nil || hdr.Alg != wantAlg {
		return nil, ErrInvalidJWT
	}
	if hdr.Typ != "" && !strings.EqualFold(hdr.Typ, "JWT") {
		return nil, ErrInvalidJWT
	}
	sig, err := enc.DecodeString(parts[2])
	if err != nil {
		return nil, ErrInvalidJWT
	}
	signingInput := []byte(parts[0] + "." + parts[1])
	if !verifySig(signingInput, sig) {
		return nil, ErrInvalidJWT
	}
	payBytes, err := enc.DecodeString(parts[1])
	if err != nil {
		return nil, ErrInvalidJWT
	}
	var p jwtPayload
	if err := json.Unmarshal(payBytes, &p); err != nil {
		return nil, ErrInvalidJWT
	}
	if p.Exp == nil {
		return nil, ErrInvalidJWT
	}
	now = now.UTC()
	nowUnix := now.Unix()
	if nowUnix >= *p.Exp {
		return nil, ErrInvalidJWT
	}
	expTime := time.Unix(*p.Exp, 0).UTC()
	if expTime.Sub(now) > clampMaxJWTLifetime(maxLifetime) {
		return nil, ErrInvalidJWT
	}
	if p.NBF != nil && nowUnix < *p.NBF {
		return nil, ErrInvalidJWT
	}
	claims := &JWTClaims{
		JTI:            strings.TrimSpace(p.JTI),
		Subject:        strings.TrimSpace(p.Sub),
		NodeID:         firstNonEmpty(p.NodeID, p.NodeIDSnake),
		AccountID:      firstNonEmpty(p.AccountID, p.AccountIDSnake),
		OwnerLineageID: firstNonEmpty(p.OwnerLineage, p.OwnerLineageSnk),
		ExpiresAt:      expTime,
	}
	if p.IAT != nil {
		claims.IssuedAt = time.Unix(*p.IAT, 0).UTC()
	}
	if p.NBF != nil {
		claims.NotBefore = time.Unix(*p.NBF, 0).UTC()
	}
	return claims, nil
}

func firstNonEmpty(a, b string) string {
	if s := strings.TrimSpace(a); s != "" {
		return s
	}
	return strings.TrimSpace(b)
}

func sanitizeReason(s string) string {
	s = strings.TrimSpace(s)
	if s == "" {
		return ""
	}
	var b strings.Builder
	b.Grow(min(len(s), MaxRevocationReasonLen))
	count := 0
	for _, r := range s {
		if unicode.IsControl(r) || r == '\r' || r == '\n' {
			continue
		}
		if count >= MaxRevocationReasonLen {
			break
		}
		b.WriteRune(r)
		count++
	}
	return strings.TrimSpace(b.String())
}

// normalizeRevocationEvent validates and clamps a revocation event against now, defaultTTL, and maxTTL.
func normalizeRevocationEvent(ev RevocationEvent, now time.Time, defaultTTL, maxTTL time.Duration) (RevocationEvent, error) {
	ev.JTI = strings.TrimSpace(ev.JTI)
	ev.Subject = strings.TrimSpace(ev.Subject)
	ev.NodeID = strings.TrimSpace(ev.NodeID)
	ev.Reason = sanitizeReason(ev.Reason)
	if ev.JTI == "" && ev.Subject == "" && ev.NodeID == "" {
		return RevocationEvent{}, ErrEmptyRevocationTarget
	}
	now = now.UTC()
	if defaultTTL <= 0 {
		defaultTTL = DefaultRevocationTTL
	}
	if maxTTL <= 0 {
		maxTTL = MaxRevocationTTL
	}
	if defaultTTL > maxTTL {
		defaultTTL = maxTTL
	}
	if ev.RevokedAt.IsZero() {
		ev.RevokedAt = now
	} else {
		ev.RevokedAt = ev.RevokedAt.UTC()
		if ev.RevokedAt.After(now) {
			ev.RevokedAt = now
		}
	}
	if ev.ExpiresAt.IsZero() {
		ev.ExpiresAt = now.Add(defaultTTL)
	} else {
		ev.ExpiresAt = ev.ExpiresAt.UTC()
	}
	if maxExp := now.Add(maxTTL); ev.ExpiresAt.After(maxExp) {
		ev.ExpiresAt = maxExp
	}
	if !ev.ExpiresAt.After(now) {
		return RevocationEvent{}, ErrRevocationExpired
	}
	return ev, nil
}

type revKind uint8

const (
	revKindJTI revKind = iota + 1
	revKindSub
	revKindNode
)

type revKey struct {
	kind revKind
	val  string
}

type revEntry struct {
	key       revKey
	eventID   uint64
	reason    string
	revokedAt time.Time
	expiresAt time.Time
	seq       uint64
	heapIdx   int
}

type revHeap []*revEntry

func (h revHeap) Len() int { return len(h) }
func (h revHeap) Less(i, j int) bool {
	if !h[i].expiresAt.Equal(h[j].expiresAt) {
		return h[i].expiresAt.Before(h[j].expiresAt)
	}
	return h[i].seq < h[j].seq
}
func (h revHeap) Swap(i, j int) {
	h[i], h[j] = h[j], h[i]
	h[i].heapIdx = i
	h[j].heapIdx = j
}
func (h *revHeap) Push(x any) {
	e := x.(*revEntry)
	e.heapIdx = len(*h)
	*h = append(*h, e)
}
func (h *revHeap) Pop() any {
	old := *h
	n := len(old)
	e := old[n-1]
	old[n-1] = nil
	e.heapIdx = -1
	*h = old[:n-1]
	return e
}

// RevocationStore holds active JWT/subject/node revocations in memory with strict O(MaxRevocations)
// bounded memory, deterministic TTL expiry, and fail-closed capacity enforcement (never evicting
// unexpired revocations).
//
// Durability note: this store is process-local in memory. Each new relay process starts with a
// fresh random stream epoch so resumed stream subscribers detect the restart and perform a full
// snapshot catch-up; operators / control-plane issuers must re-push still-unexpired revocations
// after a relay restart (or keep JWT lifetimes bounded to the relay recovery window).
type RevocationStore struct {
	epoch      string
	maxEntries int
	defaultTTL time.Duration
	maxTTL     time.Duration

	mu           sync.Mutex
	entries      map[revKey]*revEntry
	order        revHeap
	nextSeq      uint64
	nextEventID  uint64
	evicted      uint64
	rejectedFull uint64
	recorded     uint64
}

func newStreamEpoch() string {
	var b [16]byte
	if _, err := rand.Read(b[:]); err == nil {
		return hex.EncodeToString(b[:])
	}
	return strconv.FormatInt(time.Now().UTC().UnixNano(), 16)
}

// NewRevocationStore creates a bounded-memory TTL revocation store with a unique stream epoch.
func NewRevocationStore(maxEntries int, defaultTTL time.Duration) *RevocationStore {
	if maxEntries <= 0 {
		maxEntries = DefaultMaxRevocations
	}
	if defaultTTL <= 0 {
		defaultTTL = DefaultRevocationTTL
	}
	if defaultTTL > MaxRevocationTTL {
		defaultTTL = MaxRevocationTTL
	}
	return &RevocationStore{
		epoch:      newStreamEpoch(),
		maxEntries: maxEntries,
		defaultTTL: defaultTTL,
		maxTTL:     MaxRevocationTTL,
		entries:    make(map[revKey]*revEntry),
	}
}

// Epoch returns the unique stream epoch identifier for this revocation store instance.
func (st *RevocationStore) Epoch() string {
	return st.epoch
}

// Record normalizes and stores ev in the bounded revocation store, assigning a strictly monotonic EventID.
// Unexpired entries are never evicted; if adding new keys would exceed capacity after pruning expired
// entries, Record fails closed with ErrRevocationStoreFull.
func (st *RevocationStore) Record(ev RevocationEvent, now time.Time) (RevocationEvent, error) {
	norm, err := normalizeRevocationEvent(ev, now, st.defaultTTL, st.maxTTL)
	if err != nil {
		return RevocationEvent{}, err
	}
	keys := make([]revKey, 0, 3)
	if norm.JTI != "" {
		keys = append(keys, revKey{kind: revKindJTI, val: norm.JTI})
	}
	if norm.Subject != "" {
		keys = append(keys, revKey{kind: revKindSub, val: norm.Subject})
	}
	if norm.NodeID != "" {
		keys = append(keys, revKey{kind: revKindNode, val: norm.NodeID})
	}

	st.mu.Lock()
	defer st.mu.Unlock()
	now = now.UTC()
	st.pruneLocked(now)
	newKeys := 0
	for _, k := range keys {
		if _, exists := st.entries[k]; !exists {
			newKeys++
		}
	}
	if newKeys > 0 && len(st.entries)+newKeys > st.maxEntries {
		st.rejectedFull++
		return RevocationEvent{}, ErrRevocationStoreFull
	}
	st.nextEventID++
	norm.Epoch = st.epoch
	norm.EventID = st.nextEventID
	for _, k := range keys {
		st.upsertLocked(k, norm.EventID, norm.Reason, norm.RevokedAt, norm.ExpiresAt)
	}
	st.recorded++
	return norm, nil
}

func (st *RevocationStore) upsertLocked(k revKey, eventID uint64, reason string, revokedAt, expiresAt time.Time) {
	if existing, ok := st.entries[k]; ok {
		if revokedAt.After(existing.revokedAt) {
			existing.revokedAt = revokedAt
		}
		if expiresAt.After(existing.expiresAt) {
			existing.expiresAt = expiresAt
		}
		existing.eventID = eventID
		if reason != "" {
			existing.reason = reason
		}
		st.nextSeq++
		existing.seq = st.nextSeq
		heap.Fix(&st.order, existing.heapIdx)
		return
	}
	st.nextSeq++
	e := &revEntry{
		key:       k,
		eventID:   eventID,
		reason:    reason,
		revokedAt: revokedAt,
		expiresAt: expiresAt,
		seq:       st.nextSeq,
	}
	st.entries[k] = e
	heap.Push(&st.order, e)
}

func (st *RevocationStore) pruneLocked(now time.Time) int {
	pruned := 0
	for len(st.order) > 0 && !now.Before(st.order[0].expiresAt) {
		e := heap.Pop(&st.order).(*revEntry)
		delete(st.entries, e.key)
		pruned++
	}
	return pruned
}

// Prune removes all expired entries as of now and returns how many were removed.
func (st *RevocationStore) Prune(now time.Time) int {
	st.mu.Lock()
	defer st.mu.Unlock()
	return st.pruneLocked(now.UTC())
}

// SnapshotSince returns all live unexpired revocations with EventID > afterID sorted ascending
// by EventID, along with the store's latest assigned EventID.
// If afterID exceeds the store's latest EventID (e.g. a stale cursor from an earlier relay
// process), SnapshotSince treats it as a cursor reset (afterID = 0) and returns all live events.
func (st *RevocationStore) SnapshotSince(afterID uint64, now time.Time) (events []RevocationEvent, latestID uint64) {
	st.mu.Lock()
	defer st.mu.Unlock()
	now = now.UTC()
	st.pruneLocked(now)
	latestID = st.nextEventID
	if afterID > latestID {
		afterID = 0
	}
	byID := make(map[uint64]*RevocationEvent)
	for _, e := range st.entries {
		if e.eventID <= afterID {
			continue
		}
		ev, ok := byID[e.eventID]
		if !ok {
			ev = &RevocationEvent{
				Epoch:     st.epoch,
				EventID:   e.eventID,
				Reason:    e.reason,
				RevokedAt: e.revokedAt,
				ExpiresAt: e.expiresAt,
			}
			byID[e.eventID] = ev
		} else {
			if e.revokedAt.After(ev.RevokedAt) {
				ev.RevokedAt = e.revokedAt
			}
			if e.expiresAt.After(ev.ExpiresAt) {
				ev.ExpiresAt = e.expiresAt
			}
			if ev.Reason == "" {
				ev.Reason = e.reason
			}
		}
		switch e.key.kind {
		case revKindJTI:
			ev.JTI = e.key.val
		case revKindSub:
			ev.Subject = e.key.val
		case revKindNode:
			ev.NodeID = e.key.val
		}
	}
	if len(byID) == 0 {
		return nil, latestID
	}
	events = make([]RevocationEvent, 0, len(byID))
	for _, ev := range byID {
		events = append(events, *ev)
	}
	slices.SortFunc(events, func(a, b RevocationEvent) int {
		if a.EventID < b.EventID {
			return -1
		}
		if a.EventID > b.EventID {
			return 1
		}
		return 0
	})
	return events, latestID
}

// IsRevoked reports whether jti, sub, or nodeID is revoked at now (with unknown token issued-at,
// so any active subject revocation fails closed).
func (st *RevocationStore) IsRevoked(jti, sub, nodeID string, now time.Time) bool {
	return st.IsRevokedAt(jti, sub, nodeID, time.Time{}, now)
}

// IsRevokedAt reports whether (jti, sub, nodeID) with token issued-at iat is revoked at now.
// For subject-wide revocations, tokens issued at or before RevokedAt (or with unknown zero iat)
// are revoked; tokens issued strictly after RevokedAt are allowed unless matched by jti or nodeID.
func (st *RevocationStore) IsRevokedAt(jti, sub, nodeID string, iat, now time.Time) bool {
	st.mu.Lock()
	defer st.mu.Unlock()
	now = now.UTC()
	if jti != "" {
		if e := st.lookupLiveLocked(revKey{kind: revKindJTI, val: jti}, now); e != nil {
			return true
		}
	}
	if sub != "" {
		if e := st.lookupLiveLocked(revKey{kind: revKindSub, val: sub}, now); e != nil {
			if iat.IsZero() || !iat.UTC().After(e.revokedAt) {
				return true
			}
		}
	}
	if nodeID != "" {
		if e := st.lookupLiveLocked(revKey{kind: revKindNode, val: nodeID}, now); e != nil {
			return true
		}
	}
	return false
}

func (st *RevocationStore) lookupLiveLocked(k revKey, now time.Time) *revEntry {
	e, ok := st.entries[k]
	if !ok {
		return nil
	}
	if !now.Before(e.expiresAt) {
		heap.Remove(&st.order, e.heapIdx)
		delete(st.entries, k)
		return nil
	}
	return e
}

// Len returns the number of active (including not-yet-pruned) entries in the store.
func (st *RevocationStore) Len() int {
	st.mu.Lock()
	defer st.mu.Unlock()
	return len(st.entries)
}

// Evicted returns the total number of non-expired entries evicted due to capacity bounds.
// Always 0 under fail-closed capacity enforcement.
func (st *RevocationStore) Evicted() uint64 {
	st.mu.Lock()
	defer st.mu.Unlock()
	return st.evicted
}

// RejectedFull returns the total number of revocations rejected because the store was full.
func (st *RevocationStore) RejectedFull() uint64 {
	st.mu.Lock()
	defer st.mu.Unlock()
	return st.rejectedFull
}

type revSubscriber struct {
	ch      chan RevocationEvent
	resync  chan struct{}
	dropped atomic.Uint64
}

func (s *Server) clockNow() time.Time {
	if s.Now != nil {
		return s.Now().UTC()
	}
	return s.traffic.clock().UTC()
}

func (s *Server) initRevocation() {
	s.revOnce.Do(func() {
		s.revStore = NewRevocationStore(s.MaxRevocations, s.RevocationTTL)
		s.revSubs = make(map[*revSubscriber]struct{})
		s.revStop = make(chan struct{})
	})
}

func (s *Server) stopRevocation() {
	s.initRevocation()
	s.revStopOnce.Do(func() {
		close(s.revStop)
	})
}

// RevocationStore returns the server's bounded revocation store.
func (s *Server) RevocationStore() *RevocationStore {
	s.initRevocation()
	return s.revStore
}

// IsJWTRevoked reports whether jti, sub, or nodeID is currently revoked on this relay.
func (s *Server) IsJWTRevoked(jti, sub, nodeID string) bool {
	s.initRevocation()
	return s.revStore.IsRevoked(jti, sub, nodeID, s.clockNow())
}

// IsJWTRevokedAt reports whether (jti, sub, nodeID) with issued-at iat is currently revoked on this relay.
func (s *Server) IsJWTRevokedAt(jti, sub, nodeID string, iat time.Time) bool {
	s.initRevocation()
	return s.revStore.IsRevokedAt(jti, sub, nodeID, iat, s.clockNow())
}

// SubscribeRevocations subscribes to instant revocation events pushed through the relay.
// Slow subscribers drop events rather than blocking active socket kicks.
func (s *Server) SubscribeRevocations(buf int) (<-chan RevocationEvent, func()) {
	evCh, _, unsub := s.SubscribeRevocationsWithResync(buf)
	return evCh, unsub
}

// SubscribeRevocationsWithResync subscribes to instant revocation events and receives a
// non-blocking signal on resync whenever events had to be dropped because the buffer was full.
func (s *Server) SubscribeRevocationsWithResync(buf int) (<-chan RevocationEvent, <-chan struct{}, func()) {
	s.initRevocation()
	if buf <= 0 {
		buf = DefaultRevocationSubBuf
	}
	sub := &revSubscriber{
		ch:     make(chan RevocationEvent, buf),
		resync: make(chan struct{}, 1),
	}
	s.revSubMu.Lock()
	s.revSubs[sub] = struct{}{}
	s.revSubMu.Unlock()
	var once sync.Once
	unsub := func() {
		once.Do(func() {
			s.revSubMu.Lock()
			delete(s.revSubs, sub)
			s.revSubMu.Unlock()
		})
	}
	return sub.ch, sub.resync, unsub
}

// subscribeRevocationsWithResync atomically enforces MaxRevocationSubscribers under s.revSubMu,
// registers the subscriber, and snapshots all live revocations with EventID > afterID so no
// event between snapshot and live fan-out can be lost. When afterEpoch does not match the
// store's current epoch (or afterID exceeds latestID after a restart), a full live snapshot
// is returned so the subscriber never skips events from the new process.
func (s *Server) subscribeRevocationsWithResync(buf int, afterEpoch string, afterID uint64) (<-chan RevocationEvent, <-chan struct{}, func(), []RevocationEvent, uint64, string, error) {
	s.initRevocation()
	if buf <= 0 {
		buf = DefaultRevocationSubBuf
	}
	sub := &revSubscriber{
		ch:     make(chan RevocationEvent, buf),
		resync: make(chan struct{}, 1),
	}
	s.revSubMu.Lock()
	if len(s.revSubs) >= MaxRevocationSubscribers {
		s.revSubMu.Unlock()
		return nil, nil, nil, nil, 0, "", ErrTooManyRevocationSubscribers
	}
	s.revSubs[sub] = struct{}{}
	epoch := s.revStore.Epoch()
	effectiveAfter := afterID
	if afterEpoch != "" && afterEpoch != epoch {
		effectiveAfter = 0
	}
	snap, latestID := s.revStore.SnapshotSince(effectiveAfter, s.clockNow())
	s.revSubMu.Unlock()

	var once sync.Once
	unsub := func() {
		once.Do(func() {
			s.revSubMu.Lock()
			delete(s.revSubs, sub)
			s.revSubMu.Unlock()
		})
	}
	return sub.ch, sub.resync, unsub, snap, latestID, epoch, nil
}

func (s *Server) broadcastRevocationLocked(ev RevocationEvent) {
	for sub := range s.revSubs {
		select {
		case sub.ch <- ev:
		default:
			sub.dropped.Add(1)
			select {
			case sub.resync <- struct{}{}:
			default:
			}
		}
	}
}

// RevokeJWT records ev in the bounded revocation store, immediately kicks all matching active
// relay sockets with CodeRevoked, and broadcasts ev to subscribers without blocking.
// Returns the number of active sockets kicked (0 if ev is invalid).
func (s *Server) RevokeJWT(ev RevocationEvent) int {
	kicked, _ := s.RevokeJWTWithErr(ev)
	return kicked
}

// RevokeJWTWithErr is like RevokeJWT and returns any validation or capacity error.
func (s *Server) RevokeJWTWithErr(ev RevocationEvent) (int, error) {
	_, kicked, err := s.revokeJWTWithEvent(ev)
	return kicked, err
}

func (s *Server) revokeJWTWithEvent(ev RevocationEvent) (RevocationEvent, int, error) {
	s.initRevocation()
	now := s.clockNow()
	norm, err := normalizeRevocationEvent(ev, now, s.revStore.defaultTTL, s.revStore.maxTTL)
	if err != nil {
		return RevocationEvent{}, 0, err
	}

	s.revSubMu.Lock()
	recorded, storeErr := s.revStore.Record(norm, now)
	if storeErr == nil {
		s.broadcastRevocationLocked(recorded)
	}
	s.revSubMu.Unlock()

	// A deleted account never gets another entitlement, so all of its entitlements end, whatever their issue time: one
	// issued just before the deletion can look newer than RevokedAt when this relay's clock is behind.
	accountDeleted := norm.Subject != "" && norm.Reason == RevocationReasonAccountDeleted
	accountRevokedAt := norm.RevokedAt
	if accountDeleted {
		accountRevokedAt = norm.ExpiresAt
	}
	// Entitlements are separate from client JWTs and must also be revoked and disconnected.
	entKicked := s.RevokeEntitlement(norm.JTI, norm.ExpiresAt)
	entKicked += s.RevokeAccountEntitlementsBefore(norm.Subject, accountRevokedAt, norm.ExpiresAt)
	entKicked += s.RevokeNodeEntitlementsBefore(norm.NodeID, norm.RevokedAt, norm.ExpiresAt)

	// Kick matching active sockets even if the store is full so live sessions cannot outlive revocation.
	kicked := s.kickSockets(CodeRevoked, func(k *sock) bool {
		if norm.JTI != "" && k.jwtJTI == norm.JTI {
			return true
		}
		if norm.Subject != "" && k.jwtSub == norm.Subject {
			if k.jwtIAT.IsZero() || !k.jwtIAT.After(norm.RevokedAt) {
				return true
			}
		}
		if norm.NodeID != "" && k.nodeID == norm.NodeID {
			if k.jwtJTI == "" && k.jwtSub == "" && k.ent != nil && k.ent.IssuedAt > 0 && time.Unix(k.ent.IssuedAt, 0).UTC().After(norm.RevokedAt) {
				return false
			}
			return true
		}
		return false
	})

	// After the entitlements are revoked, so no register can put a registration back; also when the store is full.
	var eraseErr error
	if accountDeleted && s.Push != nil {
		eraseErr = s.Push.eraseAccount(norm.Subject)
	}

	if storeErr != nil {
		if errors.Is(storeErr, ErrRevocationStoreFull) && s.OnRevocationStoreFull != nil {
			s.OnRevocationStoreFull(norm)
		}
		return norm, kicked + entKicked, storeErr
	}
	return recorded, kicked + entKicked, eraseErr
}

// kickSockets snapshots matching sockets under s.mu, releases s.mu, and closes each matching
// socket under its room lock with code (clients first so a client matching both client and uplink
// revocation receives code rather than CodeOffline).
func (s *Server) kickSockets(code uint16, match func(*sock) bool) int {
	s.mu.Lock()
	var clients, uplinks []*sock
	for k := range s.socks {
		if !match(k) {
			continue
		}
		if k.role == roleNode {
			uplinks = append(uplinks, k)
		} else {
			clients = append(clients, k)
		}
	}
	s.mu.Unlock()

	kicked := 0
	for _, list := range [][]*sock{clients, uplinks} {
		for _, k := range list {
			rm := k.room
			if rm == nil {
				continue
			}
			rm.mu.Lock()
			if !k.closed {
				rm.fail(k, code)
				kicked++
			}
			rm.mu.Unlock()
		}
	}
	return kicked
}

func authorizeBearerToken(w http.ResponseWriter, r *http.Request, expected string) bool {
	if expected == "" {
		http.Error(w, "not found", http.StatusNotFound)
		return false
	}
	tok, present, err := extractRevocationControlBearerToken(r)
	if !present || err != nil {
		http.Error(w, "unauthorized", http.StatusUnauthorized)
		return false
	}
	if subtle.ConstantTimeCompare([]byte(tok), []byte(expected)) != 1 {
		http.Error(w, "forbidden", http.StatusForbidden)
		return false
	}
	return true
}

// authorizeAdmin checks Server.RevocationAdminToken in constant time.
// Returns 404 when unconfigured, 401 when missing/malformed Authorization header, 403 on mismatch.
func (s *Server) authorizeAdmin(w http.ResponseWriter, r *http.Request) bool {
	return authorizeBearerToken(w, r, s.RevocationAdminToken)
}

// authorizeStream checks Server.RevocationStreamToken in constant time.
// Returns 404 when unconfigured, 500 if misconfigured to match RevocationAdminToken,
// 401 when missing/malformed Authorization header, 403 on mismatch.
// Never accepts RevocationAdminToken.
func (s *Server) authorizeStream(w http.ResponseWriter, r *http.Request) bool {
	if s.RevocationStreamToken != "" && s.RevocationAdminToken != "" &&
		subtle.ConstantTimeCompare([]byte(s.RevocationStreamToken), []byte(s.RevocationAdminToken)) == 1 {
		http.Error(w, "stream token must be distinct from admin token", http.StatusInternalServerError)
		return false
	}
	return authorizeBearerToken(w, r, s.RevocationStreamToken)
}

func (s *Server) handleRevocationPush(w http.ResponseWriter, r *http.Request) {
	if !s.authorizeAdmin(w, r) {
		return
	}
	if r.Method != http.MethodPost {
		http.Error(w, "method not allowed", http.StatusMethodNotAllowed)
		return
	}
	body, err := io.ReadAll(io.LimitReader(r.Body, MaxRevocationBodyBytes+1))
	if err != nil {
		http.Error(w, "bad request", http.StatusBadRequest)
		return
	}
	if len(body) > MaxRevocationBodyBytes {
		http.Error(w, "request entity too large", http.StatusRequestEntityTooLarge)
		return
	}
	var ev RevocationEvent
	if err := json.Unmarshal(body, &ev); err != nil {
		http.Error(w, "invalid json", http.StatusBadRequest)
		return
	}
	recorded, kicked, err := s.revokeJWTWithEvent(ev)
	if err != nil {
		if errors.Is(err, ErrRevocationStoreFull) {
			http.Error(w, err.Error(), http.StatusInsufficientStorage)
			return
		}
		if errors.Is(err, ErrPushErase) {
			http.Error(w, err.Error(), http.StatusServiceUnavailable)
			return
		}
		http.Error(w, err.Error(), http.StatusBadRequest)
		return
	}
	w.Header().Set("Content-Type", "application/json")
	w.Header().Set("Cache-Control", "no-store")
	_ = json.NewEncoder(w).Encode(map[string]any{
		"ok":     true,
		"kicked": kicked,
		"event":  recorded,
	})
}

func parseCursorString(raw string) (epoch string, id uint64) {
	raw = strings.TrimSpace(raw)
	if raw == "" {
		return "", 0
	}
	if ep, idPart, ok := strings.Cut(raw, ":"); ok {
		if parsed, err := strconv.ParseUint(strings.TrimSpace(idPart), 10, 64); err == nil {
			return strings.TrimSpace(ep), parsed
		}
		return "", 0
	}
	if parsed, err := strconv.ParseUint(raw, 10, 64); err == nil {
		return "", parsed
	}
	return "", 0
}

func parseResumeCursor(r *http.Request) (epoch string, afterID uint64) {
	if v := strings.TrimSpace(r.Header.Get("Last-Event-ID")); v != "" {
		return parseCursorString(v)
	}
	if v := strings.TrimSpace(r.URL.Query().Get("after")); v != "" {
		return parseCursorString(v)
	}
	return "", 0
}

func formatStreamCursor(epoch string, id uint64) string {
	if epoch == "" {
		return strconv.FormatUint(id, 10)
	}
	return epoch + ":" + strconv.FormatUint(id, 10)
}

func (s *Server) handleRevocationStream(w http.ResponseWriter, r *http.Request) {
	if !s.authorizeStream(w, r) {
		return
	}
	if r.Method != http.MethodGet {
		http.Error(w, "method not allowed", http.StatusMethodNotAllowed)
		return
	}
	flusher, ok := w.(http.Flusher)
	if !ok {
		http.Error(w, "streaming unsupported", http.StatusInternalServerError)
		return
	}

	afterEpoch, afterID := parseResumeCursor(r)
	evCh, resyncCh, unsub, snap, latestID, epoch, err := s.subscribeRevocationsWithResync(DefaultRevocationSubBuf, afterEpoch, afterID)
	if err != nil {
		if errors.Is(err, ErrTooManyRevocationSubscribers) {
			http.Error(w, "too many subscribers", http.StatusTooManyRequests)
			return
		}
		http.Error(w, err.Error(), http.StatusInternalServerError)
		return
	}
	defer unsub()

	sse := strings.Contains(r.Header.Get("Accept"), "text/event-stream")
	if sse {
		w.Header().Set("Content-Type", "text/event-stream")
	} else {
		w.Header().Set("Content-Type", "application/x-ndjson")
	}
	w.Header().Set("Cache-Control", "no-store")
	w.WriteHeader(http.StatusOK)

	writeEvent := func(ev RevocationEvent) error {
		if ev.Epoch == "" {
			ev.Epoch = epoch
		}
		b, err := json.Marshal(ev)
		if err != nil {
			return nil
		}
		if sse {
			_, err = fmt.Fprintf(w, "id: %s\nevent: revocation\ndata: %s\n\n", formatStreamCursor(ev.Epoch, ev.EventID), b)
			return err
		}
		_, err = w.Write(append(b, '\n'))
		return err
	}
	writeControl := func(kind string, id uint64) error {
		b, err := json.Marshal(struct {
			Type          string `json:"type"`
			Epoch         string `json:"epoch"`
			LatestEventID uint64 `json:"latestEventId"`
		}{
			Type:          kind,
			Epoch:         epoch,
			LatestEventID: id,
		})
		if err != nil {
			return err
		}
		if sse {
			_, err = fmt.Fprintf(w, "id: %s\nevent: %s\ndata: %s\n\n", formatStreamCursor(epoch, id), kind, b)
			return err
		}
		_, err = w.Write(append(b, '\n'))
		return err
	}
	writeSynced := func(id uint64) error { return writeControl("synced", id) }
	writeResync := func(id uint64) error { return writeControl("resync", id) }
	writeKeepalive := func() error {
		if sse {
			_, err := io.WriteString(w, ": keepalive\n\n")
			return err
		}
		_, err := io.WriteString(w, "{\"type\":\"keepalive\"}\n")
		return err
	}

	// Flush initial catch-up snapshot followed by synced marker.
	// lastSentID is anchored strictly to the current store's latestID (never a stale client afterID),
	// so after a relay restart live events 1..N are always delivered.
	var lastSentID uint64
	for _, ev := range snap {
		if err := writeEvent(ev); err != nil {
			return
		}
		if ev.EventID > lastSentID {
			lastSentID = ev.EventID
		}
	}
	if latestID > lastSentID {
		lastSentID = latestID
	}
	if err := writeSynced(latestID); err != nil {
		return
	}
	flusher.Flush()

	keepalive := s.RevocationKeepalive
	if keepalive <= 0 {
		keepalive = DefaultRevocationKeepalive
	}
	ticker := time.NewTicker(keepalive)
	defer ticker.Stop()

	ctx := r.Context()
	for {
		select {
		case <-ctx.Done():
			return
		case <-s.revStop:
			return
		case ev := <-evCh:
			if ev.EventID <= lastSentID {
				continue
			}
			if err := writeEvent(ev); err != nil {
				return
			}
			lastSentID = ev.EventID
			flusher.Flush()
		case <-resyncCh:
			fullSnap, fullLatest := s.revStore.SnapshotSince(0, s.clockNow())
			if err := writeResync(fullLatest); err != nil {
				return
			}
			for _, ev := range fullSnap {
				if err := writeEvent(ev); err != nil {
					return
				}
				if ev.EventID > lastSentID {
					lastSentID = ev.EventID
				}
			}
			if fullLatest > lastSentID {
				lastSentID = fullLatest
			}
			if err := writeSynced(fullLatest); err != nil {
				return
			}
			flusher.Flush()
		case <-ticker.C:
			if err := writeKeepalive(); err != nil {
				return
			}
			flusher.Flush()
		}
	}
}
