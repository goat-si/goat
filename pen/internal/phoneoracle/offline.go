package phoneoracle

// The phone side of the offline trust envelope (version 3) shared with the host's offline trust store
// (crates/goat2-host-mesh offline_trust/envelope.rs). The host seals downlink envelopes to the phone's static P-256
// key (ephemeral P-256 ECDH, HKDF-SHA256, AES-256-GCM, host Ed25519 signature over the phone's key and the body); the
// phone seals approvals for the host under an uplink key the host granted it (HKDF-SHA256 per message with a random
// salt, AES-256-GCM, phone Ed25519 signature). Every envelope binds its header (version, kind, sequence, issue and
// expiry times, key epoch, device id, host node id, request id) into the AEAD associated data and the signature.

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
	"errors"
	"fmt"
	"unicode/utf8"

	"github.com/goat-si/goat/apps/pen/internal/ident"
)

const (
	// OfflineKindMessage is a host-to-phone message.
	OfflineKindMessage = 1
	// OfflineKindUplinkKeyGrant carries epoch(4) | uplink key(32) from the host.
	OfflineKindUplinkKeyGrant = 2
	// OfflineKindApproval is a phone-to-host approval.
	OfflineKindApproval = 3
	// OfflineMaxPayload caps one plaintext payload.
	OfflineMaxPayload = 64 << 10
	// OfflineMaxTTLMs is the longest lifetime an envelope may claim (7 days).
	OfflineMaxTTLMs int64 = 7 * 24 * 60 * 60 * 1000
	// OfflineUplinkKeyLen is the length of the uplink key a grant carries.
	OfflineUplinkKeyLen = 32
	// OfflineSigPrefix starts every message an offline envelope signature covers.
	OfflineSigPrefix = "goat-offline-trust-v3-sig\x00"

	offlineEnvelopeVersion byte = 3
	offlineMaxIDLen             = 128
	offlineFixedHeaderLen       = 1 + 1 + 8 + 8 + 8 + 4
	offlineUplinkSaltLen        = 32
	offlineAADPrefix            = "goat-offline-trust-v3-aad\x00"
	offlineDownlinkInfo         = "goat-offline-trust-v3/downlink"
	offlineUplinkInfo           = "goat-offline-trust-v3/uplink"
)

var (
	// ErrOfflineEnvelopeInvalid is a malformed or out-of-range envelope or argument.
	ErrOfflineEnvelopeInvalid = errors.New("mobile: invalid offline envelope")
	// ErrOfflineUntrusted is a signer other than the pinned one, or a signature that does not verify.
	ErrOfflineUntrusted = errors.New("mobile: untrusted offline envelope signer")
	// ErrOfflineTampered is an envelope that failed authenticated decryption.
	ErrOfflineTampered = errors.New("mobile: offline envelope failed authenticated decryption")
	// ErrOfflinePayloadTooLarge is a payload over the cap.
	ErrOfflinePayloadTooLarge = errors.New("mobile: offline payload too large")
)

// OfflineHeader is the bound header of an offline envelope.
type OfflineHeader struct {
	Kind      byte
	Seq       uint64
	IssuedMs  uint64
	ExpiresMs uint64
	Epoch     uint32
	DeviceID  string
	HostID    string
	RequestID string
}

// ValidOfflineID reports an id a header may carry: non-empty valid UTF-8 of at most 128 bytes.
func ValidOfflineID(id string) bool {
	return id != "" && len(id) <= offlineMaxIDLen && utf8.ValidString(id)
}

