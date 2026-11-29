package state

import (
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"testing"
)

func withChannel(t *testing.T, c string) {
	t.Helper()
	old := Channel
	t.Cleanup(func() { Channel = old })
	Channel = c
}

// Review of c2a49ec87ac, findings 1 and 2: a Dev-linked binary built from pen/ itself (texts not rewritten
// by scripts/devsrc.sh) refuses to start.
func TestADevLinkWithoutRewrittenTextsRefusesToStart(t *testing.T) {
	withChannel(t, "dev")
	if err := CheckChannel(); err == nil || !strings.Contains(err.Error(), "devsrc") && !strings.Contains(err.Error(), "devbuild") {
		t.Fatalf("CheckChannel: %v", err)
	}
	Channel = ""
	if err := CheckChannel(); err != nil {
		t.Fatalf("release: %v", err)
	}
}

// Review of e3ba01cca05, finding 3: a Dev build reads only GOAT2_DEV_PEN_HOME, and a state folder
// claimed by one channel refuses the other even when pointed at it by hand.
func TestEachChannelKeepsItsOwnStateFolder(t *testing.T) {
	home := t.TempDir()
	t.Setenv("HOME", home)
	t.Setenv("USERPROFILE", home) // os.UserHomeDir on Windows
	release := filepath.Join(t.TempDir(), "release")
	t.Setenv("GOAT2_PEN_HOME", release)
	t.Setenv("GOAT2_DEV_PEN_HOME", "")

	withChannel(t, "")
	if d, _ := Dir(); d != release {
		t.Fatalf("release Dir %q, want %q", d, release)
	}
	if _, err := OpenDir(release); err != nil {
		t.Fatal(err)
	}

	Channel = "dev"
	if d, _ := Dir(); d != filepath.Join(home, ".goat2-dev", "pen") {
		t.Errorf("a Dev build followed GOAT2_PEN_HOME to %q", d)
	}
	t.Setenv("GOAT2_DEV_PEN_HOME", release)
	_, err := Open()
	if err == nil || !strings.Contains(err.Error(), "belongs to the release Pen 2 node") {
		t.Fatalf("a Dev build opened the release folder: %v", err)
	}

	Channel = ""
	dev := filepath.Join(t.TempDir(), "dev")
	withChannel(t, "dev")
	if _, err := OpenDir(dev); err != nil {
		t.Fatal(err)
	}
	Channel = ""
	if _, err := OpenDir(dev); err == nil || !strings.Contains(err.Error(), "belongs to the dev Pen 2 node") {
		t.Fatalf("a release build opened the Dev folder: %v", err)
	}
}

// Review of 3f9bd5a6305, finding 1: a folder that holds a node but no channel record (made before records
// existed) is claimed only as the build's own default folder; anywhere else it could be the other
// channel's node, so both builds refuse it and leave it unmarked.
func TestAnUnmarkedNodeIsClaimedOnlyInTheBuildsOwnDefaultFolder(t *testing.T) {
	home := t.TempDir()
	t.Setenv("HOME", home)
	t.Setenv("USERPROFILE", home)
	seed := func(dir string) {
		t.Helper()
		if err := os.MkdirAll(dir, 0o700); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(filepath.Join(dir, "identity.json"), []byte("{}"), 0o600); err != nil {
			t.Fatal(err)
		}
	}
	custom := filepath.Join(t.TempDir(), "old")
	seed(custom)
	for _, ch := range []string{"dev", ""} {
		withChannel(t, ch)
		if _, err := OpenDir(custom); err == nil || !strings.Contains(err.Error(), "no channel record") {
			t.Fatalf("channel %q claimed an unmarked node outside its default folder: %v", ch, err)
		}
	}
	if _, err := os.Stat(filepath.Join(custom, channelFile)); !os.IsNotExist(err) {
		t.Fatalf("a refused folder got a channel record: %v", err)
	}
	for ch, def := range map[string]string{"": filepath.Join(home, ".goat2", "pen"), "dev": filepath.Join(home, ".goat2-dev", "pen")} {
		seed(def)
		withChannel(t, ch)
		if _, err := OpenDir(def); err != nil {
			t.Fatalf("channel %q refused its own default folder: %v", ch, err)
		}
	}
	empty := filepath.Join(t.TempDir(), "new")
	withChannel(t, "dev")
	if _, err := OpenDir(empty); err != nil {
		t.Fatalf("a new folder: %v", err)
	}
}

