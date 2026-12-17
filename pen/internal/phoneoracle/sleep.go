package phoneoracle

// The sleep ingress envelope a phone buffers while asleep: ephemeral P-256 ECDH to the phone's P-256 key,
// HKDF-SHA256, AES-256-GCM. Version 1 is unsigned; version 2 adds the sender's Ed25519 key and a signature over the
// recipient key, the sender key, the ephemeral key, the nonce and the ciphertext.

import (
	"crypto/aes"
	"crypto/cipher"
	"crypto/ecdh"
	"crypto/ed25519"
	"crypto/hkdf"
	"crypto/rand"
	"crypto/sha256"
	"errors"
	"fmt"

	"github.com/goat-si/goat/apps/pen/internal/ident"
)

const (
	// SleepEnvelopeVersion is the unsigned envelope.
	SleepEnvelopeVersion byte = 1
	// SleepEnvelopeVersionSigned is the sender-signed envelope.
	SleepEnvelopeVersionSigned byte = 2
	// SleepHardPayloadCap is the absolute upper bound on one envelope's plaintext.
	SleepHardPayloadCap = 64 << 10
	// P256PublicKeyLen is an uncompressed P-256 public key.
	P256PublicKeyLen = 65
	// SleepEnvelopeOverhead is a version 1 envelope's bytes besides the ciphertext's plaintext.
	SleepEnvelopeOverhead = 1 + P256PublicKeyLen + sleepGCMNonceLen + sleepGCMTagLen
	// SleepSignedOverhead is a version 2 envelope's bytes besides the ciphertext's plaintext.
	SleepSignedOverhead = 1 + ed25519.PublicKeySize + ed25519.SignatureSize + P256PublicKeyLen + sleepGCMNonceLen + sleepGCMTagLen

	sleepGCMNonceLen      = 12
	sleepGCMTagLen        = 16
	sleepIngressHKDFInfo  = "pen-sleep-ingress-p256-v1"
	sleepIngressSigPrefix = "pen-sleep-ingress-sig-v2\x00"
)

var (
	// ErrSleepEnvelopeInvalid is a malformed, oversized or tampered envelope.
	ErrSleepEnvelopeInvalid = errors.New("mobile: invalid sleep ingress envelope")
	// ErrSleepEnvelopeUntrusted is an unsigned envelope where a signed one is required, or a sender key that is
	// not trusted or whose signature does not verify.
	ErrSleepEnvelopeUntrusted = errors.New("mobile: untrusted sleep ingress sender")
)

func sleepAEADKey(shared, ephPub, recipientPub []byte) ([]byte, error) {
	salt := make([]byte, 0, len(ephPub)+len(recipientPub))
	salt = append(salt, ephPub...)
	salt = append(salt, recipientPub...)
	return hkdf.Key(sha256.New, shared, salt, sleepIngressHKDFInfo, 32)
}

func sleepEnvelopeAAD(ephPub, recipientPub []byte) []byte {
	aad := make([]byte, 0, 1+len(ephPub)+len(recipientPub))
	aad = append(aad, SleepEnvelopeVersion)
	aad = append(aad, ephPub...)
	return append(aad, recipientPub...)
}

func sleepSignedEnvelopeAAD(senderPub, ephPub, recipientPub []byte) []byte {
	aad := make([]byte, 0, 1+len(senderPub)+len(ephPub)+len(recipientPub))
	aad = append(aad, SleepEnvelopeVersionSigned)
	aad = append(aad, senderPub...)
	aad = append(aad, ephPub...)
	aad = append(aad, recipientPub...)
	return aad
}

func sleepSignedMessage(recipientPub, senderPub, ephPub, nonce, ct []byte) []byte {
	m := make([]byte, 0, len(sleepIngressSigPrefix)+len(recipientPub)+1+len(senderPub)+len(ephPub)+len(nonce)+len(ct))
	m = append(m, sleepIngressSigPrefix...)
	m = append(m, recipientPub...)
	m = append(m, SleepEnvelopeVersionSigned)
	m = append(m, senderPub...)
	m = append(m, ephPub...)
	m = append(m, nonce...)
	return append(m, ct...)
}

