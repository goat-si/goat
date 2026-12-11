package mobile

// Offline outbox: the phone side of the offline trust envelope (version 3) shared with the host's
// offline trust store. The host seals downlink envelopes to this phone's static P-256 key (ephemeral
// P-256 ECDH, HKDF-SHA256, AES-256-GCM, host Ed25519 signature); the phone seals approvals for the
// host under an uplink key the host granted it inside a downlink envelope (HKDF-SHA256 per message,
// AES-256-GCM, phone Ed25519 signature). Every envelope binds its header (version, kind, device id,
// host node id, request id, sequence, issue and expiry times, key epoch) into the AEAD associated
// data and the signature.
//
// The outbox holds at most 256 approvals of at most 64 KiB each, each with an expiry, delivered by
// lease and ack. A request is answered once: a second answer for the same request id is refused
// (first reply wins), and the host's arbiter refuses it again if a copy slips through. State is
// exported sealed under a data key (DEK) the app keeps in the Keychain; a missing or wrong DEK is
// ErrSealedKeyLost and nothing is restored. Revoke wipes the queue and keys and leaves only a
// tombstone, after which every call fails closed.

import (
	"bytes"
	"crypto/aes"
	"crypto/cipher"
	"crypto/ecdh"
	"crypto/ed25519"
	"crypto/hkdf"
	"crypto/rand"
	"crypto/sha256"
	"encoding/binary"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"sort"
	"strconv"
	"strings"
	"sync"
	"unicode/utf8"
)

const (
	// OfflineKindMessage is a host-to-phone message.
	OfflineKindMessage = 1
	// OfflineKindUplinkKeyGrant carries epoch(4) | uplink key(32) from the host.
	OfflineKindUplinkKeyGrant = 2
	// OfflineKindApproval is a phone-to-host approval.
	OfflineKindApproval = 3
	// OfflineMaxQueueEntries caps the outbox.
	OfflineMaxQueueEntries = 256
	// OfflineMaxPayload caps one plaintext payload.
	OfflineMaxPayload = 64 << 10
	// OfflineMaxTTLMs is the longest lifetime an envelope may claim (7 days).
	OfflineMaxTTLMs int64 = 7 * 24 * 60 * 60 * 1000

	offlineEnvelopeVersion byte = 3
	offlineMaxIDLen             = 128
	offlineFixedHeaderLen       = 1 + 1 + 8 + 8 + 8 + 4
	offlineUplinkSaltLen        = 32
	offlineUplinkKeyLen         = 32
	offlineAADPrefix            = "goat-offline-trust-v3-aad\x00"
	offlineSigPrefix            = "goat-offline-trust-v3-sig\x00"
	offlineDownlinkInfo         = "goat-offline-trust-v3/downlink"
	offlineUplinkInfo           = "goat-offline-trust-v3/uplink"
	offlineStateAAD             = "goat-offline-outbox-state-v1"
	offlineStateVersion         = 1
	offlineMaxSeenDown          = 4096
)

var (
	// ErrOfflineEnvelopeInvalid is a malformed or out-of-range envelope or argument.
	ErrOfflineEnvelopeInvalid = errors.New("mobile: invalid offline envelope")
	// ErrOfflineUntrusted is a signer other than the pinned one, or a signature that does not verify.
	ErrOfflineUntrusted = errors.New("mobile: untrusted offline envelope signer")
	// ErrOfflineTampered is an envelope that failed authenticated decryption.
	ErrOfflineTampered = errors.New("mobile: offline envelope failed authenticated decryption")
	// ErrOfflineMisaddressed is an envelope for another device or host.
	ErrOfflineMisaddressed = errors.New("mobile: offline envelope addressed to another device or host")
	// ErrOfflineExpired is an expired envelope.
	ErrOfflineExpired = errors.New("mobile: offline envelope expired")
	// ErrOfflineReplay is a downlink sequence this outbox already opened (ack it, do not apply it).
	ErrOfflineReplay = errors.New("mobile: replayed offline envelope")
	// ErrOfflineQueueFull is a full outbox.
	ErrOfflineQueueFull = errors.New("mobile: offline outbox is full")
	// ErrOfflinePayloadTooLarge is a payload over the outbox cap.
	ErrOfflinePayloadTooLarge = errors.New("mobile: offline payload too large")
	// ErrOfflineAlreadyAnswered is a second answer for a request (first reply wins).
	ErrOfflineAlreadyAnswered = errors.New("mobile: offline request already answered")
	// ErrOfflineRevoked is any call after Revoke.
	ErrOfflineRevoked = errors.New("mobile: offline outbox revoked")
	// ErrSealedKeyLost is a missing or wrong data key for the sealed outbox state.
	ErrSealedKeyLost = errors.New("mobile: offline outbox data key lost")
	// ErrOfflineNoUplinkKey is an approval before the host granted an uplink key.
	ErrOfflineNoUplinkKey = errors.New("mobile: no offline uplink key granted")
	// ErrOfflineStaleKey is a key grant at or below the current or invalidated epoch.
	ErrOfflineStaleKey = errors.New("mobile: stale offline key epoch")
	// ErrOfflineUnknownLease is an ack for a lease that no longer holds.
	ErrOfflineUnknownLease = errors.New("mobile: unknown or expired offline lease")
)