// Validate checks the header's kind, ids, sequence and expiry window.
func (h OfflineHeader) Validate() error {
	if h.Kind < OfflineKindMessage || h.Kind > OfflineKindApproval {
		return fmt.Errorf("%w: unknown kind", ErrOfflineEnvelopeInvalid)
	}
	if !ValidOfflineID(h.DeviceID) || !ValidOfflineID(h.HostID) || !ValidOfflineID(h.RequestID) {
		return fmt.Errorf("%w: id is empty or too long", ErrOfflineEnvelopeInvalid)
	}
	if h.Seq == 0 {
		return fmt.Errorf("%w: sequence starts at 1", ErrOfflineEnvelopeInvalid)
	}
	if h.ExpiresMs <= h.IssuedMs || h.ExpiresMs-h.IssuedMs > uint64(OfflineMaxTTLMs) {
		return fmt.Errorf("%w: expiry outside the allowed window", ErrOfflineEnvelopeInvalid)
	}
	return nil
}

// Encode is the header's wire form: version | kind | seq | issued | expires | epoch | three u16-length ids.
func (h OfflineHeader) Encode() ([]byte, error) {
	if err := h.Validate(); err != nil {
		return nil, err
	}
	out := make([]byte, 0, offlineFixedHeaderLen+6+len(h.DeviceID)+len(h.HostID)+len(h.RequestID))
	out = append(out, offlineEnvelopeVersion, h.Kind)
	out = binary.BigEndian.AppendUint64(out, h.Seq)
	out = binary.BigEndian.AppendUint64(out, h.IssuedMs)
	out = binary.BigEndian.AppendUint64(out, h.ExpiresMs)
	out = binary.BigEndian.AppendUint32(out, h.Epoch)
	for _, id := range []string{h.DeviceID, h.HostID, h.RequestID} {
		out = binary.BigEndian.AppendUint16(out, uint16(len(id)))
		out = append(out, id...)
	}
	return out, nil
}

// DecodeOfflineHeader reads and validates the header at the start of b and returns it with its length.
func DecodeOfflineHeader(b []byte) (OfflineHeader, int, error) {
	var h OfflineHeader
	if len(b) < offlineFixedHeaderLen {
		return h, 0, fmt.Errorf("%w: truncated header", ErrOfflineEnvelopeInvalid)
	}
	if b[0] != offlineEnvelopeVersion {
		return h, 0, fmt.Errorf("%w: unsupported version", ErrOfflineEnvelopeInvalid)
	}
	h.Kind = b[1]
	h.Seq = binary.BigEndian.Uint64(b[2:])
	h.IssuedMs = binary.BigEndian.Uint64(b[10:])
	h.ExpiresMs = binary.BigEndian.Uint64(b[18:])
	h.Epoch = binary.BigEndian.Uint32(b[26:])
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
	h.DeviceID, h.HostID, h.RequestID = ids[0], ids[1], ids[2]
	if err := h.Validate(); err != nil {
		return h, 0, err
	}
	return h, at, nil
}

func offlineAAD(header, signerPub []byte, extra ...[]byte) []byte {
	aad := make([]byte, 0, len(offlineAADPrefix)+len(header)+len(signerPub)+2*P256PublicKeyLen)
	aad = append(aad, offlineAADPrefix...)
	aad = append(aad, header...)
	aad = append(aad, signerPub...)
	for _, e := range extra {
		aad = append(aad, e...)
	}
	return aad
}

// OfflineGCM is AES-256-GCM under key.
func OfflineGCM(key []byte) (cipher.AEAD, error) {
	block, err := aes.NewCipher(key)
	if err != nil {
		return nil, err
	}
	return cipher.NewGCM(block)
}