// sealSleep encrypts plaintext for recipientPub and returns the ephemeral key, nonce and ciphertext under aad(ephPub,
// recipientPub).
func sealSleep(recipientPub, plaintext []byte, aad func(ephPub, recPub []byte) []byte) (ephPub, recPub, nonce, ct []byte, err error) {
	if len(plaintext) > SleepHardPayloadCap {
		return nil, nil, nil, nil, fmt.Errorf("%w: plaintext exceeds %d bytes", ErrSleepEnvelopeInvalid, SleepHardPayloadCap)
	}
	recKey, err := ecdh.P256().NewPublicKey(recipientPub)
	if err != nil {
		return nil, nil, nil, nil, fmt.Errorf("%w: bad recipient P-256 key", ErrSleepEnvelopeInvalid)
	}
	ephPriv, err := ecdh.P256().GenerateKey(rand.Reader)
	if err != nil {
		return nil, nil, nil, nil, err
	}
	ephPrivBytes := ephPriv.Bytes()
	defer zero(ephPrivBytes)
	shared, err := ephPriv.ECDH(recKey)
	if err != nil {
		return nil, nil, nil, nil, err
	}
	defer zero(shared)
	ephPub, recPub = ephPriv.PublicKey().Bytes(), recKey.Bytes()
	aesKey, err := sleepAEADKey(shared, ephPub, recPub)
	if err != nil {
		return nil, nil, nil, nil, err
	}
	defer zero(aesKey)
	block, err := aes.NewCipher(aesKey)
	if err != nil {
		return nil, nil, nil, nil, err
	}
	gcm, err := cipher.NewGCM(block)
	if err != nil {
		return nil, nil, nil, nil, err
	}
	nonce = make([]byte, gcm.NonceSize())
	if _, err := rand.Read(nonce); err != nil {
		return nil, nil, nil, nil, err
	}
	return ephPub, recPub, nonce, gcm.Seal(nil, nonce, plaintext, aad(ephPub, recPub)), nil
}

// SealSleepEnvelope encrypts plaintext for recipientPub (65-byte uncompressed P-256 public key) as a version 1
// (unsigned) envelope: version | ephemeral key | nonce | ciphertext.
func SealSleepEnvelope(recipientPub, plaintext []byte) ([]byte, error) {
	ephPub, _, nonce, ct, err := sealSleep(recipientPub, plaintext, sleepEnvelopeAAD)
	if err != nil {
		return nil, err
	}
	out := make([]byte, 0, SleepEnvelopeOverhead+len(plaintext))
	out = append(out, SleepEnvelopeVersion)
	out = append(out, ephPub...)
	out = append(out, nonce...)
	return append(out, ct...), nil
}

// SealSleepEnvelopeSigned encrypts plaintext for recipientPub and signs it with sender's Ed25519 key as a version 2
// envelope: version | sender key | signature | ephemeral key | nonce | ciphertext.
func SealSleepEnvelopeSigned(recipientPub []byte, sender *ident.Identity, plaintext []byte) ([]byte, error) {
	if sender == nil || len(sender.SignPriv) != ed25519.PrivateKeySize || len(sender.SignPub) != ed25519.PublicKeySize {
		return nil, errors.New("mobile: sender identity is required")
	}
	aad := func(ephPub, recPub []byte) []byte { return sleepSignedEnvelopeAAD(sender.SignPub, ephPub, recPub) }
	ephPub, recPub, nonce, ct, err := sealSleep(recipientPub, plaintext, aad)
	if err != nil {
		return nil, err
	}
	sig := ed25519.Sign(sender.SignPriv, sleepSignedMessage(recPub, sender.SignPub, ephPub, nonce, ct))
	out := make([]byte, 0, SleepSignedOverhead+len(plaintext))
	out = append(out, SleepEnvelopeVersionSigned)
	out = append(out, sender.SignPub...)
	out = append(out, sig...)
	out = append(out, ephPub...)
	out = append(out, nonce...)
	return append(out, ct...), nil
}

// SleepEnvelope is a parsed sleep ingress envelope; its slices alias the envelope.
type SleepEnvelope struct {
	Version   byte
	SenderPub []byte // version 2 only
	Sig       []byte // version 2 only
	EphPub    []byte
	Nonce     []byte
	CT        []byte
}