type offlineHeader struct {
	kind      byte
	seq       uint64
	issuedMs  uint64
	expiresMs uint64
	epoch     uint32
	deviceID  string
	hostID    string
	requestID string
}

func validOfflineID(id string) bool {
	return id != "" && len(id) <= offlineMaxIDLen && utf8.ValidString(id)
}

func (h offlineHeader) validate() error {
	if h.kind < OfflineKindMessage || h.kind > OfflineKindApproval {
		return fmt.Errorf("%w: unknown kind", ErrOfflineEnvelopeInvalid)
	}
	if !validOfflineID(h.deviceID) || !validOfflineID(h.hostID) || !validOfflineID(h.requestID) {
		return fmt.Errorf("%w: id is empty or too long", ErrOfflineEnvelopeInvalid)
	}
	if h.seq == 0 {
		return fmt.Errorf("%w: sequence starts at 1", ErrOfflineEnvelopeInvalid)
	}
	if h.expiresMs <= h.issuedMs || h.expiresMs-h.issuedMs > uint64(OfflineMaxTTLMs) {
		return fmt.Errorf("%w: expiry outside the allowed window", ErrOfflineEnvelopeInvalid)
	}
	return nil
}

func (h offlineHeader) encode() ([]byte, error) {
	if err := h.validate(); err != nil {
		return nil, err
	}
	out := make([]byte, 0, offlineFixedHeaderLen+6+len(h.deviceID)+len(h.hostID)+len(h.requestID))
	out = append(out, offlineEnvelopeVersion, h.kind)
	out = binary.BigEndian.AppendUint64(out, h.seq)
	out = binary.BigEndian.AppendUint64(out, h.issuedMs)
	out = binary.BigEndian.AppendUint64(out, h.expiresMs)
	out = binary.BigEndian.AppendUint32(out, h.epoch)
	for _, id := range []string{h.deviceID, h.hostID, h.requestID} {
		out = binary.BigEndian.AppendUint16(out, uint16(len(id)))
		out = append(out, id...)
	}
	return out, nil
}

func decodeOfflineHeader(b []byte) (offlineHeader, int, error) {
	var h offlineHeader
	if len(b) < offlineFixedHeaderLen {
		return h, 0, fmt.Errorf("%w: truncated header", ErrOfflineEnvelopeInvalid)
	}
	if b[0] != offlineEnvelopeVersion {
		return h, 0, fmt.Errorf("%w: unsupported version", ErrOfflineEnvelopeInvalid)
	}
	h.kind = b[1]
	h.seq = binary.BigEndian.Uint64(b[2:])
	h.issuedMs = binary.BigEndian.Uint64(b[10:])
	h.expiresMs = binary.BigEndian.Uint64(b[18:])
	h.epoch = binary.BigEndian.Uint32(b[26:])
	at := offlineFixedHeaderLen
	ids := make([]string, 0, 3)
	for range 3 {
		if len(b) < at+2 {
			return h, 0, fmt.Errorf("%w: truncated header", ErrOfflineEnvelopeInvalid)
		}
		n := int(binary.BigEndian.Uint16(b[at:]))
		at += 2
		if n > offlineMaxIDLen || len(b) < at+n {
			return h, 0, fmt.Errorf("%w: truncated or oversized id", ErrOfflineEnvelopeInvalid)
		}
		ids = append(ids, string(b[at:at+n]))
		at += n
	}
	h.deviceID, h.hostID, h.requestID = ids[0], ids[1], ids[2]
	if err := h.validate(); err != nil {
		return h, 0, err
	}
	return h, at, nil
}

