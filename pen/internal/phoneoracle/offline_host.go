package phoneoracle

// The host side of the offline trust envelope (version 3), for cross-language tests only: it mirrors
// crates/goat2-host-mesh offline_trust::envelope::seal_downlink and open_uplink so Go can seal what the phone opens
// and open what the phone seals, with the same header codec, key derivation, associated data and signature rule as
// the phone side in offline.go.

import (
	"bytes"
	"crypto/ecdh"
	"crypto/ed25519"
	"crypto/hkdf"
	"crypto/rand"
	"crypto/sha256"
	"fmt"
)

// SealOfflineDownlink seals a host-to-phone envelope signed by host for the phone whose static P-256 public key
// (65 bytes, uncompressed) is recipientPub.
func SealOfflineDownlink(host ed25519.PrivateKey, recipientPub []byte, h OfflineHeader, plaintext []byte) ([]byte, error) {
	if len(host) != ed25519.PrivateKeySize {
		return nil, fmt.Errorf("%w: host signing key is required", ErrOfflineEnvelopeInvalid)
	}
	if h.Kind != OfflineKindMessage && h.Kind != OfflineKindUplinkKeyGrant {
		return nil, fmt.Errorf("%w: not a downlink kind", ErrOfflineEnvelopeInvalid)
	}
	if len(plaintext) > OfflineMaxPayload {
		return nil, ErrOfflinePayloadTooLarge
	}
	hdr, err := h.Encode()
	if err != nil {
		return nil, err
	}
	recip, err := ecdh.P256().NewPublicKey(recipientPub)
	if err != nil {
		return nil, fmt.Errorf("%w: recipient key is not an uncompressed P-256 key", ErrOfflineEnvelopeInvalid)
	}
	eph, err := ecdh.P256().GenerateKey(rand.Reader)
	if err != nil {
		return nil, err
	}
	shared, err := eph.ECDH(recip)
	if err != nil {
		return nil, err
	}
	defer zero(shared)
	ephPub := eph.PublicKey().Bytes()
	key, err := hkdf.Key(sha256.New, shared, append(append([]byte(nil), ephPub...), recipientPub...), offlineDownlinkInfo, 32)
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
	signerPub := []byte(host.Public().(ed25519.PublicKey))
	out := make([]byte, 0, len(hdr)+ed25519.PublicKeySize+P256PublicKeyLen+len(nonce)+len(plaintext)+sleepGCMTagLen+ed25519.SignatureSize)
	out = append(out, hdr...)
	out = append(out, signerPub...)
	out = append(out, ephPub...)
	out = append(out, nonce...)
	out = gcm.Seal(out, nonce, plaintext, offlineAAD(hdr, signerPub, ephPub, recipientPub))
	msg := make([]byte, 0, len(OfflineSigPrefix)+len(recipientPub)+len(out))
	msg = append(msg, OfflineSigPrefix...)
	msg = append(msg, recipientPub...)
	msg = append(msg, out...)
	return append(out, ed25519.Sign(host, msg)...), nil
}

// OpenOfflineUplink verifies (the phone's signature first) and decrypts a phone-to-host approval sealed under
// uplinkKey by the phone whose Ed25519 public key is phoneSignPub.
func OpenOfflineUplink(phoneSignPub, uplinkKey, envelope []byte) (OfflineHeader, []byte, error) {
	h, at, err := DecodeOfflineHeader(envelope)
	if err != nil {
		return h, nil, err
	}
	if h.Kind != OfflineKindApproval {
		return h, nil, fmt.Errorf("%w: not an uplink kind", ErrOfflineEnvelopeInvalid)
	}
	if len(envelope) < at+ed25519.PublicKeySize+offlineUplinkSaltLen+sleepGCMNonceLen+sleepGCMTagLen+ed25519.SignatureSize {
		return h, nil, fmt.Errorf("%w: truncated envelope", ErrOfflineEnvelopeInvalid)
	}
	signerPub := envelope[at : at+ed25519.PublicKeySize]
	if len(phoneSignPub) != ed25519.PublicKeySize || !bytes.Equal(signerPub, phoneSignPub) {
		return h, nil, ErrOfflineUntrusted
	}
	body, sig := envelope[:len(envelope)-ed25519.SignatureSize], envelope[len(envelope)-ed25519.SignatureSize:]
	if !ed25519.Verify(ed25519.PublicKey(phoneSignPub), append([]byte(OfflineSigPrefix), body...), sig) {
		return h, nil, ErrOfflineUntrusted
	}
	if len(uplinkKey) != OfflineUplinkKeyLen {
		return h, nil, fmt.Errorf("%w: uplink key is not %d bytes", ErrOfflineEnvelopeInvalid, OfflineUplinkKeyLen)
	}
	salt := body[at+ed25519.PublicKeySize : at+ed25519.PublicKeySize+offlineUplinkSaltLen]
	sealed := body[at+ed25519.PublicKeySize+offlineUplinkSaltLen:]
	key, err := hkdf.Key(sha256.New, uplinkKey, salt, offlineUplinkInfo, 32)
	if err != nil {
		return h, nil, err
	}
	defer zero(key)
	gcm, err := OfflineGCM(key)
	if err != nil {
		return h, nil, err
	}
	pt, err := gcm.Open(nil, sealed[:sleepGCMNonceLen], sealed[sleepGCMNonceLen:], offlineAAD(body[:at], signerPub))
	if err != nil {
		return h, nil, ErrOfflineTampered
	}
	if len(pt) > OfflineMaxPayload {
		zero(pt)
		return h, nil, ErrOfflinePayloadTooLarge
	}
	return h, pt, nil
}
