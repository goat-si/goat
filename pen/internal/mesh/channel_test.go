package mesh

import (
	"strings"
	"testing"

	"github.com/goat-si/goat/apps/pen/internal/state"
)

// Review of e3ba01cca05, finding 1: a node never takes the other channel's invite.
func TestAnInviteOfOneChannelIsRefusedByTheOther(t *testing.T) {
	old := state.Channel
	t.Cleanup(func() { state.Channel = old })
	id := detID(7)
	tok := Token{SignPub: id.SignPub, NoisePub: id.NoisePub, Secret: make([]byte, 32), Relays: []string{"https://relay.example"}}

	state.Channel = "dev"
	dev := tok.String()
	if !strings.HasPrefix(dev, "goat2devpen1_") {
		t.Fatalf("Dev token %q", dev)
	}
	state.Channel = ""
	release := tok.String()
	if _, err := ParseToken(dev); err == nil {
		t.Fatal("a release node accepted a Dev invite")
	}
	if _, err := ParseToken(release); err != nil {
		t.Fatal(err)
	}
	state.Channel = "dev"
	if _, err := ParseToken(release); err == nil {
		t.Fatal("a Dev node accepted a release invite")
	}
	if _, err := ParseToken(dev); err != nil {
		t.Fatal(err)
	}
}

// Review of 82498b729b2, finding 1: whatever path brings them together (account login, a copied record,
// sync), a Dev node accepts no card or record the release node signed, and the other way round.
func TestCardsAndRecordsOfOneChannelFailVerificationInTheOther(t *testing.T) {
	old := state.Channel
	t.Cleanup(func() { state.Channel = old })
	id := detID(9)
	for _, pair := range [][2]string{{"", "dev"}, {"dev", ""}} {
		state.Channel = pair[0]
		_, rec := newMesh(t, id)
		card := rec.B.Card
		if err := card.Verify(); err != nil {
			t.Fatalf("channel %q: own card: %v", pair[0], err)
		}
		if err := rec.Verify(); err != nil {
			t.Fatalf("channel %q: own record: %v", pair[0], err)
		}
		state.Channel = pair[1]
		if card.Verify() == nil || rec.Verify() == nil {
			t.Fatalf("channel %q accepted a card or record signed by channel %q", pair[1], pair[0])
		}
	}
}