func offlineAAD(header, signerPub []byte, extra ...[]byte) []byte {
	aad := make([]byte, 0, len(offlineAADPrefix)+len(header)+len(signerPub)+2*p256UncompressedLen)
	aad = append(aad, offlineAADPrefix...)
	aad = append(aad, header...)
	aad = append(aad, signerPub...)
	for _, e := range extra {
		aad = append(aad, e...)
	}
	return aad
}

func offlineGCM(key []byte) (cipher.AEAD, error) {
	block, err := aes.NewCipher(key)
	if err != nil {
		return nil, err
	}
	return cipher.NewGCM(block)
}

// sealOfflineUplink builds a phone-to-host approval envelope.
func sealOfflineUplink(signer *Identity, uplinkKey []byte, h offlineHeader, plaintext []byte) ([]byte, error) {
	if signer == nil || signer.id == nil || len(signer.id.SignPriv) != ed25519.PrivateKeySize {
		return nil, errors.New("mobile: signer identity is required")
	}
	if h.kind != OfflineKindApproval {
		return nil, fmt.Errorf("%w: not an uplink kind", ErrOfflineEnvelopeInvalid)
	}
	if len(plaintext) > OfflineMaxPayload {
		return nil, ErrOfflinePayloadTooLarge
	}
	hdr, err := h.encode()
	if err != nil {
		return nil, err
	}
	salt := make([]byte, offlineUplinkSaltLen)
	if _, err := rand.Read(salt); err != nil {
		return nil, err
	}
	key, err := hkdf.Key(sha256.New, uplinkKey, salt, offlineUplinkInfo, 32)
	if err != nil {
		return nil, err
	}
	defer zeroBytes(key)
	gcm, err := offlineGCM(key)
	if err != nil {
		return nil, err
	}
	nonce := make([]byte, gcm.NonceSize())
	if _, err := rand.Read(nonce); err != nil {
		return nil, err
	}
	signerPub := []byte(signer.id.SignPub)
	out := make([]byte, 0, len(hdr)+ed25519.PublicKeySize+offlineUplinkSaltLen+len(nonce)+len(plaintext)+sleepGCMTagLen+ed25519.SignatureSize)
	out = append(out, hdr...)
	out = append(out, signerPub...)
	out = append(out, salt...)
	out = append(out, nonce...)
	out = gcm.Seal(out, nonce, plaintext, offlineAAD(hdr, signerPub))
	msg := append([]byte(offlineSigPrefix), out...)
	return append(out, ed25519.Sign(signer.id.SignPriv, msg)...), nil
}

// openOfflineDownlink verifies (host signature first) and decrypts a host-to-phone envelope.
func openOfflineDownlink(recip *ecdh.PrivateKey, hostSignPub, envelope []byte) (offlineHeader, []byte, error) {
	h, at, err := decodeOfflineHeader(envelope)
	if err != nil {
		return h, nil, err
	}
	if h.kind != OfflineKindMessage && h.kind != OfflineKindUplinkKeyGrant {
		return h, nil, fmt.Errorf("%w: not a downlink kind", ErrOfflineEnvelopeInvalid)
	}
	if len(envelope) < at+ed25519.PublicKeySize+p256UncompressedLen+sleepGCMNonceLen+sleepGCMTagLen+ed25519.SignatureSize {
		return h, nil, fmt.Errorf("%w: truncated envelope", ErrOfflineEnvelopeInvalid)
	}
	signerPub := envelope[at : at+ed25519.PublicKeySize]
	if !bytes.Equal(signerPub, hostSignPub) {
		return h, nil, ErrOfflineUntrusted
	}
	recipPub := recip.PublicKey().Bytes()
	body, sig := envelope[:len(envelope)-ed25519.SignatureSize], envelope[len(envelope)-ed25519.SignatureSize:]
	msg := make([]byte, 0, len(offlineSigPrefix)+len(recipPub)+len(body))
	msg = append(msg, offlineSigPrefix...)
	msg = append(msg, recipPub...)
	msg = append(msg, body...)
	if !ed25519.Verify(ed25519.PublicKey(hostSignPub), msg, sig) {
		return h, nil, ErrOfflineUntrusted
	}
	ephPub := body[at+ed25519.PublicKeySize : at+ed25519.PublicKeySize+p256UncompressedLen]
	sealed := body[at+ed25519.PublicKeySize+p256UncompressedLen:]
	eph, err := ecdh.P256().NewPublicKey(ephPub)
	if err != nil {
		return h, nil, fmt.Errorf("%w: bad ephemeral key", ErrOfflineEnvelopeInvalid)
	}
	shared, err := recip.ECDH(eph)
	if err != nil {
		return h, nil, ErrOfflineTampered
	}
	defer zeroBytes(shared)
	salt := append(append([]byte(nil), ephPub...), recipPub...)
	key, err := hkdf.Key(sha256.New, shared, salt, offlineDownlinkInfo, 32)
	if err != nil {
		return h, nil, err
	}
	defer zeroBytes(key)
	gcm, err := offlineGCM(key)
	if err != nil {
		return h, nil, err
	}
	pt, err := gcm.Open(nil, sealed[:sleepGCMNonceLen], sealed[sleepGCMNonceLen:], offlineAAD(body[:at], signerPub, ephPub, recipPub))
	if err != nil {
		return h, nil, ErrOfflineTampered
	}
	if len(pt) > OfflineMaxPayload {
		zeroBytes(pt)
		return h, nil, ErrOfflinePayloadTooLarge
	}
	return h, pt, nil
}

