package relayserver

import (
	"crypto/ed25519"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"net/http"
	"sort"
	"strconv"
	"strings"
	"time"
)

// Sealed pushes (pen-push/3): the host encrypted the whole alert for one phone, and the relay carries it. The relay
// learns the device, a key id, a counter, whether it is an alert or a clear and an opaque collapse token; it cannot
// read, change or re-address the rest. The shared vector is
// crates/goat2-contracts/tests/fixtures/sealed_push_vectors_v1.json.

const (
	maxPushEnvelopes = DefaultPushMaxDevicesPerAccount
	maxPushWithheld  = 64
	// maxPushSealedTTL is the longest a gateway may hold a sealed push.
	maxPushSealedTTL = 3600
	// base64url of 1 and of 2048 plaintext bytes with the 16-byte tag.
	minPushCiphertext = 23
	maxPushCiphertext = 2752
	// Sequence numbers stay exact in every JSON reader.
	maxPushSeq = 1<<53 - 1

	PushSealAlert = "alert"
	PushSealClear = "clear"

	// The only words a phone shows when it cannot open a sealed alert.
	pushSealedTitle = "GOAT"
	pushSealedBody  = "New notification"
)

// PushSealedEnvelope is one device's envelope.
type PushSealedEnvelope struct {
	DeviceID      string `json:"deviceId"`
	V             int64  `json:"v"`
	Kid           string `json:"kid"`
	Ep            int64  `json:"ep"`
	Seq           int64  `json:"seq"`
	Op            string `json:"op"`
	CollapseToken string `json:"collapseToken"`
	Ct            string `json:"ct"`
}

func pushB64URL(s string) bool {
	for i := 0; i < len(s); i++ {
		c := s[i]
		if !(c >= 'a' && c <= 'z' || c >= 'A' && c <= 'Z' || c >= '0' && c <= '9' || c == '-' || c == '_') {
			return false
		}
	}
	return true
}

// valid checks sizes and alphabets only; what is inside is the phone's business.
func (e PushSealedEnvelope) valid() bool {
	if !validPushDeviceID(e.DeviceID) || e.V != 1 || len(e.Kid) != 22 || !pushB64URL(e.Kid) ||
		e.Ep < 1 || e.Ep > 1<<32-1 || e.Seq < 1 || e.Seq > maxPushSeq ||
		(e.Op != PushSealAlert && e.Op != PushSealClear) || len(e.CollapseToken) != 32 ||
		len(e.Ct) < minPushCiphertext || len(e.Ct) > maxPushCiphertext || !pushB64URL(e.Ct) {
		return false
	}
	for i := 0; i < len(e.CollapseToken); i++ {
		c := e.CollapseToken[i]
		if !(c >= '0' && c <= '9' || c >= 'a' && c <= 'f') {
			return false
		}
	}
	return true
}

func (e PushSealedEnvelope) clear() bool { return e.Op == PushSealClear }

// PushNotifyMessageV3 is the byte string a host signs for a sealed notify: domain "pen-push/3 notify", then accountId,
// eventId, ttlSec, badgeHint (empty when absent), tsMs, the withheld device ids joined by "," and the hex SHA-256 of
// the envelopes (their eight fields in order, each followed by a NUL byte), each preceded by a NUL byte.
func PushNotifyMessageV3(accountID, eventID string, ttlSec int, badgeHint *int, tsMs int64, withheld []string, envelopes []PushSealedEnvelope) []byte {
	h := sha256.New()
	for _, e := range envelopes {
		for _, f := range []string{e.DeviceID, strconv.FormatInt(e.V, 10), e.Kid, strconv.FormatInt(e.Ep, 10),
			strconv.FormatInt(e.Seq, 10), e.Op, e.CollapseToken, e.Ct} {
			h.Write([]byte(f))
			h.Write([]byte{0})
		}
	}
	badge := ""
	if badgeHint != nil {
		badge = strconv.Itoa(*badgeHint)
	}
	return pushMessage("pen-push/3 notify", accountID, eventID, strconv.Itoa(ttlSec), badge, strconv.FormatInt(tsMs, 10),
		strings.Join(withheld, ","), hex.EncodeToString(h.Sum(nil)))
}

