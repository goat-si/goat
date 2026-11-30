package penbridge

import "testing"

func TestNoiseKeyIdentityRoundTrip(t *testing.T) {
	key, err := NewNoiseKey()
	if err != nil {
		t.Fatal(err)
	}
	if len(key) != 32 {
		t.Fatalf("key length: %d", len(key))
	}
	first, err := MakeIdentity(key)
	if err != nil {
		t.Fatal(err)
	}
	second, err := MakeIdentity(key)
	if err != nil {
		t.Fatal(err)
	}
	if first.NoisePub() != second.NoisePub() {
		t.Fatal("restored key changed its public key")
	}
	if _, err := MakeIdentity(key[:31]); err == nil {
		t.Fatal("accepted a short key")
	}
}