type offlineEntry struct {
	Seq          int64  `json:"seq"`
	Epoch        uint32 `json:"epoch"`
	RequestID    string `json:"requestId"`
	Envelope     []byte `json:"envelope"`
	ExpiresMs    int64  `json:"expiresMs"`
	LeaseToken   string `json:"leaseToken,omitempty"`
	LeaseUntilMs int64  `json:"leaseUntilMs,omitempty"`
}

type offlineState struct {
	V             int              `json:"v"`
	DeviceID      string           `json:"deviceId"`
	HostNodeID    string           `json:"hostNodeId"`
	RecipientPriv []byte           `json:"recipientPriv"`
	HostSignPub   []byte           `json:"hostSignPub"`
	UplinkEpoch   uint32           `json:"uplinkEpoch"`
	UplinkKey     []byte           `json:"uplinkKey,omitempty"`
	NextSeq       int64            `json:"nextSeq"`
	SeenDown      []uint64         `json:"seenDown,omitempty"`
	DownFloor     uint64           `json:"downFloor"`
	Answered      map[string]int64 `json:"answered,omitempty"`
	Entries       []offlineEntry   `json:"entries,omitempty"`
	MaxDepth      int              `json:"maxDepth"`
	MaxPayload    int              `json:"maxPayload"`
}

// OfflineOutbox is the phone's bounded, end-to-end encrypted offline queue for one host.
type OfflineOutbox struct {
	mu        sync.Mutex
	st        offlineState
	recip     *ecdh.PrivateKey
	signer    *Identity
	tombstone string
}

func clampOfflineLimits(maxDepth, maxPayload int) (int, int) {
	if maxDepth <= 0 || maxDepth > OfflineMaxQueueEntries {
		maxDepth = OfflineMaxQueueEntries
	}
	if maxPayload <= 0 || maxPayload > OfflineMaxPayload {
		maxPayload = OfflineMaxPayload
	}
	return maxDepth, maxPayload
}

// NewOfflineOutbox makes an outbox for one paired host. recipientPriv is this phone's 32-byte P-256
// scalar (the host seals downlink envelopes to its public key), hostSignPub the host's pinned
// Ed25519 key, signer this phone's identity (its Ed25519 key signs approvals).
func NewOfflineOutbox(deviceID, hostNodeID string, recipientPriv []byte, signer *Identity, hostSignPub []byte, maxDepth, maxPayload int) (*OfflineOutbox, error) {
	if !validOfflineID(deviceID) || !validOfflineID(hostNodeID) {
		return nil, fmt.Errorf("%w: device or host id", ErrOfflineEnvelopeInvalid)
	}
	if signer == nil || signer.id == nil || len(signer.id.SignPriv) != ed25519.PrivateKeySize {
		return nil, errors.New("mobile: signer identity is required")
	}
	if len(hostSignPub) != ed25519.PublicKeySize {
		return nil, errors.New("mobile: host signing key must be a 32-byte Ed25519 public key")
	}
	priv := append([]byte(nil), recipientPriv...)
	recip, err := ecdh.P256().NewPrivateKey(priv)
	if err != nil {
		zeroBytes(priv)
		return nil, fmt.Errorf("mobile: invalid P-256 private key: %w", err)
	}
	depth, payload := clampOfflineLimits(maxDepth, maxPayload)
	return &OfflineOutbox{
		st: offlineState{
			V: offlineStateVersion, DeviceID: deviceID, HostNodeID: hostNodeID, RecipientPriv: priv,
			HostSignPub: append([]byte(nil), hostSignPub...), NextSeq: 1, Answered: map[string]int64{},
			MaxDepth: depth, MaxPayload: payload,
		},
		recip:  recip,
		signer: signer,
	}, nil
}

