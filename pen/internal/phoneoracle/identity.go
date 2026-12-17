package phoneoracle

import (
	"crypto/rand"
	"crypto/sha256"
	"errors"

	"github.com/goat-si/goat/apps/pen/internal/ident"
)

// SigningSeedDomain prefixes the Noise private key in the SHA-256 that derives a phone's Ed25519 signing seed
// (conformance vector 05 "phoneFromNoiseKey"; Rust goat2-mobile-transport pen/identity.rs).
const SigningSeedDomain = "goat2-pen mobile signing seed v1\x00"

// NewIdentity makes a fresh phone key pair.
func NewIdentity() (*ident.Identity, error) { return ident.Generate(rand.Reader) }

// IdentityFromNoiseKey builds a phone identity from a 32-byte X25519 private key alone. A phone is known to a node
// only by its Noise key, so the signing half is derived from it and the same key always gives the same identity.
func IdentityFromNoiseKey(noisePriv []byte) (*ident.Identity, error) {
	if len(noisePriv) != 32 {
		return nil, errors.New("mobile: a Noise private key is 32 bytes")
	}
	h := sha256.New()
	h.Write([]byte(SigningSeedDomain))
	h.Write(noisePriv)
	return ident.FromSeeds(h.Sum(nil), noisePriv)
}
