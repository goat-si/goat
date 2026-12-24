package relayserver

import (
	"crypto/ed25519"
	"encoding/json"
	"errors"
	"io"
	"net/http"
	"strconv"
	"strings"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/strictjson"
)

// HTTP surface of the push service:
//
//	PUT    /v1/push/devices/{deviceId}  phone registers or refreshes a token (body signed, pen-push/1 register)
//	DELETE /v1/push/devices/{deviceId}  phone removes it (headers signed, pen-push/1 unregister)
//	POST   /v1/push/notify              host rings the doorbell (body signed, pen-push/1, /2 or /3 notify)
//
// Every request carries a relay entitlement (Authorization: Bearer or X-Pen-Entitlement) whose
// accountId is the request's account, like account rooms. Notify needs a host-scoped entitlement
// whose nodeId is the signing key's node id.

const (
	pushDevicesPrefix   = "/v1/push/devices/"
	pushNotifyPath      = "/v1/push/notify"
	maxPushRegisterBody = 4 << 10
	// Sixteen sealed envelopes of the largest size fit.
	maxPushNotifyBody = 64 << 10
)

// PushRegisterMessage is the byte string a phone signs for PUT /v1/push/devices/{deviceId}
// (the phone signs the same bytes: goat2-mobile-transport svc/push.rs push_register_message).
func PushRegisterMessage(deviceID, accountID, platform, pushToken, environment string, tsMs int64) []byte {
	return pushMessage("pen-push/1 register", deviceID, accountID, platform, pushToken, environment, strconv.FormatInt(tsMs, 10))
}

// PushUnregisterMessage is the byte string a phone signs for DELETE /v1/push/devices/{deviceId}
// (the phone signs the same bytes: goat2-mobile-transport svc/push.rs push_unregister_message).
func PushUnregisterMessage(deviceID, accountID string, tsMs int64) []byte {
	return pushMessage("pen-push/1 unregister", deviceID, accountID, strconv.FormatInt(tsMs, 10))
}

// PushNotifyMessage is the byte string a host signs for POST /v1/push/notify: the domain
// "pen-push/1 notify", then accountId, eventId, kind, the target device ids joined by ","
// (empty when absent), ttlSec and badgeHint in decimal (empty when absent) and tsMs, each
// preceded by a NUL byte.
func PushNotifyMessage(accountID, eventID, kind string, targetDeviceIDs []string, ttlSec, badgeHint *int, tsMs int64) []byte {
	opt := func(v *int) string {
		if v == nil {
			return ""
		}
		return strconv.Itoa(*v)
	}
	return pushMessage("pen-push/1 notify", accountID, eventID, kind, strings.Join(targetDeviceIDs, ","), opt(ttlSec), opt(badgeHint),
		strconv.FormatInt(tsMs, 10))
}

// PushNotifyMessageV2 is the extended byte string a host signs when any opaque routing identifier
// (threadId, botId, environmentId) is present: domain "pen-push/2 notify", the v1 fields, then
// threadId, botId and environmentId (empty when absent), each preceded by a NUL byte.
func PushNotifyMessageV2(accountID, eventID, kind string, targetDeviceIDs []string, ttlSec, badgeHint *int, tsMs int64, threadID, botID, environmentID string) []byte {
	opt := func(v *int) string {
		if v == nil {
			return ""
		}
		return strconv.Itoa(*v)
	}
	return pushMessage("pen-push/2 notify", accountID, eventID, kind, strings.Join(targetDeviceIDs, ","), opt(ttlSec), opt(badgeHint),
		strconv.FormatInt(tsMs, 10), threadID, botID, environmentID)
}

