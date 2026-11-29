package daemon

import (
	"strings"
	"testing"

	"github.com/goat-si/goat/apps/pen/internal/state"
)

// Review of e3ba01cca05, finding 1: a Dev node's invite never sends anyone to the release installer.
func TestADevNodesInviteCarriesItsOwnJoinCommand(t *testing.T) {
	old := state.Channel
	t.Cleanup(func() { state.Channel = old })
	state.Channel = "dev"
	if r := DownloadRelayOf(state.Config{}); r != "" {
		t.Fatalf("a Dev node's default download relay is %q", r)
	}
	for _, cmd := range []string{InstallCommand("", "goat2devpen1_x"), InstallCommandWindows("", "goat2devpen1_x")} {
		if !strings.HasPrefix(cmd, "goat2-dev-pen join ") || strings.Contains(cmd, "install.") {
			t.Fatalf("Dev invite command %q", cmd)
		}
	}
	if got := DownloadRelayOf(state.Config{DownloadRelay: "https://dev.example"}); got != "https://dev.example" {
		t.Fatalf("a configured Dev download relay reads %q", got)
	}
	state.Channel = ""
	if r := DownloadRelayOf(state.Config{}); r != DefaultDownloadRelay {
		t.Fatalf("release default %q", r)
	}
}
