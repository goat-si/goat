package cli

import (
	"os"
	"strings"
	"testing"

	"github.com/goat-si/goat/apps/pen/internal/session"
	"github.com/goat-si/goat/apps/pen/internal/state"
)

func TestStripRequirePQForcesRequire(t *testing.T) {
	prev := session.SetPQMode(session.PQOff)
	t.Cleanup(func() {
		session.SetPQMode(prev)
		RequirePQ = false
	})
	args, on := StripRequirePQ([]string{"up", "--require-pq", "--foreground"})
	if !on || session.CurrentPQMode() != session.PQRequire {
		t.Fatalf("on %v mode %s", on, session.CurrentPQMode())
	}
	if strings.Join(args, " ") != "up --foreground" {
		t.Fatal(args)
	}
	env := WithPQEnv([]string{"PATH=/bin"})
	want := state.Env("PQ") + "=require"
	if len(env) != 2 || env[1] != want {
		t.Fatalf("env %v, want %s", env, want)
	}
	replaced := WithPQEnv([]string{state.Env("PQ") + "=prefer"})
	if len(replaced) != 1 || replaced[0] != want {
		t.Fatalf("replaced %v, want %s", replaced, want)
	}
}

func TestSavedPQRequireAppliesToALaterProcess(t *testing.T) {
	st := tmpStore(t)
	key := state.Env("PQ")
	prev, had := os.LookupEnv(key)
	t.Cleanup(func() {
		if had {
			os.Setenv(key, prev)
		} else {
			os.Unsetenv(key)
		}
		session.SetPQMode(session.PQPrefer)
	})
	os.Unsetenv(key)
	if SavedPQRequire(st) {
		t.Fatal("a fresh state dir is not require")
	}
	if err := SavePQRequire(st); err != nil {
		t.Fatal(err)
	}
	session.SetPQMode(session.PQOff)
	ApplySavedPQRequire(st)
	if session.CurrentPQMode() != session.PQRequire {
		t.Fatalf("mode %s", session.CurrentPQMode())
	}
	os.Setenv(key, "off")
	session.SetPQMode(session.PQOff)
	ApplySavedPQRequire(st)
	if session.CurrentPQMode() != session.PQOff {
		t.Fatalf("explicit off lost to the marker, mode %s", session.CurrentPQMode())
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