func (o *OfflineOutbox) activeLocked() error {
	if o.tombstone != "" {
		return ErrOfflineRevoked
	}
	return nil
}

// RecipientPublicKey is the 65-byte P-256 key the host seals downlink envelopes to (nil once revoked).
func (o *OfflineOutbox) RecipientPublicKey() []byte {
	o.mu.Lock()
	defer o.mu.Unlock()
	if o.activeLocked() != nil {
		return nil
	}
	return o.recip.PublicKey().Bytes()
}

// UplinkEpoch is the epoch of the uplink key the host granted (0 before a grant).
func (o *OfflineOutbox) UplinkEpoch() int64 {
	o.mu.Lock()
	defer o.mu.Unlock()
	return int64(o.st.UplinkEpoch)
}

// OfflineDownlink is one opened host-to-phone envelope.
type OfflineDownlink struct {
	kind      int
	requestID string
	seq       int64
	payload   []byte
}

// Kind is OfflineKindMessage or OfflineKindUplinkKeyGrant.
func (d *OfflineDownlink) Kind() int { return d.kind }

// RequestID names what the envelope answers.
func (d *OfflineDownlink) RequestID() string { return d.requestID }

// Sequence is the host's sequence for this device.
func (d *OfflineDownlink) Sequence() int64 { return d.seq }

// Payload is a copy of the message payload (nil for a key grant, which the outbox keeps).
func (d *OfflineDownlink) Payload() []byte { return append([]byte(nil), d.payload...) }

func (o *OfflineOutbox) seenDownLocked(seq uint64) bool {
	if seq <= o.st.DownFloor {
		return true
	}
	i := sort.Search(len(o.st.SeenDown), func(i int) bool { return o.st.SeenDown[i] >= seq })
	return i < len(o.st.SeenDown) && o.st.SeenDown[i] == seq
}

func (o *OfflineOutbox) recordDownLocked(seq uint64) {
	i := sort.Search(len(o.st.SeenDown), func(i int) bool { return o.st.SeenDown[i] >= seq })
	o.st.SeenDown = append(o.st.SeenDown, 0)
	copy(o.st.SeenDown[i+1:], o.st.SeenDown[i:])
	o.st.SeenDown[i] = seq
	for len(o.st.SeenDown) > offlineMaxSeenDown {
		// anything at or below a forgotten sequence counts as seen
		o.st.DownFloor = o.st.SeenDown[0]
		o.st.SeenDown = o.st.SeenDown[1:]
	}
}

