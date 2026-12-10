package mobile

import (
	"strings"
	"testing"
)

// A phone keeps a node's relays as its pairing QR spells them (wss://host) while this build's list and a node's relay
// refresh spell them https://host: the same relay must count as one under either spelling, so a saved relay on the
// list still gives the phone its fallbacks, and no relay is raced twice.
func TestFallbackForMatchesSavedRelaysByOrigin(t *testing.T) {
	got := fallbackFor([]string{"https://a.example", "https://b.example"}, nil, []string{"wss://a.example"})
	if len(got) != 1 || got[0] != "https://b.example" {
		t.Fatalf("fallbackFor = %q, want [https://b.example]", got)
	}
}

func TestDialRelaysListsARelayOnceUnderEitherSpelling(t *testing.T) {
	c := NewDirectAddrCache("")
	got := parseLines(c.DialRelays(strings.Repeat("a", 26), "key", "wss://a.example\nhttps://a.example/\nwss://A.example:443"))
	if len(got) != 1 {
		t.Fatalf("DialRelays = %q, want one relay", got)
	}
}

func TestSameRelayComparesOrigins(t *testing.T) {
	for _, c := range []struct {
		a, b string
		same bool
	}{
		{"https://a.example", "wss://a.example/", true},
		{"https://a.example", "wss://A.example:443", true},
		{"https://a.example", "https://b.example", false},
		{"https://a.example", "https://a.example:8443", false},
	} {
		if got := SameRelay(c.a, c.b); got != c.same {
			t.Fatalf("SameRelay(%q, %q) = %v, want %v", c.a, c.b, got, c.same)
		}
	}
}
