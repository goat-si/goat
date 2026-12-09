package penbridge

import (
	"strings"
	"sync/atomic"

	"github.com/goat-si/goat/apps/pen/mobile"
)

// pathKind is "direct" for a direct session, "relay" for one a relay carries, "" for none.
func pathKind(path string) string {
	switch {
	case path == "":
		return ""
	case path == "direct":
		return "direct"
	case strings.Contains(path, "://"):
		return "relay"
	}
	return ""
}

// socketPaths holds each socket's winning path kind beside the Socket (no change to its open path).
type socketPath struct{ kind atomic.Value }

func (p *socketPath) set(raw string) { p.kind.Store(pathKind(raw)) }

func (p *socketPath) get() string {
	if v, ok := p.kind.Load().(string); ok {
		return v
	}
	return ""
}

// Path is the socket's winning path: "direct", "relay", or "" before it opened (Part 8 TS-4: the phone shows it and
// diagnoses a relay-only machine).
func (s *Socket) Path() string { return s.path.get() }

func (s *Socket) setPath(raw string) { s.path.set(raw) }

// LocalTailnet reports whether an interface of this phone holds a Tailscale address (a hint, not proof).
func LocalTailnet() bool { return mobile.LocalTailnet() }

// ForgetRelayWinners gives every node's direct candidates their head start again and drops resolved MagicDNS names:
// call it after a network path change.
func ForgetRelayWinners() { mobile.ForgetRelayWinners() }

// ForgetNodeRelayWinner gives one node's direct candidates their head start again (the person asked to try direct).
func ForgetNodeRelayWinner(nodeID string) { mobile.ForgetNodeRelayWinner(nodeID) }
