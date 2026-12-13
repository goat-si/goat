package cli

import (
	"strings"
	"testing"

	"github.com/goat-si/goat/apps/pen/internal/session"
)

func TestStripRequirePQForcesRequire(t *testing.T) {
	prev := session.SetPQMode(session.PQOff)
	t.Cleanup(func() { session.SetPQMode(prev) })
	args, on := StripRequirePQ([]string{"up", "--require-pq", "--foreground"})
	if !on || session.CurrentPQMode() != session.PQRequire {
		t.Fatalf("on %v mode %s", on, session.CurrentPQMode())
	}
	if strings.Join(args, " ") != "up --foreground" {
		t.Fatal(args)
	}
}

func TestSanitizeQRLabelStripsANSIAndBidi(t *testing.T) {
	got := sanitizeQRLabel("host\x1b[2J\x9b31m acct\u202e\u2066 url\u009d")
	if strings.ContainsAny(got, "\x1b\x9b\u202e\u2066\u009d") || strings.Contains(got, "[2J") && strings.Contains(got, "\x1b") {
		t.Fatalf("%q", got)
	}
	if !strings.Contains(got, "host") || !strings.Contains(got, "acct") || !strings.Contains(got, "url") {
		t.Fatalf("%q", got)
	}
	if strings.ContainsRune(got, '\u202e') || strings.ContainsRune(got, '\u009b') {
		t.Fatal(got)
	}
}