// pushRoster is what a sealed notify's answer adds: the account's registrations that got no envelope and are not
// another name of a phone that did, and the envelopes' devices that are not registered.
type pushRoster struct {
	Unsealed []string `json:"unsealedDeviceIds,omitempty"`
	Gone     []string `json:"goneDeviceIds,omitempty"`
}

// rosterLocked: a phone registered under several ids has one token, so an id is covered when any covered or withheld
// id has its token.
func (p *PushService) rosterLocked(n pushNotify) pushRoster {
	type token struct{ platform, token string }
	var r pushRoster
	devs := p.byAccount[n.account]
	named := make(map[string]bool, len(n.sealed)+len(n.withheld))
	tokens := make(map[token]bool, len(n.sealed)+len(n.withheld))
	name := func(id string) bool {
		named[id] = true
		d := devs[id]
		if d != nil {
			tokens[token{d.platform, d.token}] = true
		}
		return d != nil
	}
	for _, e := range n.sealed {
		if !name(e.DeviceID) {
			r.Gone = append(r.Gone, e.DeviceID)
		}
	}
	for _, id := range n.withheld {
		name(id)
	}
	for id, d := range devs {
		if !named[id] && !tokens[token{d.platform, d.token}] {
			r.Unsealed = append(r.Unsealed, id)
		}
	}
	sort.Strings(r.Unsealed)
	return r
}

// sealedMessage is the provider message of one device's envelope.
func sealedMessage(n pushNotify, e PushSealedEnvelope) PushMessage {
	m := PushMessage{EventID: n.eventID, TTL: n.ttl, CollapseID: e.CollapseToken, Sealed: &e}
	if e.clear() {
		m.Badge = n.badge
	}
	return m
}

type apnsSealedAps struct {
	Alert            *apnsAlert `json:"alert,omitempty"`
	MutableContent   int        `json:"mutable-content,omitempty"`
	Sound            string     `json:"sound,omitempty"`
	Badge            *int       `json:"badge,omitempty"`
	ContentAvailable int        `json:"content-available,omitempty"`
}

type apnsSeal struct {
	V   int64  `json:"v"`
	Kid string `json:"kid"`
	Ep  int64  `json:"ep"`
	Seq int64  `json:"seq"`
	Op  string `json:"op"`
	C   string `json:"c"`
	Ct  string `json:"ct"`
}

type apnsSealedPayload struct {
	Aps  apnsSealedAps `json:"aps"`
	Seal apnsSeal      `json:"goat_seal"`
}

// apnsSealedBody: an alert shows the neutral copy until the app's notification service extension replaces it
// (mutable-content). A clear has no alert, so iOS shows nothing: it sets the badge itself and wakes the app
// (content-available) to drop the delivered alerts. An extension cannot hide an alert, so a clear never has one.
func apnsSealedBody(m PushMessage) ([]byte, error) {
	e := m.Sealed
	aps := apnsSealedAps{Alert: &apnsAlert{Title: pushSealedTitle, Body: pushSealedBody}, MutableContent: 1, Sound: "default"}
	if e.clear() {
		aps = apnsSealedAps{Badge: m.Badge, ContentAvailable: 1}
	}
	return json.Marshal(apnsSealedPayload{Aps: aps,
		Seal: apnsSeal{V: e.V, Kid: e.Kid, Ep: e.Ep, Seq: e.Seq, Op: e.Op, C: e.CollapseToken, Ct: e.Ct}})
}

