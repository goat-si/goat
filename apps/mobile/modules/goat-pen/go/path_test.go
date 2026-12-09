package penbridge

import "testing"

// The app reads "direct" or "relay" for a socket's winning path, never a relay URL (it names the account's relay).
func TestSocketPathNamesTheWinningPathKind(t *testing.T) {
	for raw, want := range map[string]string{
		"direct":                      "direct",
		"wss://158-180-76-7.sslip.io": "relay",
		"https://relay.example/":      "relay",
		"":                            "",
	} {
		if got := pathKind(raw); got != want {
			t.Errorf("pathKind(%q) = %q, want %q", raw, got, want)
		}
	}
	s := &Socket{}
	if s.Path() != "" {
		t.Fatalf("a socket before open reports %q", s.Path())
	}
	s.setPath("wss://relay.example")
	if s.Path() != "relay" {
		t.Fatalf("Path() = %q", s.Path())
	}
}

// The bridge passes the phone's network checks to pen/mobile (gomobile binds package functions only from this package).
func TestBridgeExposesTheNetworkChecks(t *testing.T) {
	_ = LocalTailnet()
	ForgetRelayWinners()
	ForgetNodeRelayWinner("aaaaaaaaaaaaaaaaaaaaaaaaaa")
}
