package login_test

import (
	"crypto/ed25519"
	"encoding/json"
	"os"
	"strings"
	"testing"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/login"
)

// pen/protocol/vectors/fleet-reset.json was written by a program of its own from the contract's text; the Rust client
// reads it too.
func TestFleetResetMessageMatchesTheVector(t *testing.T) {
	raw, err := os.ReadFile("../../protocol/vectors/fleet-reset.json")
	if err != nil {
		t.Fatal(err)
	}
	var v struct {
		Seed, AssertionBody, AccountID string
		TS                             uint64
		Cases                          []struct{ OldMeshID, NewMeshID, Message, Proof string }
	}
	if err := json.Unmarshal(raw, &v); err != nil || len(v.Cases) != 2 {
		t.Fatalf("%d cases, %v", len(v.Cases), err)
	}
	seed, _ := ident.B64.DecodeString(v.Seed)
	body, _ := ident.B64.DecodeString(v.AssertionBody)
	for _, c := range v.Cases {
		m := login.FleetResetMessage(body, v.AccountID, c.OldMeshID, c.NewMeshID, v.TS)
		if got := ident.B64.EncodeToString(m); got != c.Message {
			t.Errorf("old mesh %q: message %s, want %s", c.OldMeshID, got, c.Message)
		}
		if got := ident.B64.EncodeToString(ed25519.Sign(ed25519.NewKeyFromSeed(seed), m)); got != c.Proof {
			t.Errorf("old mesh %q: proof %s, want %s", c.OldMeshID, got, c.Proof)
		}
	}
}

func TestCapabilitiesOfAnyShapeNeverEndASignIn(t *testing.T) {
	for in, want := range map[string]bool{
		`{}`: false, `{"capabilities":null}`: false, `{"capabilities":[]}`: false, `{"capabilities":"x"}`: false,
		`{"capabilities":{"fleetReset":"true"}}`: false, `{"capabilities":{"fleetReset":1}}`: false, `{"capabilities":{"fleetReset":false}}`: false,
		`{"capabilities":{"fleetReset":true,"recoveryCodes":true}}`: true,
	} {
		var tok login.Token
		if err := json.Unmarshal([]byte(in), &tok); err != nil || tok.Capabilities.FleetReset != want {
			t.Errorf("%s: %v, %v", in, tok.Capabilities, err)
		}
	}
	if b, _ := json.Marshal(login.Token{}); strings.Contains(string(b), "capabilities") {
		t.Errorf("an empty token names capabilities: %s", b)
	}
}
