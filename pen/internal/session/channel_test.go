package session

import (
	"bytes"
	"testing"

	"github.com/goat-si/goat/apps/pen/internal/state"
)

// Review of 82498b729b2, finding 1: release and Dev handshakes bind different prologues and derive
// different invite ids and join keys, so no Noise session completes across channels.
func TestReleaseAndDevSessionsBindDifferentProloguesAndKeys(t *testing.T) {
	old := state.Channel
	t.Cleanup(func() { state.Channel = old })
	secret := bytes.Repeat([]byte{7}, 32)
	psk := func() []byte {
		k, err := JoinPSK(secret, "n", make([]byte, 32))
		if err != nil {
			t.Fatal(err)
		}
		return k
	}
	state.Channel = ""
	p, id, k := Prologue("n", 1), InviteID(secret), psk()
	if !bytes.HasPrefix(p, []byte("goat2-pen/1n")) {
		t.Fatalf("release prologue %q", p)
	}
	state.Channel = "dev"
	if q := Prologue("n", 1); !bytes.HasPrefix(q, []byte("goat2-dev-pen/1n")) || bytes.Equal(p, q) {
		t.Fatalf("Dev prologue %q", q)
	}
	if InviteID(secret) == id || bytes.Equal(psk(), k) {
		t.Fatal("Dev derives the release invite id or join key")
	}
}