// OpenDownlink verifies and decrypts a host-to-phone envelope. A key grant installs the uplink key
// (newer epochs only) and counts as applied at once. A message counts as applied only after
// CommitDownlink: until then the host's redelivery opens again, so a message whose processing failed
// is never lost. A sequence already applied is ErrOfflineReplay: ack it, do not apply it again.
// Order for a message: apply it idempotently, persist the result, CommitDownlink, ExportSealedState,
// then ack the host.
func (o *OfflineOutbox) OpenDownlink(envelope []byte, nowMs int64) (*OfflineDownlink, error) {
	o.mu.Lock()
	defer o.mu.Unlock()
	if err := o.activeLocked(); err != nil {
		return nil, err
	}
	h, pt, err := openOfflineDownlink(o.recip, o.st.HostSignPub, envelope)
	if err != nil {
		return nil, err
	}
	if h.deviceID != o.st.DeviceID || h.hostID != o.st.HostNodeID {
		zeroBytes(pt)
		return nil, ErrOfflineMisaddressed
	}
	if nowMs < 0 || h.expiresMs <= uint64(nowMs) {
		zeroBytes(pt)
		return nil, ErrOfflineExpired
	}
	if o.seenDownLocked(h.seq) {
		zeroBytes(pt)
		return nil, ErrOfflineReplay
	}
	d := &OfflineDownlink{kind: int(h.kind), requestID: h.requestID, seq: int64(h.seq)}
	if h.kind == OfflineKindUplinkKeyGrant {
		defer zeroBytes(pt)
		if len(pt) != 4+offlineUplinkKeyLen || binary.BigEndian.Uint32(pt) != h.epoch {
			return nil, fmt.Errorf("%w: bad key grant", ErrOfflineEnvelopeInvalid)
		}
		if h.epoch <= o.st.UplinkEpoch {
			return nil, ErrOfflineStaleKey
		}
		zeroBytes(o.st.UplinkKey)
		o.st.UplinkKey = append([]byte(nil), pt[4:]...)
		o.st.UplinkEpoch = h.epoch
		// approvals sealed under the old key would be refused by the host: drop them
		o.st.Entries = slicesDeleteFunc(o.st.Entries, func(e offlineEntry) bool { return e.Epoch != h.epoch })
		o.recordDownLocked(h.seq)
	} else {
		d.payload = pt
	}
	return d, nil
}

// CommitDownlink records a message sequence as applied (after the caller applied and persisted it);
// later deliveries of it are ErrOfflineReplay. Committing twice is a no-op.
func (o *OfflineOutbox) CommitDownlink(seq int64) error {
	o.mu.Lock()
	defer o.mu.Unlock()
	if err := o.activeLocked(); err != nil {
		return err
	}
	if seq <= 0 {
		return fmt.Errorf("%w: sequence", ErrOfflineEnvelopeInvalid)
	}
	if !o.seenDownLocked(uint64(seq)) {
		o.recordDownLocked(uint64(seq))
	}
	return nil
}

func slicesDeleteFunc(s []offlineEntry, del func(offlineEntry) bool) []offlineEntry {
	out := s[:0]
	for _, e := range s {
		if !del(e) {
			out = append(out, e)
		}
	}
	return out
}

func (o *OfflineOutbox) purgeLocked(nowMs int64) int {
	before := len(o.st.Entries)
	o.st.Entries = slicesDeleteFunc(o.st.Entries, func(e offlineEntry) bool { return e.ExpiresMs <= nowMs })
	for id, at := range o.st.Answered {
		if at+OfflineMaxTTLMs <= nowMs {
			delete(o.st.Answered, id)
		}
	}
	return before - len(o.st.Entries)
}

// EnqueueApproval seals an approval for the host and queues it; returns its sequence. The first
// answer for a request wins: a second one is ErrOfflineAlreadyAnswered.
func (o *OfflineOutbox) EnqueueApproval(requestID string, payload []byte, ttlMs, nowMs int64) (int64, error) {
	o.mu.Lock()
	defer o.mu.Unlock()
	if err := o.activeLocked(); err != nil {
		return 0, err
	}
	if !validOfflineID(requestID) || ttlMs <= 0 || ttlMs > OfflineMaxTTLMs || nowMs < 0 {
		return 0, fmt.Errorf("%w: request id, ttl or time", ErrOfflineEnvelopeInvalid)
	}
	if len(payload) > o.st.MaxPayload {
		return 0, ErrOfflinePayloadTooLarge
	}
	if len(o.st.UplinkKey) != offlineUplinkKeyLen {
		return 0, ErrOfflineNoUplinkKey
	}
	o.purgeLocked(nowMs)
	if _, done := o.st.Answered[requestID]; done {
		return 0, ErrOfflineAlreadyAnswered
	}
	if len(o.st.Entries) >= o.st.MaxDepth {
		return 0, ErrOfflineQueueFull
	}
	seq := o.st.NextSeq
	env, err := sealOfflineUplink(o.signer, o.st.UplinkKey, offlineHeader{
		kind: OfflineKindApproval, seq: uint64(seq), issuedMs: uint64(nowMs), expiresMs: uint64(nowMs + ttlMs),
		epoch: o.st.UplinkEpoch, deviceID: o.st.DeviceID, hostID: o.st.HostNodeID, requestID: requestID,
	}, payload)
	if err != nil {
		return 0, err
	}
	o.st.NextSeq++
	o.st.Answered[requestID] = nowMs
	o.st.Entries = append(o.st.Entries, offlineEntry{Seq: seq, Epoch: o.st.UplinkEpoch, RequestID: requestID, Envelope: env, ExpiresMs: nowMs + ttlMs})
	return seq, nil
}

