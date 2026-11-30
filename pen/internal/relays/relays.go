// Package relays is the checked-in list of Pen 2 relays a client may dial, one per channel (lane M-A's pairing QR
// check, after GOAT 1's compiledRelays in packages/pen-protocol/src/client/pairing.ts:145 @ 916b5ccc1b2, which no v1
// app ever filled in). release.txt is the release build's list and dev.txt GOAT 2 (Dev)'s: a phone refuses a pairing
// QR that names any other relay, and a host's invite builder names only relays from its own channel's list. Each file
// holds one URL per line (# starts a comment); every URL is https on port 443 with no path, at most 64 bytes, the
// rule a pairing QR enforces (pairing.ts normalizeRelayOrigin). Other programs read the files themselves (the Rust
// host with include_str!); Go code calls List.
package relays

import (
	_ "embed"
	"strings"

	"github.com/goat-si/goat/apps/pen/internal/state"
)

//go:embed release.txt
var release string

//go:embed dev.txt
var dev string

// List is this build's channel's relays, in file order.
func List() []string {
	if state.Channel == "dev" {
		return Parse(dev)
	}
	return Parse(release)
}

// Parse reads a relay list file: one URL per line, blank lines and # comments skipped.
func Parse(text string) []string {
	var out []string
	for _, line := range strings.Split(text, "\n") {
		if i := strings.IndexByte(line, '#'); i >= 0 {
			line = line[:i]
		}
		if line = strings.TrimSpace(line); line != "" {
			out = append(out, line)
		}
	}
	return out
}
