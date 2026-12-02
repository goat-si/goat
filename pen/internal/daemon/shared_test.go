package daemon

import (
	"slices"
	"testing"

	"github.com/goat-si/goat/apps/pen/internal/relays"
	"github.com/goat-si/goat/apps/pen/internal/state"
)

// The release relay list names the download relay a node falls back to, so a phone never refuses its QR.
func TestTheReleaseRelayListNamesTheDefaultDownloadRelay(t *testing.T) {
	defer func(c string) { state.Channel = c }(state.Channel)
	state.Channel = ""
	if !slices.Contains(relays.List(), DefaultDownloadRelay) {
		t.Fatalf("pen/internal/relays/release.txt lacks %s", DefaultDownloadRelay)
	}
}

func TestInstallAndLoginCommandsQuoteADownloadRelayThatIsNotPlain(t *testing.T) {
	if got := LoginCommand("https://pen-relay.example"); got != "curl -fsSL https://pen-relay.example/install.sh | sh -s -- --login" {
		t.Fatalf("plain relay: %q", got)
	}
	// A hand-edited config.json bypasses goat2-pen relay download's check; the printed command must stay inert.
	got := InstallCommand("https://a$(id)';b", "tok_EN-1")
	want := `curl -fsSL 'https://a$(id)'\'';b/install.sh' | sh -s -- --join tok_EN-1`
	if got != want {
		t.Fatalf("hostile relay:\n got %s\nwant %s", got, want)
	}
}

// PowerShell also ends a single-quoted string at the typographic quotes U+2018 to U+201B, so they are
// doubled like an ASCII quote and the relay stays one inert word.
func TestWindowsInstallCommandDoublesTypographicQuotes(t *testing.T) {
	for _, q := range []string{"\u2018", "\u2019", "\u201a", "\u201b"} {
		got := InstallCommandWindows("https://a"+q+";calc;"+q+"b", "tok")
		want := "& ([scriptblock]::Create((irm 'https://a" + q + q + ";calc;" + q + q + "b/install.ps1'))) --join 'tok'"
		if got != want {
			t.Fatalf("relay with %U:\n got %s\nwant %s", []rune(q)[0], got, want)
		}
	}
}

func TestWindowsInstallAndLoginCommandsKeepTheirValuesInert(t *testing.T) {
	if got := LoginCommandWindows("https://pen-relay.example"); got != "& ([scriptblock]::Create((irm 'https://pen-relay.example/install.ps1'))) --login" {
		t.Fatalf("plain relay: %q", got)
	}
	got := InstallCommandWindows("https://a$(id)';b", "tok_EN-1")
	want := "& ([scriptblock]::Create((irm 'https://a$(id)'';b/install.ps1'))) --join 'tok_EN-1'"
	if got != want {
		t.Fatalf("hostile relay:\n got %s\nwant %s", got, want)
	}
}

// A node's only relay ends up in a version 1 invite, which refuses plain http to a public host, so
// the node must refuse that relay too instead of printing invites no joiner can use.
func TestASingleRelayFollowsTheInviteSchemeRule(t *testing.T) {
	for _, ok := range []string{"https://relay.example", "wss://relay.example", "http://127.0.0.1:8787", "ws://localhost:1"} {
		if err := ValidRelays([]string{ok}); err != nil {
			t.Fatalf("%s: %v", ok, err)
		}
	}
	for _, bad := range []string{"http://relay.example", "ws://203.0.113.7", "ftp://relay.example"} {
		if ValidRelays([]string{bad}) == nil {
			t.Fatalf("%s accepted as the only relay", bad)
		}
	}
}

func TestCheckConfigAllowsZeroRelayAndValidatesConfiguredRelays(t *testing.T) {
	for _, ok := range []state.Config{
		{Name: "a"},
		{Name: "a", Relays: []string{}},
		{Name: "a", Relay: "https://relay.example"},
		{Name: "a", Relays: []string{"https://one.example", "https://two.example"}},
	} {
		if err := CheckConfig(ok); err != nil {
			t.Fatalf("CheckConfig(%+v) = %v, want nil", ok, err)
		}
	}
	for _, bad := range []state.Config{
		{Name: "a", Relay: "http://relay.example"},
		{Name: "a", Relays: []string{"http://relay.example"}},
		{Name: "a", Relays: []string{""}},
		{Name: "a", Relays: []string{"https://dup.example", "https://dup.example"}},
	} {
		if err := CheckConfig(bad); err == nil {
			t.Fatalf("CheckConfig(%+v) = nil, want ConfigError", bad)
		}
	}
}
