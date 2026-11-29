package cli

import (
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/goat-si/goat/apps/pen/internal/state"
)

// Review of e3ba01cca05, finding 4: the release and the Dev node each keep exactly one Include in
// ~/.ssh/config through any order of installs and uninstalls, and v1 Pen's line is never touched. Review
// of ec4e8f28e4f, finding 2: v1's line stays first, where v1's own uninstall looks for it.
func TestReleaseAndDevIncludesStackAndUnstackCleanly(t *testing.T) {
	old := state.Channel
	t.Cleanup(func() { state.Channel = old })
	dir := t.TempDir()
	cfg := filepath.Join(dir, "config")
	v1 := "Include \"" + filepath.Join(dir, "pen", "config") + "\"\n"
	if err := os.WriteFile(cfg, []byte(v1+"Host other\n"), 0o600); err != nil {
		t.Fatal(err)
	}
	line := func(ch string) string {
		state.Channel = ch
		return includeLine(dir) + "\n"
	}
	rel, dev := line(""), line("dev")
	step := func(ch string, install bool) {
		t.Helper()
		state.Channel = ch
		var err error
		if install {
			_, err = installInclude(dir)
		} else {
			err = uninstallSSHConfig(dir)
		}
		if err != nil {
			t.Fatal(err)
		}
	}
	want := func(lines ...string) {
		t.Helper()
		got, _ := os.ReadFile(cfg)
		if w := v1 + strings.Join(lines, "") + "Host other\n"; string(got) != w {
			t.Fatalf("~/.ssh/config:\n%s\nwant:\n%s", got, w)
		}
	}
	step("", true)
	want(rel)
	step("dev", true)
	want(dev, rel)
	step("", false)
	want(dev)
	step("", true)
	want(rel, dev)
	step("", true)
	want(rel, dev)
	step("dev", false)
	want(rel)
	step("", false)
	want()

	// v1's uninstall (it removes its Include only when it is the first line) after Pen 2 installed.
	step("", true)
	step("dev", true)
	got, _ := os.ReadFile(cfg)
	if !strings.HasPrefix(string(got), v1) {
		t.Fatalf("v1's Include is not first:\n%s", got)
	}
	if err := os.WriteFile(cfg, got[len(v1):], 0o600); err != nil {
		t.Fatal(err)
	}
	got, _ = os.ReadFile(cfg)
	if strings.Contains(string(got), v1) {
		t.Fatalf("v1's Include survived v1's uninstall:\n%s", got)
	}
}