// OfflineLease is a set of queued approvals handed out under one token.
type OfflineLease struct {
	token   string
	entries []offlineEntry
}

// Token names the lease for Ack and Release.
func (l *OfflineLease) Token() string { return l.token }

// Count is the number of leased approvals.
func (l *OfflineLease) Count() int { return len(l.entries) }

// Sequence of the approval at index (0 when out of range).
func (l *OfflineLease) Sequence(i int) int64 {
	if i < 0 || i >= len(l.entries) {
		return 0
	}
	return l.entries[i].Seq
}

// RequestID of the approval at index.
func (l *OfflineLease) RequestID(i int) string {
	if i < 0 || i >= len(l.entries) {
		return ""
	}
	return l.entries[i].RequestID
}

// Envelope is a copy of the sealed approval at index.
func (l *OfflineLease) Envelope(i int) []byte {
	if i < 0 || i >= len(l.entries) {
		return nil
	}
	return append([]byte(nil), l.entries[i].Envelope...)
}

// Lease hands out up to max unexpired approvals that are not leased (or whose lease ran out).
func (o *OfflineOutbox) Lease(max int, leaseMs, nowMs int64) (*OfflineLease, error) {
	o.mu.Lock()
	defer o.mu.Unlock()
	if err := o.activeLocked(); err != nil {
		return nil, err
	}
	if leaseMs <= 0 {
		leaseMs = 1
	}
	o.purgeLocked(nowMs)
	tok := make([]byte, 16)
	if _, err := rand.Read(tok); err != nil {
		return nil, err
	}
	l := &OfflineLease{token: hex.EncodeToString(tok)}
	for i := range o.st.Entries {
		if len(l.entries) >= max {
			break
		}
		e := &o.st.Entries[i]
		if e.LeaseToken != "" && e.LeaseUntilMs > nowMs {
			continue
		}
		e.LeaseToken, e.LeaseUntilMs = l.token, nowMs+leaseMs
		l.entries = append(l.entries, *e)
	}
	return l, nil
}

// Ack removes leased approvals (comma-separated sequences) while the lease holds.
func (o *OfflineOutbox) Ack(token, seqCSV string, nowMs int64) (int, error) {
	o.mu.Lock()
	defer o.mu.Unlock()
	if err := o.activeLocked(); err != nil {
		return 0, err
	}
	want := map[int64]bool{}
	for _, part := range strings.Split(seqCSV, ",") {
		if part = strings.TrimSpace(part); part == "" {
			continue
		}
		n, err := strconv.ParseInt(part, 10, 64)
		if err != nil {
			return 0, fmt.Errorf("%w: bad sequence %q", ErrOfflineEnvelopeInvalid, part)
		}
		want[n] = true
	}
	before := len(o.st.Entries)
	o.st.Entries = slicesDeleteFunc(o.st.Entries, func(e offlineEntry) bool {
		return want[e.Seq] && e.LeaseToken == token && e.LeaseUntilMs > nowMs
	})
	n := before - len(o.st.Entries)
	if n == 0 && len(want) > 0 {
		return 0, ErrOfflineUnknownLease
	}
	return n, nil
}

// Release returns a lease's approvals to the queue at once.
func (o *OfflineOutbox) Release(token string) int {
	o.mu.Lock()
	defer o.mu.Unlock()
	n := 0
	for i := range o.st.Entries {
		if e := &o.st.Entries[i]; e.LeaseToken == token && token != "" {
			e.LeaseToken, e.LeaseUntilMs = "", 0
			n++
		}
	}
	return n
}

// Purge drops expired approvals; returns how many.
func (o *OfflineOutbox) Purge(nowMs int64) int {
	o.mu.Lock()
	defer o.mu.Unlock()
	return o.purgeLocked(nowMs)
}

// PendingCount is the number of queued approvals (0 once revoked).
func (o *OfflineOutbox) PendingCount() int {
	o.mu.Lock()
	defer o.mu.Unlock()
	return len(o.st.Entries)
}

