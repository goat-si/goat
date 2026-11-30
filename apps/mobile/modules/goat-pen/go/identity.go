package penbridge

import "github.com/goat-si/goat/apps/pen/mobile"

// MakeIdentity creates an identity when secret is empty, or restores it otherwise.
// Keep key format changes at this boundary when Pen exposes Noise-key identities.
func MakeIdentity(secret []byte) (*mobile.Identity, error) {
	if len(secret) == 0 {
		return mobile.NewIdentity()
	}
	return mobile.IdentityFromSecret(secret)
}
