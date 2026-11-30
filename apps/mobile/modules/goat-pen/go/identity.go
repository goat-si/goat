package penbridge

import "github.com/goat-si/goat/apps/pen/mobile"

// MakeIdentity restores the phone identity from its Noise private key.
func MakeIdentity(noiseKey []byte) (*mobile.Identity, error) {
	return mobile.IdentityFromNoiseKey(noiseKey)
}

// NewNoiseKey returns the Noise half of a freshly generated Pen identity.
func NewNoiseKey() ([]byte, error) {
	id, err := mobile.NewIdentity()
	if err != nil {
		return nil, err
	}
	return id.Secret()[32:], nil
}