// fcmSealedMessage is data-only, so the app's messaging service always runs and nothing shows before it opened the
// envelope. A clear shares its alert's collapse key, so it replaces one that was not delivered yet.
func fcmSealedMessage(token string, m PushMessage, ttl time.Duration) fcmMessage {
	e := m.Sealed
	priority := "HIGH"
	if e.clear() {
		priority = "NORMAL"
	}
	return fcmMessage{
		Token: token,
		Data: map[string]string{
			"goat_seal_v":   strconv.FormatInt(e.V, 10),
			"goat_seal_kid": e.Kid,
			"goat_seal_ep":  strconv.FormatInt(e.Ep, 10),
			"goat_seal_seq": strconv.FormatInt(e.Seq, 10),
			"goat_seal_op":  e.Op,
			"goat_seal_c":   e.CollapseToken,
			"goat_seal_ct":  e.Ct,
		},
		Android: fcmAndroid{
			Priority:    priority,
			TTL:         strconv.FormatInt(pushTTLSeconds(ttl), 10) + "s",
			CollapseKey: e.CollapseToken,
		},
	}
}

// handleSealedNotify carries envelopes the relay cannot read. The request may not name a kind, a target list or any
// routing id, so nothing about the alert is here in the clear. The answer also names the account's registrations that
// no envelope covered.
func (s *Server) handleSealedNotify(w http.ResponseWriter, r *http.Request, q PushNotifyRequest) {
	bad := func(msg string) { http.Error(w, msg, http.StatusBadRequest) }
	if !ValidAccountID(q.AccountID) || !validPushEventID(q.EventID) {
		bad("bad notify request")
		return
	}
	if q.TargetDeviceIDs != nil || q.Kind != "" || q.ThreadID != "" || q.BotID != "" || q.EnvironmentID != "" {
		bad("a sealed notify carries no kind, targets or routing ids")
		return
	}
	if q.SealedEnvelopes == nil {
		bad("withheldDeviceIds needs sealedEnvelopes")
		return
	}
	envelopes := *q.SealedEnvelopes
	seen := make(map[string]bool, len(envelopes))
	clears := true
	if len(envelopes) > maxPushEnvelopes {
		bad("bad sealedEnvelopes")
		return
	}
	for _, e := range envelopes {
		if !e.valid() || seen[e.DeviceID] {
			bad("bad sealedEnvelopes")
			return
		}
		seen[e.DeviceID] = true
		clears = clears && e.clear()
	}
	if len(q.WithheldDeviceIDs) > maxPushWithheld {
		bad("bad withheldDeviceIds")
		return
	}
	for _, id := range q.WithheldDeviceIDs {
		if !validPushDeviceID(id) {
			bad("bad withheldDeviceIds")
			return
		}
	}
	if q.TTLSec == nil || *q.TTLSec < 1 || *q.TTLSec > maxPushSealedTTL {
		bad("bad ttlSec")
		return
	}
	// An alert's badge travels sealed; a clear's is for iOS, which sets it without waking the app.
	if q.BadgeHint != nil && (*q.BadgeHint < 0 || *q.BadgeHint > pushBadgeMax || !clears) {
		bad("bad badgeHint")
		return
	}
	pub, ok1 := decodeKey(q.PubKey, ed25519.PublicKeySize)
	sig, ok2 := decodeKey(q.Signature, ed25519.SignatureSize)
	if !ok1 || !ok2 {
		bad("bad key or signature")
		return
	}
	if !s.pushFresh(q.TsMs) || s.pushFenced(q.TsMs, true) {
		http.Error(w, "timestamp outside allowed skew", http.StatusUnauthorized)
		return
	}
	if !ed25519.Verify(pub, PushNotifyMessageV3(q.AccountID, q.EventID, *q.TTLSec, q.BadgeHint, q.TsMs, q.WithheldDeviceIDs, envelopes), sig) {
		http.Error(w, "bad signature", http.StatusUnauthorized)
		return
	}
	if status, msg := s.pushEntitlement(r, q.AccountID, pub, true); status != 0 {
		http.Error(w, msg, status)
		return
	}
	res, roster, err := s.Push.notifyRoster(pushNotify{account: q.AccountID, eventID: q.EventID, badge: q.BadgeHint,
		ttl: time.Duration(*q.TTLSec) * time.Second, host: string(pub), isSealed: true, sealed: envelopes, withheld: q.WithheldDeviceIDs})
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
	json.NewEncoder(w).Encode(struct {
		PushNotifyResult
		pushRoster
	}{res, roster})
}