// SealOfflineUplink builds a phone-to-host approval envelope signed by signer under the granted uplinkKey.
func SealOfflineUplink(signer *ident.Identity, uplinkKey []byte, h OfflineHeader, plaintext []byte) ([]byte, error) {
	if signer == nil || len(signer.SignPriv) != ed25519.PrivateKeySize {
		return nil, errors.New("mobile: signer identity is required")
	}
	if h.Kind != OfflineKindApproval {
		return nil, fmt.Errorf("%w: not an uplink kind", ErrOfflineEnvelopeInvalid)
	}
	if len(plaintext) > OfflineMaxPayload {
		return nil, ErrOfflinePayloadTooLarge
	}
	hdr, err := h.Encode()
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
	defer zero(key)
	gcm, err := OfflineGCM(key)
	if err != nil {
		return nil, err
	}
	nonce := make([]byte, gcm.NonceSize())
	if _, err := rand.Read(nonce); err != nil {
		return nil, err
	}
	signerPub := []byte(signer.SignPub)
	out := make([]byte, 0, len(hdr)+ed25519.PublicKeySize+offlineUplinkSaltLen+len(nonce)+len(plaintext)+sleepGCMTagLen+ed25519.SignatureSize)
	out = append(out, hdr...)
	out = append(out, signerPub...)
	out = append(out, salt...)
	out = append(out, nonce...)
	out = gcm.Seal(out, nonce, plaintext, offlineAAD(hdr, signerPub))
	msg := append([]byte(OfflineSigPrefix), out...)
	return append(out, ed25519.Sign(signer.SignPriv, msg)...), nil
}

// OpenOfflineDownlink verifies (host signature first) and decrypts a host-to-phone envelope for recip.
func OpenOfflineDownlink(recip *ecdh.PrivateKey, hostSignPub, envelope []byte) (OfflineHeader, []byte, error) {
	h, at, err := DecodeOfflineHeader(envelope)
	if err != nil {
		return h, nil, err
	}
	if h.Kind != OfflineKindMessage && h.Kind != OfflineKindUplinkKeyGrant {
		return h, nil, fmt.Errorf("%w: not a downlink kind", ErrOfflineEnvelopeInvalid)
	}
	if len(envelope) < at+ed25519.PublicKeySize+P256PublicKeyLen+sleepGCMNonceLen+sleepGCMTagLen+ed25519.SignatureSize {
		return h, nil, fmt.Errorf("%w: truncated envelope", ErrOfflineEnvelopeInvalid)
	}
	signerPub := envelope[at : at+ed25519.PublicKeySize]
	if !bytes.Equal(signerPub, hostSignPub) {
		return h, nil, ErrOfflineUntrusted
	}
	recipPub := recip.PublicKey().Bytes()
	body, sig := envelope[:len(envelope)-ed25519.SignatureSize], envelope[len(envelope)-ed25519.SignatureSize:]
	msg := make([]byte, 0, len(OfflineSigPrefix)+len(recipPub)+len(body))
	msg = append(msg, OfflineSigPrefix...)
	msg = append(msg, recipPub...)
	msg = append(msg, body...)
	if !ed25519.Verify(ed25519.PublicKey(hostSignPub), msg, sig) {
		return h, nil, ErrOfflineUntrusted
	}
	ephPub := body[at+ed25519.PublicKeySize : at+ed25519.PublicKeySize+P256PublicKeyLen]
	sealed := body[at+ed25519.PublicKeySize+P256PublicKeyLen:]
	eph, err := ecdh.P256().NewPublicKey(ephPub)
	if err != nil {
		return h, nil, fmt.Errorf("%w: bad ephemeral key", ErrOfflineEnvelopeInvalid)
	}
	shared, err := recip.ECDH(eph)
	if err != nil {
		return h, nil, ErrOfflineTampered
	}
	defer zero(shared)
	salt := append(append([]byte(nil), ephPub...), recipPub...)
	key, err := hkdf.Key(sha256.New, shared, salt, offlineDownlinkInfo, 32)
	if err != nil {
		return h, nil, err
	}
	defer zero(key)
	gcm, err := OfflineGCM(key)
	if err != nil {
		return h, nil, err
	}
	pt, err := gcm.Open(nil, sealed[:sleepGCMNonceLen], sealed[sleepGCMNonceLen:], offlineAAD(body[:at], signerPub, ephPub, recipPub))
	if err != nil {
		return h, nil, ErrOfflineTampered
	}
	if len(pt) > OfflineMaxPayload {
		zero(pt)
		return h, nil, ErrOfflinePayloadTooLarge
	}
	return h, pt, nil
}