func validPushOpaqueID(s string) bool {
	if len(s) == 0 || len(s) > 128 || s[0] == '.' || strings.Contains(s, "..") {
		return false
	}
	for i := 0; i < len(s); i++ {
		c := s[i]
		ok := (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || (c >= '0' && c <= '9') || c == '.' || c == '_' || c == '-'
		if !ok {
			return false
		}
	}
	return true
}

func pushMessage(domain string, fields ...string) []byte {
	n := len(domain)
	for _, f := range fields {
		n += 1 + len(f)
	}
	b := make([]byte, 0, n)
	b = append(b, domain...)
	for _, f := range fields {
		b = append(b, 0)
		b = append(b, f...)
	}
	return b
}

// PushNotifyRequest is the POST /v1/push/notify body.
type PushNotifyRequest struct {
	AccountID       string   `json:"accountId"`
	EventID         string   `json:"eventId"`
	Kind            string   `json:"kind"`
	TargetDeviceIDs []string `json:"targetDeviceIds,omitempty"`
	TTLSec          *int     `json:"ttlSec,omitempty"`
	BadgeHint       *int     `json:"badgeHint,omitempty"`
	ThreadID        string   `json:"threadId,omitempty"`
	BotID           string   `json:"botId,omitempty"`
	EnvironmentID   string   `json:"environmentId,omitempty"`
	// SealedEnvelopes is present (even empty) for a sealed notify, which carries no kind, targets or routing ids.
	SealedEnvelopes   *[]PushSealedEnvelope `json:"sealedEnvelopes,omitempty"`
	WithheldDeviceIDs []string              `json:"withheldDeviceIds,omitempty"`
	TsMs              int64                 `json:"tsMs"`
	PubKey            string                `json:"pubKey"`
	Signature         string                `json:"signature"`
}

type pushRegisterBody struct {
	DeviceID    string `json:"deviceId"`
	AccountID   string `json:"accountId"`
	Platform    string `json:"platform"`
	PushToken   string `json:"pushToken"`
	Environment string `json:"environment"`
	SignPub     string `json:"signPub"`
	NoisePub    string `json:"noisePub"`
	TS          int64  `json:"ts"`
	Proof       string `json:"proof"`
}

func (s *Server) servePush(w http.ResponseWriter, r *http.Request) {
	w.Header().Set("cache-control", "no-store")
	if s.Push == nil {
		http.Error(w, "not found", http.StatusNotFound)
		return
	}
	if r.URL.Path == pushNotifyPath {
		if r.Method != http.MethodPost {
			w.Header().Set("Allow", http.MethodPost)
			http.Error(w, "method not allowed", http.StatusMethodNotAllowed)
			return
		}
		s.handlePushNotify(w, r)
		return
	}
	deviceID, ok := strings.CutPrefix(r.URL.Path, pushDevicesPrefix)
	if !ok {
		http.Error(w, "not found", http.StatusNotFound)
		return
	}
	if !validPushDeviceID(deviceID) {
		http.Error(w, "bad device id", http.StatusBadRequest)
		return
	}
	switch r.Method {
	case http.MethodPut:
		s.handlePushRegister(w, r, deviceID)
	case http.MethodDelete:
		s.handlePushUnregister(w, r, deviceID)
	default:
		w.Header().Set("Allow", "PUT, DELETE")
		http.Error(w, "method not allowed", http.StatusMethodNotAllowed)
	}
}

// readPushBody reads at most max bytes; a longer body is 413.
func readPushBody(w http.ResponseWriter, r *http.Request, max int64) ([]byte, bool) {
	b, err := io.ReadAll(http.MaxBytesReader(w, r.Body, max))
	if err != nil {
		var mbe *http.MaxBytesError
		if errors.As(err, &mbe) {
			http.Error(w, "body too large", http.StatusRequestEntityTooLarge)
		} else {
			http.Error(w, "bad body", http.StatusBadRequest)
		}
		return nil, false
	}
	return b, true
}

func (s *Server) pushNow() time.Time {
	if s.Push != nil && s.Push.c.Now != nil {
		return s.Push.c.Now()
	}
	return time.Now()
}

func (s *Server) pushFresh(tsMs int64) bool {
	d := s.pushNow().Sub(time.UnixMilli(tsMs))
	return tsMs > 0 && d <= PushSkew && d >= -PushSkew
}

// pushFenced reports whether tsMs predates the push service when it has no store. With a store,
// dedupe entries, last timestamps and tombstones are durable and survive a restart; without one
// (tests, development) requests signed before the start are refused as a best effort. The relay
// command refuses delivery without a store.
func (s *Server) pushFenced(tsMs int64, notify bool) bool {
	return s.Push.c.StorePath == "" && tsMs < s.Push.startMs
}

// pushEntitlement checks the request's entitlement for accountID. Hosts (notify) need an uplink
// or push:notify scope and an entitlement bound to signPub's node id; phones need a client or
// push:register scope, and a node id in their entitlement must be signPub's.
func (s *Server) pushEntitlement(r *http.Request, accountID string, signPub ed25519.PublicKey, notify bool) (int, string) {
	if s.Entitlements == nil {
		return http.StatusForbidden, "relay entitlement verifier not configured"
	}
	token := extractEntitlementToken(r)
	if token == "" {
		return http.StatusUnauthorized, "relay entitlement required"
	}
	ent, err := s.verifyEntitlementToken(r, token)
	if err != nil {
		if errors.Is(err, ErrEntitlementRevoked) {
			return http.StatusForbidden, "relay entitlement revoked"
		}
		return http.StatusForbidden, "invalid relay entitlement"
	}
	if !ent.CanRelay() {
		return http.StatusForbidden, "relay disabled for entitlement"
	}
	if ent.AccountID == "" || ent.AccountID != accountID {
		return http.StatusForbidden, "entitlement account mismatch"
	}
	nodeID := ident.NodeID(signPub)
	if notify {
		scoped := ent.HasUplinkScope() || ent.HasScope("push:notify")
		if !s.multiTenantEntitlement() {
			scoped = ent.AllowsScope("relay", "uplink", "relay:uplink", "push", "push:notify")
		}
		if !scoped {
			return http.StatusForbidden, "entitlement scope denied"
		}
		if ent.NodeID == "" || ent.NodeID != nodeID {
			return http.StatusForbidden, "entitlement node mismatch"
		}
		return 0, ""
	}
	scoped := ent.HasClientScope() || ent.HasScope("push") || ent.HasScope("push:register")
	if !s.multiTenantEntitlement() {
		scoped = ent.AllowsScope("relay", "client", "relay:client", "control", "relay:control", "push", "push:register")
	}
	if !scoped {
		return http.StatusForbidden, "entitlement scope denied"
	}
	if ent.NodeID != "" && ent.NodeID != nodeID {
		return http.StatusForbidden, "entitlement node mismatch"
	}
	return 0, ""
}

func decodeKey(s string, n int) ([]byte, bool) {
	if len(s) > 2*n+4 {
		return nil, false
	}
	b, err := ident.B64.DecodeString(s)
	return b, err == nil && len(b) == n
}

func pushRegistryStatus(w http.ResponseWriter, err error) {
	switch {
	case errors.Is(err, errPushHijack):
		http.Error(w, "device registered to another key", http.StatusForbidden)
	case errors.Is(err, errPushStale):
		http.Error(w, "stale timestamp", http.StatusConflict)
	case errors.Is(err, errPushAccountFull):
		http.Error(w, "too many devices for this account", http.StatusConflict)
	case errors.Is(err, errPushFull), errors.Is(err, errPushClosed):
		http.Error(w, "push registry unavailable", http.StatusServiceUnavailable)
	case errors.Is(err, errPushStore):
		http.Error(w, "push store unavailable", http.StatusServiceUnavailable)
	case errors.Is(err, errPushNotFound):
		http.Error(w, "device not registered", http.StatusNotFound)
	default:
		http.Error(w, "push error", http.StatusInternalServerError)
	}
}

func (s *Server) handlePushRegister(w http.ResponseWriter, r *http.Request, deviceID string) {
	if !s.Push.allowSource(s.clientSourceKey(r)) {
		w.Header().Set("Retry-After", "1")
		http.Error(w, "too many requests", http.StatusTooManyRequests)
		return
	}
	raw, ok := readPushBody(w, r, maxPushRegisterBody)
	if !ok {
		return
	}
	var b pushRegisterBody
	if err := strictjson.Unmarshal(raw, &b); err != nil {
		http.Error(w, "malformed body", http.StatusBadRequest)
		return
	}
	if b.DeviceID != deviceID || !ValidAccountID(b.AccountID) || !validPushPlatform(b.Platform) ||
		!validPushEnv(b.Environment) || !validPushToken(b.PushToken) {
		http.Error(w, "bad registration", http.StatusBadRequest)
		return
	}
	signPub, ok1 := decodeKey(b.SignPub, ed25519.PublicKeySize)
	_, ok2 := decodeKey(b.NoisePub, 32)
	sig, ok3 := decodeKey(b.Proof, ed25519.SignatureSize)
	if !ok1 || !ok2 || !ok3 {
		http.Error(w, "bad key or proof", http.StatusBadRequest)
		return
	}
	// The client repeats the proof in headers; when present they must agree with the body.
	if h := r.Header.Get("X-Pen-Timestamp"); h != "" && h != strconv.FormatInt(b.TS, 10) ||
		r.Header.Get("X-Pen-Signature") != "" && r.Header.Get("X-Pen-Signature") != b.Proof ||
		r.Header.Get("X-Pen-Sign-Pub") != "" && r.Header.Get("X-Pen-Sign-Pub") != b.SignPub {
		http.Error(w, "header and body disagree", http.StatusBadRequest)
		return
	}
	if !s.pushFresh(b.TS) || s.pushFenced(b.TS, false) {
		http.Error(w, "timestamp outside allowed skew", http.StatusUnauthorized)
		return
	}
	if !ed25519.Verify(signPub, PushRegisterMessage(deviceID, b.AccountID, b.Platform, b.PushToken, b.Environment, b.TS), sig) {
		http.Error(w, "bad signature", http.StatusUnauthorized)
		return
	}
	var (
		at  int64
		err error
	)
	for {
		// Read before the check: an account erased after it makes register refuse, and the entitlement is checked again.
		erasures := s.Push.erasures.Load()
		if status, msg := s.pushEntitlement(r, b.AccountID, signPub, false); status != 0 {
			http.Error(w, msg, status)
			return
		}
		at, err = s.Push.register(pushRegistration{account: b.AccountID, device: deviceID, platform: b.Platform, env: b.Environment,
			token: b.PushToken, owner: string(signPub), tsMs: b.TS, erasures: erasures})
		if !errors.Is(err, errPushErased) {
			break
		}
	}
	if err != nil {
		pushRegistryStatus(w, err)
		return
	}
	w.Header().Set("content-type", "application/json")
	json.NewEncoder(w).Encode(struct {
		Registered     bool  `json:"registered"`
		RegisteredAtMs int64 `json:"registeredAtMs"`
	}{true, at})
}

func (s *Server) handlePushUnregister(w http.ResponseWriter, r *http.Request, deviceID string) {
	if !s.Push.allowSource(s.clientSourceKey(r)) {
		w.Header().Set("Retry-After", "1")
		http.Error(w, "too many requests", http.StatusTooManyRequests)
		return
	}
	if _, ok := readPushBody(w, r, 0); !ok {
		return
	}
	accountID := r.Header.Get("X-Pen-Account-Id")
	tsMs, err := strconv.ParseInt(r.Header.Get("X-Pen-Timestamp"), 10, 64)
	signPub, ok1 := decodeKey(r.Header.Get("X-Pen-Sign-Pub"), ed25519.PublicKeySize)
	sig, ok2 := decodeKey(r.Header.Get("X-Pen-Signature"), ed25519.SignatureSize)
	if !ValidAccountID(accountID) || err != nil || !ok1 || !ok2 {
		http.Error(w, "bad unregister request", http.StatusBadRequest)
		return
	}
	if !s.pushFresh(tsMs) || s.pushFenced(tsMs, false) {
		http.Error(w, "timestamp outside allowed skew", http.StatusUnauthorized)
		return
	}
	if !ed25519.Verify(signPub, PushUnregisterMessage(deviceID, accountID, tsMs), sig) {
		http.Error(w, "bad signature", http.StatusUnauthorized)
		return
	}
	if status, msg := s.pushEntitlement(r, accountID, signPub, false); status != 0 {
		http.Error(w, msg, status)
		return
	}
	if err := s.Push.unregister(accountID, deviceID, string(signPub), tsMs); err != nil {
		pushRegistryStatus(w, err)
		return
	}
	w.WriteHeader(http.StatusNoContent)
}

func (s *Server) handlePushNotify(w http.ResponseWriter, r *http.Request) {
	if !s.Push.allowNotifySource(s.clientSourceKey(r)) {
		w.Header().Set("Retry-After", "1")
		http.Error(w, "too many requests", http.StatusTooManyRequests)
		return
	}
	raw, ok := readPushBody(w, r, maxPushNotifyBody)
	if !ok {
		return
	}
	var q PushNotifyRequest
	if err := strictjson.Unmarshal(raw, &q); err != nil {
		http.Error(w, "malformed body", http.StatusBadRequest)
		return
	}
	if q.SealedEnvelopes != nil || q.WithheldDeviceIDs != nil {
		s.handleSealedNotify(w, r, q)
		return
	}
	if !ValidAccountID(q.AccountID) || !validPushEventID(q.EventID) || !ValidPushKind(q.Kind) {
		http.Error(w, "bad notify request", http.StatusBadRequest)
		return
	}
	if q.Kind == PushKindDismiss && (q.ThreadID == "" || q.BadgeHint == nil) {
		http.Error(w, "dismiss needs threadId and badgeHint", http.StatusBadRequest)
		return
	}
	if q.TargetDeviceIDs != nil {
		if len(q.TargetDeviceIDs) == 0 || len(q.TargetDeviceIDs) > maxPushTargets {
			http.Error(w, "bad targetDeviceIds", http.StatusBadRequest)
			return
		}
		seen := make(map[string]bool, len(q.TargetDeviceIDs))
		for _, id := range q.TargetDeviceIDs {
			if !validPushDeviceID(id) || seen[id] {
				http.Error(w, "bad targetDeviceIds", http.StatusBadRequest)
				return
			}
			seen[id] = true
		}
	}
	maxTTL := MaxPushBotReplyTTL
	ttl := s.Push.c.BotReplyTTL
	if q.Kind == PushKindNeedsYou {
		maxTTL, ttl = MaxPushNeedsYouTTL, s.Push.c.NeedsYouTTL
	}
	if q.TTLSec != nil {
		if *q.TTLSec < 1 || time.Duration(*q.TTLSec)*time.Second > maxTTL {
			http.Error(w, "bad ttlSec", http.StatusBadRequest)
			return
		}
		ttl = time.Duration(*q.TTLSec) * time.Second
	}
	if q.BadgeHint != nil && (*q.BadgeHint < 0 || *q.BadgeHint > pushBadgeMax) {
		http.Error(w, "bad badgeHint", http.StatusBadRequest)
		return
	}
	if q.ThreadID != "" && !validPushOpaqueID(q.ThreadID) {
		http.Error(w, "bad threadId", http.StatusBadRequest)
		return
	}
	if q.BotID != "" && !validPushOpaqueID(q.BotID) {
		http.Error(w, "bad botId", http.StatusBadRequest)
		return
	}
	if q.EnvironmentID != "" && !validPushOpaqueID(q.EnvironmentID) {
		http.Error(w, "bad environmentId", http.StatusBadRequest)
		return
	}
	pub, ok1 := decodeKey(q.PubKey, ed25519.PublicKeySize)
	sig, ok2 := decodeKey(q.Signature, ed25519.SignatureSize)
	if !ok1 || !ok2 {
		http.Error(w, "bad key or signature", http.StatusBadRequest)
		return
	}
	if q.EnvironmentID != "" && q.EnvironmentID != ident.NodeID(pub) {
		http.Error(w, "environmentId mismatch", http.StatusForbidden)
		return
	}
	if !s.pushFresh(q.TsMs) || s.pushFenced(q.TsMs, true) {
		http.Error(w, "timestamp outside allowed skew", http.StatusUnauthorized)
		return
	}
	var msg []byte
	if q.ThreadID != "" || q.BotID != "" || q.EnvironmentID != "" {
		msg = PushNotifyMessageV2(q.AccountID, q.EventID, q.Kind, q.TargetDeviceIDs, q.TTLSec, q.BadgeHint, q.TsMs, q.ThreadID, q.BotID, q.EnvironmentID)
	} else {
		msg = PushNotifyMessage(q.AccountID, q.EventID, q.Kind, q.TargetDeviceIDs, q.TTLSec, q.BadgeHint, q.TsMs)
	}
	if !ed25519.Verify(pub, msg, sig) {
		http.Error(w, "bad signature", http.StatusUnauthorized)
		return
	}
	if status, msg := s.pushEntitlement(r, q.AccountID, pub, true); status != 0 {
		http.Error(w, msg, status)
		return
	}
	res, err := s.Push.notify(pushNotify{
		account: q.AccountID, eventID: q.EventID, kind: q.Kind, targets: q.TargetDeviceIDs,
		ttl: ttl, badge: q.BadgeHint, threadID: q.ThreadID, botID: q.BotID, environmentID: q.EnvironmentID,
		host: string(pub),
	})
	if errors.Is(err, errPushHostLimited) {
		w.Header().Set("Retry-After", "1")
		http.Error(w, "too many requests", http.StatusTooManyRequests)
		return
	}
	if err != nil {
		http.Error(w, "push unavailable", http.StatusServiceUnavailable)
		return
	}
	w.Header().Set("content-type", "application/json")
	w.WriteHeader(http.StatusAccepted)
	json.NewEncoder(w).Encode(res)
}
