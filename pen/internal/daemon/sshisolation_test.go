package daemon

import (
	"context"
	"os"
	"path/filepath"
	"testing"

	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
)

// P0 2026-12-22: a daemon given no KnownHosts wrote ~/.ssh/goat2-pen/known_hosts whatever its state folder was, so a
// test's node on a temporary folder replaced the owner's file. Only the default node's daemon writes there.
func TestADaemonOnATemporaryHomeKeepsItsOwnKnownHosts(t *testing.T) {
	home, err := os.MkdirTemp(tmpRoot(), "penowner")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { os.RemoveAll(home) })
	t.Setenv("HOME", home)
	t.Setenv("USERPROFILE", home)
	t.Setenv("GOAT2_PEN_SSH_DIR", "")
	owned := filepath.Join(home, ".ssh", "goat2-pen", "known_hosts")
	const live = "goat2-pen-cc-06 ssh-ed25519 AAAA\n"
	if err := os.MkdirAll(filepath.Dir(owned), 0o700); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(owned, []byte(live), 0o600); err != nil {
		t.Fatal(err)
	}

	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	st := shortDir(t)
	id := identity(t, st, rs.URL, "w")
	if _, err := mesh.Found(st, id, "w", 1); err != nil {
		t.Fatal(err)
	}
	startWith(t, ctx, rs, st, func(o *Options) { o.KnownHosts = "" })

	if got, _ := os.ReadFile(owned); string(got) != live {
		t.Errorf("a daemon on a temporary home rewrote the owner's known_hosts: %q", got)
	}
	if _, err := os.Stat(filepath.Join(st.Dir, "ssh", "known_hosts")); err != nil {
		t.Errorf("the daemon kept no known_hosts of its own: %v", err)
	}
}