type offlineTombstone struct {
	Reason string `json:"reason"`
	AtMs   int64  `json:"atMs"`
}

// Revoke fails the outbox closed (the host refused this phone, e.g. WebSocket close 4401, or the data
// key was lost): it zeroes every key, drops every queued approval and returns the tombstone JSON the
// app persists outside the sealed state. Every later call returns ErrOfflineRevoked.
func (o *OfflineOutbox) Revoke(reason string, nowMs int64) string {
	o.mu.Lock()
	defer o.mu.Unlock()
	if o.tombstone != "" {
		return o.tombstone
	}
	if reason == "" {
		reason = "revoked"
	}
	zeroBytes(o.st.RecipientPriv)
	zeroBytes(o.st.UplinkKey)
	for i := range o.st.Entries {
		zeroBytes(o.st.Entries[i].Envelope)
	}
	o.st = offlineState{V: offlineStateVersion, DeviceID: o.st.DeviceID, HostNodeID: o.st.HostNodeID}
	o.recip = nil
	b, err := json.Marshal(offlineTombstone{Reason: reason, AtMs: nowMs})
	if err != nil {
		b = []byte(`{"reason":"revoked"}`)
	}
	o.tombstone = string(b)
	return o.tombstone
}

// Tombstone is the JSON Revoke wrote ("" while active).
func (o *OfflineOutbox) Tombstone() string {
	o.mu.Lock()
	defer o.mu.Unlock()
	return o.tombstone
}

// ExportSealedState seals the whole outbox (keys, queue, replay and answer records) under the
// 32-byte data key: nonce(12) | AES-256-GCM ciphertext.
func (o *OfflineOutbox) ExportSealedState(dek []byte) ([]byte, error) {
	o.mu.Lock()
	defer o.mu.Unlock()
	if err := o.activeLocked(); err != nil {
		return nil, err
	}
	if len(dek) != 32 {
		return nil, ErrSealedKeyLost
	}
	plain, err := json.Marshal(&o.st)
	if err != nil {
		return nil, err
	}
	defer zeroBytes(plain)
	gcm, err := offlineGCM(dek)
	if err != nil {
		return nil, err
	}
	nonce := make([]byte, gcm.NonceSize())
	if _, err := rand.Read(nonce); err != nil {
		return nil, err
	}
	return gcm.Seal(nonce, nonce, plain, []byte(offlineStateAAD)), nil
}

// RestoreOfflineOutbox opens what ExportSealedState made. A missing or wrong data key is
// ErrSealedKeyLost: nothing is restored and the caller wipes the sealed state and writes a tombstone.
func RestoreOfflineOutbox(sealed, dek []byte, signer *Identity) (*OfflineOutbox, error) {
	if len(dek) != 32 {
		return nil, ErrSealedKeyLost
	}
	gcm, err := offlineGCM(dek)
	if err != nil {
		return nil, ErrSealedKeyLost
	}
	if len(sealed) < gcm.NonceSize()+gcm.Overhead() {
		return nil, ErrSealedKeyLost
	}
	plain, err := gcm.Open(nil, sealed[:gcm.NonceSize()], sealed[gcm.NonceSize():], []byte(offlineStateAAD))
	if err != nil {
		return nil, ErrSealedKeyLost
	}
	defer zeroBytes(plain)
	var st offlineState
	if err := json.Unmarshal(plain, &st); err != nil || st.V != offlineStateVersion {
		return nil, fmt.Errorf("%w: sealed state", ErrOfflineEnvelopeInvalid)
	}
	o, err := NewOfflineOutbox(st.DeviceID, st.HostNodeID, st.RecipientPriv, signer, st.HostSignPub, st.MaxDepth, st.MaxPayload)
	zeroBytes(st.RecipientPriv)
	if err != nil {
		return nil, err
	}
	o.st.UplinkEpoch, o.st.UplinkKey, o.st.NextSeq = st.UplinkEpoch, st.UplinkKey, st.NextSeq
	o.st.SeenDown, o.st.DownFloor, o.st.Entries = st.SeenDown, st.DownFloor, st.Entries
	if st.Answered != nil {
		o.st.Answered = st.Answered
	}
	if len(o.st.Entries) > o.st.MaxDepth {
		return nil, fmt.Errorf("%w: sealed state over the queue cap", ErrOfflineEnvelopeInvalid)
	}
	return o, nil
}