// ParseSleepEnvelope splits envelope by its version and checks its length for plaintexts up to maxPayload. It checks
// no signature (VerifySender) and decrypts nothing (Open).
func ParseSleepEnvelope(envelope []byte, maxPayload int) (SleepEnvelope, error) {
	if len(envelope) == 0 {
		return SleepEnvelope{}, fmt.Errorf("%w: empty envelope", ErrSleepEnvelopeInvalid)
	}
	switch envelope[0] {
	case SleepEnvelopeVersion:
		if len(envelope) < SleepEnvelopeOverhead || len(envelope) > SleepEnvelopeOverhead+maxPayload {
			return SleepEnvelope{}, fmt.Errorf("%w: envelope length %d out of bounds", ErrSleepEnvelopeInvalid, len(envelope))
		}
		return SleepEnvelope{
			Version: SleepEnvelopeVersion,
			EphPub:  envelope[1 : 1+P256PublicKeyLen],
			Nonce:   envelope[1+P256PublicKeyLen : 1+P256PublicKeyLen+sleepGCMNonceLen],
			CT:      envelope[1+P256PublicKeyLen+sleepGCMNonceLen:],
		}, nil
	case SleepEnvelopeVersionSigned:
		if len(envelope) < SleepSignedOverhead || len(envelope) > SleepSignedOverhead+maxPayload {
			return SleepEnvelope{}, fmt.Errorf("%w: signed envelope length %d out of bounds", ErrSleepEnvelopeInvalid, len(envelope))
		}
		e := SleepEnvelope{Version: SleepEnvelopeVersionSigned}
		off := 1
		e.SenderPub = envelope[off : off+ed25519.PublicKeySize]
		off += ed25519.PublicKeySize
		e.Sig = envelope[off : off+ed25519.SignatureSize]
		off += ed25519.SignatureSize
		e.EphPub = envelope[off : off+P256PublicKeyLen]
		off += P256PublicKeyLen
		e.Nonce = envelope[off : off+sleepGCMNonceLen]
		off += sleepGCMNonceLen
		e.CT = envelope[off:]
		return e, nil
	default:
		return SleepEnvelope{}, fmt.Errorf("%w: unsupported version %d", ErrSleepEnvelopeInvalid, envelope[0])
	}
}

// VerifySender reports whether a version 2 envelope's signature verifies for recipientPub under its sender key.
func (e SleepEnvelope) VerifySender(recipientPub []byte) bool {
	return e.Version == SleepEnvelopeVersionSigned &&
		ed25519.Verify(ed25519.PublicKey(e.SenderPub), sleepSignedMessage(recipientPub, e.SenderPub, e.EphPub, e.Nonce, e.CT), e.Sig)
}

// Open decrypts the envelope for recip and refuses a plaintext over maxPayload. A version 2 envelope's sender key is
// bound by the associated data; its signature is VerifySender's to check.
func (e SleepEnvelope) Open(recip *ecdh.PrivateKey, maxPayload int) ([]byte, error) {
	ephPub, err := ecdh.P256().NewPublicKey(e.EphPub)
	if err != nil {
		return nil, fmt.Errorf("%w: invalid ephemeral key", ErrSleepEnvelopeInvalid)
	}
	shared, err := recip.ECDH(ephPub)
	if err != nil {
		return nil, fmt.Errorf("%w: ecdh failed", ErrSleepEnvelopeInvalid)
	}
	defer zero(shared)
	recipPub := recip.PublicKey().Bytes()
	aesKey, err := sleepAEADKey(shared, e.EphPub, recipPub)
	if err != nil {
		return nil, err
	}
	defer zero(aesKey)
	block, err := aes.NewCipher(aesKey)
	if err != nil {
		return nil, err
	}
	gcm, err := cipher.NewGCM(block)
	if err != nil {
		return nil, err
	}
	aad := sleepEnvelopeAAD(e.EphPub, recipPub)
	if e.Version == SleepEnvelopeVersionSigned {
		aad = sleepSignedEnvelopeAAD(e.SenderPub, e.EphPub, recipPub)
	}
	pt, err := gcm.Open(nil, e.Nonce, e.CT, aad)
	if err != nil {
		return nil, fmt.Errorf("%w: authentication failed", ErrSleepEnvelopeInvalid)
	}
	if len(pt) > maxPayload {
		zero(pt)
		return nil, fmt.Errorf("%w: plaintext exceeds payload cap", ErrSleepEnvelopeInvalid)
	}
	return pt, nil
}
