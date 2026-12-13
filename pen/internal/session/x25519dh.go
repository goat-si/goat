package session

import (
	"errors"
	"io"

	"github.com/flynn/noise"
	"github.com/goat-si/goat/apps/pen/internal/ident"
)

// x25519DH is Noise DH25519 plus the public-key and all-zero output checks.
// DHName stays "25519" so the handshake hash does not change for a valid key.
type x25519DH struct{}

func (x25519DH) GenerateKeypair(rng io.Reader) (noise.DHKey, error) {
	return noise.DH25519.GenerateKeypair(rng)
}

func (x25519DH) DH(privkey, pubkey []byte) ([]byte, error) {
	if !ident.ValidX25519Public(pubkey) {
		return nil, errors.New("x25519: rejected public key")
	}
	out, err := noise.DH25519.DH(privkey, pubkey)
	if err != nil {
		return nil, err
	}
	if ident.SharedSecretAllZero(out) {
		return nil, errors.New("x25519: all-zero shared secret")
	}
	return out, nil
}

func (x25519DH) DHLen() int     { return noise.DH25519.DHLen() }
func (x25519DH) DHName() string { return noise.DH25519.DHName() }
