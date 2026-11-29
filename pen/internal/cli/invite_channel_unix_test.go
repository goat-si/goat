//go:build unix

package cli

import (
	"bytes"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/goat-si/goat/apps/pen/internal/state"
)

// Review of 3f9bd5a6305, finding 3: a daemon that hands out the other channel's invites (one started by
// a build from before channels had their own) never gets its token printed by this build.
func TestInviteRefusesATokenOfAnotherChannelFromItsDaemon(t *testing.T) {
	old := state.Channel
	t.Cleanup(func() { state.Channel = old })
	state.Channel = "dev"
	dir, err := os.MkdirTemp(tmpRoot(), "pend")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { os.RemoveAll(dir) })
	t.Setenv("GOAT2_DEV_PEN_HOME", filepath.Join(dir, "s"))
	st, err := state.Open()
	if err != nil {
		t.Fatal(err)
	}
	answer := `{"token":"goat2pen1_AAAA","relay":"https://r","expiresAt":1,"command":"x","windowsCommand":"y"}`
	fakeDaemonFunc(t, st, func([]byte) string { return answer })
	var out, errOut bytes.Buffer
	if code := RunInvite([]string{"--auto"}, &out, &errOut); code == 0 || out.Len() != 0 {
		t.Fatalf("exit %d, stdout %q: a Dev build printed a release invite", code, out.String())
	}
	if !strings.Contains(errOut.String(), "not a current goat2-dev-pen") {
		t.Fatalf("stderr %q", errOut.String())
	}
	answer = `{"token":"goat2devpen1_AAAA","relay":"https://r","expiresAt":1,"command":"x","windowsCommand":"y"}`
	out.Reset()
	if code := RunInvite([]string{"--auto"}, &out, &errOut); code != 0 || strings.TrimSpace(out.String()) != "goat2devpen1_AAAA" {
		t.Fatalf("exit %d, stdout %q for the Dev daemon's own invite", code, out.String())
	}
}
