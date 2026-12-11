package relays

import (
	"regexp"
	"strings"
	"testing"

	"github.com/goat-si/goat/apps/pen/internal/state"
)

// GOAT 1's normalizeRelayOrigin (packages/pen-protocol/src/client/pairing.ts @ 916b5ccc1b2) and its QR length bound.
var (
	origin = regexp.MustCompile(`^https://([^/?#@:]+)(:443)?/?$`)
	host   = regexp.MustCompile(`^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?(?:\.[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?)*$`)
)

// Every listed relay passes the phone's pairing QR rules, so a host never offers one the phone refuses.
func TestEveryListedRelayIsOneAPairingQRAccepts(t *testing.T) {
	for name, text := range map[string]string{"release.txt": release, "dev.txt": dev} {
		list := Parse(text)
		if len(list) == 0 {
			t.Fatalf("%s lists no relay", name)
		}
		seen := map[string]bool{}
		for _, u := range list {
			m := origin.FindStringSubmatch(u)
			if m == nil || !host.MatchString(m[1]) || len(u) > 64 {
				t.Fatalf("%s: %q is not https on 443 with no path, a lowercase host, at most 64 bytes", name, u)
			}
			if seen[m[1]] {
				t.Fatalf("%s names %s twice", name, m[1])
			}
			seen[m[1]] = true
		}
	}
}

func TestParseSkipsCommentsAndBlankLines(t *testing.T) {
	got := Parse("# head\n\n https://a.example  # trailing\nhttps://b.example\n")
	if len(got) != 2 || got[0] != "https://a.example" || got[1] != "https://b.example" {
		t.Fatalf("parsed %q", got)
	}
}

func TestListIsTheBuildsChannelsFile(t *testing.T) {
	defer func(c string) { state.Channel = c }(state.Channel)
	state.Channel = ""
	if got := List(); len(got) == 0 || got[0] != Parse(release)[0] {
		t.Fatalf("release List %q", got)
	}
	state.Channel = "dev"
	if got := List(); len(got) == 0 || got[0] != Parse(dev)[0] {
		t.Fatalf("dev List %q", got)
	}
}

func TestOracleRelayIsAllowlistedInReleaseAndDev(t *testing.T) {
	const oracle = "https://158-180-76-7.sslip.io"
	for name, text := range map[string]string{"release.txt": release, "dev.txt": dev} {
		found := false
		for _, u := range Parse(text) {
			if u == oracle {
				found = true
				break
			}
		}
		if !found {
			t.Fatalf("%s missing Oracle relay %s", name, oracle)
		}
	}
}

// A host's relay refresh (contract "Relay refresh", v1.11) and the phone reading it keep only listed relays, once
// each, spelled as the list spells them, so a phone compares them with its pairing QR's relays as plain text.
func TestAllowedKeepsListedRelaysInTheListsSpelling(t *testing.T) {
	listed := List()[0]
	host := strings.TrimPrefix(listed, "https://")
	got := Allowed([]string{"wss://" + host, listed + "/", "https://unlisted.example", listed + "/path", "wss://" + host + ":8443", "not a url"})
	if len(got) != 1 || got[0] != listed {
		t.Fatalf("Allowed = %q, want [%q]", got, listed)
	}
	if got := Allowed(nil); len(got) != 0 {
		t.Fatalf("Allowed(nil) = %q", got)
	}
}

// A node started with this build's default relays (goat2-pen up --default-relays: startconfig sets the list as is)
// takes the first as its primary, which races first and gets the head start: the dedicated relay, about 0.1 s away,
// ahead of the workers.dev relays, which are kept as backups for nodes and phones already on them.
func TestTheDedicatedRelayIsTheDefaultPrimaryInReleaseAndDev(t *testing.T) {
	const dedicated = "https://158-180-76-7.sslip.io"
	for name, text := range map[string]string{"release.txt": release, "dev.txt": dev} {
		list := Parse(text)
		if len(list) < 2 || list[0] != dedicated {
			t.Fatalf("%s starts with %q, want the dedicated relay %s first with the workers.dev relays after it", name, list, dedicated)
		}
	}
}
