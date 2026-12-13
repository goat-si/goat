package session

// Hybrid post-quantum key exchange for Pen sessions (contract "Hybrid key exchange", v1.14).
//
// An initiator offers "pq":"mlkem768" in message 1's payload; a responder that supports it answers message 2 with
// {"v":1,"pq":<base64url ML-KEM-768 encapsulation key>}; the initiator encapsulates and, in Confirm, sends the
// ciphertext as classical record 0 and the key confirmation as hybrid record 0. Both directions then run on keys that
// depend on both the X25519 handshake (Noise's split keys) and the ML-KEM-768 shared secret. A peer that does not
// offer or does not answer keeps the classical handshake byte for byte.

import (
	"bytes"
	"crypto/hkdf"
	"crypto/mlkem"
	"crypto/sha256"
	"errors"
	"fmt"
	"io"
	"strings"
	"sync/atomic"

	"github.com/flynn/noise"
	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/state"
)

// PQMode is the hybrid key exchange policy: the two phases of its rollout (prefer, then require) and a rollback.
type PQMode int32

const (
	// PQPrefer (phase 1, the default) offers and accepts the hybrid exchange and falls back to the classical one with
	// a peer that does not answer or offer.
	PQPrefer PQMode = iota
	// PQRequire (phase 2) offers and accepts the hybrid exchange and refuses every classical session (4400).
	PQRequire
	// PQOff never offers and ignores offers: the classical handshake byte for byte.
	PQOff
)

func (m PQMode) String() string {
	switch m {
	case PQRequire:
		return "require"
	case PQOff:
		return "off"
	}
	return "prefer"
}

// pqKEM is the only hybrid offer value so far.
const pqKEM = "mlkem768"

var pqMode atomic.Int32

// SetPQMode sets the process-wide policy and returns the previous one.
func SetPQMode(m PQMode) PQMode { return PQMode(pqMode.Swap(int32(m))) }

// CurrentPQMode is the process-wide policy.
func CurrentPQMode() PQMode { return PQMode(pqMode.Load()) }

// ParsePQMode reads a GOAT2_PEN_PQ value: empty, "prefer" or "on" is prefer, "require" is require, "off" is off. Any
// other value is read as require with an error that names it, so a typo never weakens the policy silently.
func ParsePQMode(v string) (PQMode, error) {
	switch strings.ToLower(strings.TrimSpace(v)) {
	case "", "prefer", "on":
		return PQPrefer, nil
	case "require":
		return PQRequire, nil
	case "off":
		return PQOff, nil
	}
	return PQRequire, fmt.Errorf("%s=%q is not off, prefer or require; using require (classical sessions are refused)", state.Env("PQ"), v)
}

// ConfigurePQ sets the process-wide policy from a GOAT2_PEN_PQ value and returns ParsePQMode's error, if any.
func ConfigurePQ(v string) error {
	m, err := ParsePQMode(v)
	SetPQMode(m)
	return err
}

// ErrPQRequired marks a session refused because this side requires the hybrid exchange and the peer answered
// classically. The sentinel text is PQ_REQUIRED. The close is 4400 (wire.CodeCrypto), never 4401: a phone reads
// 4401 as this key is no longer listed and drops the peer. On the initiator the error also wraps ErrBadMessage2,
// because an attacker able to forge the node's X25519 key could have written that answer, so a race across paths
// goes on.
var ErrPQRequired = errors.New("PQ_REQUIRED")

// pqAcceptLine is message 2's payload when the responder accepts the offer.
type pqAcceptLine struct {
	V  int    `json:"v"`
	PQ string `json:"pq,omitempty"`
	// Rekey echoes the initiator offer of 65536. Omitted when the offer was absent, so a legacy
	// initiator still reads the pq accept line byte for byte.
	Rekey int `json:"rekey,omitempty"`
}

