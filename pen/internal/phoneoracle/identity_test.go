package phoneoracle

import (
	"encoding/hex"
	"encoding/json"
	"os"
	"testing"

	"github.com/goat-si/goat/apps/pen/internal/ident"
)

// The phone identity derived from a Noise key matches conformance vector 05, which the Rust transport checks too.
func TestThePhoneIdentityFromANoiseKeyMatchesVector05(t *testing.T) {
	raw, err := os.ReadFile("../../conformance-vectors/05-identity-login.json")
	if err != nil {
		t.Fatal(err)
	}
	var v struct {
		Phone struct {
			NoisePrivHex string `json:"noisePrivHex"`
			SignSeedHex  string `json:"signSeedHex"`
			SignPubB64   string `json:"signPubB64"`
			NoisePubB64  string `json:"noisePubB64"`
			NodeID       string `json:"nodeId"`
			Fingerprint  string `json:"fingerprint"`
		} `json:"phoneFromNoiseKey"`
	}
	if err := json.Unmarshal(raw, &v); err != nil || v.Phone.NoisePrivHex == "" {
		t.Fatalf("05-identity-login.json: %v", err)
	}
	priv, err := hex.DecodeString(v.Phone.NoisePrivHex)
	if err != nil {
		t.Fatal(err)
	}
	id, err := IdentityFromNoiseKey(priv)
	if err != nil {
		t.Fatal(err)
	}
	got := [5]string{hex.EncodeToString(id.SignPriv.Seed()), ident.B64.EncodeToString(id.SignPub),
		ident.B64.EncodeToString(id.NoisePub), id.NodeID(), ident.Fingerprint(id.NoisePub)}
	want := [5]string{v.Phone.SignSeedHex, v.Phone.SignPubB64, v.Phone.NoisePubB64, v.Phone.NodeID, v.Phone.Fingerprint}
	if got != want {
		t.Fatalf("phone identity %v, want %v", got, want)
	}
	if _, err := IdentityFromNoiseKey(priv[:31]); err == nil {
		t.Fatal("a 31-byte Noise key was accepted")
	}
}