// Review of 82498b729b2, finding 2: each build leaves the other's default folder alone even before that
// node exists, and of two claims racing for one new folder exactly one channel wins.
func TestDefaultsAreReservedAndAFirstClaimIsExclusive(t *testing.T) {
	home := t.TempDir()
	t.Setenv("HOME", home)
	t.Setenv("USERPROFILE", home)
	withChannel(t, "")
	devDefault := filepath.Join(home, ".goat2-dev", "pen")
	if _, err := OpenDir(devDefault); err == nil || !strings.Contains(err.Error(), "other Pen 2 channel's default folder") {
		t.Fatalf("release opened the Dev default: %v", err)
	}
	if _, err := os.Stat(filepath.Join(devDefault, channelFile)); !os.IsNotExist(err) {
		t.Fatalf("release marked the Dev default: %v", err)
	}
	Channel = "dev"
	if _, err := OpenDir(filepath.Join(home, ".goat2", "pen")); err == nil {
		t.Fatal("Dev opened the release default")
	}
	if _, err := OpenDir(devDefault); err != nil {
		t.Fatalf("Dev refused its own default: %v", err)
	}

	for round := 0; round < 20; round++ {
		dir := filepath.Join(t.TempDir(), "race")
		if err := os.MkdirAll(dir, 0o700); err != nil {
			t.Fatal(err)
		}
		s := &Store{Dir: dir}
		errs := make(chan error, 16)
		for i := 0; i < 16; i++ {
			want := [2]string{"release", "dev"}[i%2]
			go func() { errs <- s.claimOnce(want) }()
		}
		ok := 0
		for i := 0; i < 16; i++ {
			if <-errs == nil {
				ok++
			}
		}
		if ok != 8 {
			t.Fatalf("round %d: %d of 16 claims succeeded, want the 8 of one channel", round, ok)
		}
	}
}

// Review of 6c2bf57aa10, finding 2: the other channel's default stays untouched however it is reached (a
// symlink, another capitalization where the file system ignores case), and a refusal changes nothing there.
func TestTheOtherDefaultIsRefusedThroughSymlinksAndCaseAndLeftAsItWas(t *testing.T) {
	home := t.TempDir()
	t.Setenv("HOME", home)
	t.Setenv("USERPROFILE", home)
	release := filepath.Join(home, ".goat2", "pen")
	if err := os.MkdirAll(release, 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.Chmod(release, 0o755); err != nil {
		t.Fatal(err)
	}
	link := filepath.Join(t.TempDir(), "link")
	if err := os.Symlink(release, link); err != nil {
		t.Skipf("no symlinks here: %v", err)
	}
	withChannel(t, "dev")
	paths := []string{release, link}
	if runtime.GOOS == "darwin" || runtime.GOOS == "windows" {
		paths = append(paths, filepath.Join(home, ".GOAT2", "Pen"))
	}
	for _, p := range paths {
		if _, err := OpenDir(p); err == nil || !strings.Contains(err.Error(), "other Pen 2 channel's default folder") {
			t.Fatalf("Dev opened the release default as %s: %v", p, err)
		}
	}
	if fi, err := os.Stat(release); err != nil || (runtime.GOOS != "windows" && fi.Mode().Perm() != 0o755) {
		t.Fatalf("the refused folder changed: %v %v", fi.Mode(), err)
	}
	if _, err := os.Stat(filepath.Join(release, channelFile)); !os.IsNotExist(err) {
		t.Fatalf("the refused folder got a channel record: %v", err)
	}
}