// kemSource makes the ML-KEM-768 key pair (responder) and encapsulates (initiator); tests and vectors fix both.
// encapsulate hands its shared key to the handshake, which zeroes it: return a slice nobody else holds.
type kemSource struct {
	generate    func() (*mlkem.DecapsulationKey768, error)
	encapsulate func(*mlkem.EncapsulationKey768) (sharedKey, ciphertext []byte, err error)
}

var systemKEM = kemSource{
	generate: mlkem.GenerateKey768,
	encapsulate: func(ek *mlkem.EncapsulationKey768) ([]byte, []byte, error) {
		ss, ct := ek.Encapsulate()
		return ss, ct, nil
	},
}

// hsOpts are one handshake's inputs beyond the protocol's: the policy, the ephemeral randomness and the KEM.
type hsOpts struct {
	pq  PQMode
	rng io.Reader
	kem kemSource
	// offerRekey adds "rekey":65536 to message 1 when it fits. The zero value leaves a legacy payload,
	// so the golden vectors stay byte for byte. defaultOpts turns it on for live sessions.
	offerRekey bool
}

func defaultOpts() hsOpts {
	return hsOpts{pq: CurrentPQMode(), kem: systemKEM, offerRekey: true}
}

// pqAccept reads an accepting message 2 payload: exactly {"v":1,"pq":<base64url of a valid 1184-byte key>} LF.
func pqAccept(p2 []byte) (*mlkem.EncapsulationKey768, bool) {
	var line pqAcceptLine
	if decodeLine(p2, &line) != nil || line.V != 1 {
		return nil, false
	}
	if again, err := EncodePayload(line); err != nil || !bytes.Equal(again, p2) {
		return nil, false
	}
	raw, err := ident.B64.DecodeString(line.PQ)
	if err != nil || len(raw) != mlkem.EncapsulationKeySize768 {
		return nil, false
	}
	ek, err := mlkem.NewEncapsulationKey768(raw)
	if err != nil {
		return nil, false
	}
	return ek, true
}

// hybridKeys derives the hybrid transport keys: HKDF-SHA256(ikm = ss || k_i2r || k_r2i, salt = h,
// info = P + "/1 pq mlkem768" || ct, L = 64), the first 32 bytes for the initiator's direction. It wipes its own
// copies of the Noise keys, the HKDF input and the HKDF output before returning; ss stays the caller's.
func hybridKeys(ss []byte, i2r, r2i *noise.CipherState, h, ct []byte) (send, recv [32]byte, err error) {
	ki, kr := i2r.UnsafeKey(), r2i.UnsafeKey()
	ikm := make([]byte, 0, len(ss)+64)
	ikm = append(append(append(ikm, ss...), ki[:]...), kr[:]...)
	clear(ki[:])
	clear(kr[:])
	okm, err := hkdf.Key(sha256.New, ikm, h, state.Proto()+"/1 pq "+pqKEM+string(ct), 64)
	clear(ikm)
	if err != nil {
		return send, recv, err
	}
	copy(send[:], okm[:32])
	copy(recv[:], okm[32:])
	clear(okm)
	return send, recv, nil
}

// hybridCiphers returns the initiator-to-responder and responder-to-initiator hybrid ciphers, both at nonce 0. It
// consumes the ML-KEM shared secret: the passed slice is zeroed on every return. Copies the runtime makes are out of
// reach (Go cannot wipe them).
func hybridCiphers(ss []byte, i2r, r2i *noise.CipherState, h, ct []byte) (*noise.CipherState, *noise.CipherState, error) {
	defer clear(ss)
	a, b, err := hybridKeys(ss, i2r, r2i, h, ct)
	if err != nil {
		return nil, nil, err
	}
	// UnsafeNewCipherState copies the key, so the local arrays can go.
	send, recv := noise.UnsafeNewCipherState(suite, a, 0), noise.UnsafeNewCipherState(suite, b, 0)
	clear(a[:])
	clear(b[:])
	return send, recv, nil
}
