package cli

import (
	"bytes"
	"io"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
)

// The owner's ssh files as they stood before another node started (P0 2026-12-22: a test's node on a temporary
// GOAT2_PEN_HOME replaced them and broke live SSH). Their old modification time shows a rewrite with equal bytes too.
type ownerSSH struct {
	home  string
	files map[string]string
	at    time.Time
}

func newOwnerSSH(t *testing.T) ownerSSH {
	t.Helper()
	home, err := os.MkdirTemp(tmpRoot(), "penowner")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { os.RemoveAll(home) })
	ssh := filepath.Join(home, ".ssh")
	o := ownerSSH{home: home, at: time.Now().Add(-time.Hour).Truncate(time.Second), files: map[string]string{
		filepath.Join(ssh, "config"):                   "Include \"" + configPath(filepath.Join(ssh, "goat2-pen", "config")) + "\"\nHost box\n",
		filepath.Join(ssh, "goat2-pen", "config"):      "# the owner's ssh config\n",
		filepath.Join(ssh, "goat2-pen", "known_hosts"): "goat2-pen-cc-06 ssh-ed25519 AAAA\n",
	}}
	for p, body := range o.files {
		if err := writeFile(p, body); err != nil {
			t.Fatal(err)
		}
		if err := os.Chtimes(p, o.at, o.at); err != nil {
			t.Fatal(err)
		}
	}
	setHome(t, home)
	t.Setenv("GOAT2_PEN_SSH_DIR", "")
	return o
}

func (o ownerSSH) untouched(t *testing.T) {
	t.Helper()
	seen := 0
	err := filepath.WalkDir(filepath.Join(o.home, ".ssh"), func(p string, d os.DirEntry, err error) error {
		if err != nil || d.IsDir() {
			return err
		}
		want, ok := o.files[p]
		if !ok {
			t.Errorf("a node that is not the owner's made %s", p)
			return nil
		}
		seen++
		if got, _ := os.ReadFile(p); string(got) != want {
			t.Errorf("a node that is not the owner's rewrote %s:\n%s", p, got)
		}
		if fi, err := os.Stat(p); err != nil || !fi.ModTime().Equal(o.at) {
			t.Errorf("a node that is not the owner's replaced %s", p)
		}
		return nil
	})
	if err != nil || seen != len(o.files) {
		t.Errorf("%d of the owner's %d ssh files are left: %v", seen, len(o.files), err)
	}
}

// upOn starts a real goat2-pen up on state folder dir and returns once its daemon answers. The daemon writes its ssh
// files from its first view before it is ready.
func upOn(t *testing.T, dir string) {
	t.Helper()
	rs := relaytest.New()
	t.Cleanup(rs.Close)
	t.Setenv("GOAT2_PEN_TEST_MAIN", "1")
	t.Setenv("GOAT2_PEN_HOME", dir)
	t.Setenv("GOAT2_PEN_SERVICE", "none")
	t.Setenv("GOAT2_PEN_HOSTKEYS", "none")
	var out, errOut bytes.Buffer
	if code := RunUp([]string{"--no-service", "--relay", rs.URL, "--name", "t"}, &out, &errOut); code != 0 {
		t.Fatalf("goat2-pen up exit %d: %s", code, errOut.String())
	}
	t.Cleanup(func() { RunDown(nil, io.Discard, io.Discard) })
}

func TestANodeOnATemporaryHomeNeverTouchesTheOwnersSSHFiles(t *testing.T) {
	o := newOwnerSSH(t)
	st := tmpStore(t)
	upOn(t, st.Dir)
	o.untouched(t)
	if _, err := os.Stat(filepath.Join(st.Dir, "ssh", "known_hosts")); err != nil {
		t.Errorf("the node kept no known_hosts of its own: %v", err)
	}
}

func TestTheDefaultNodeKeepsTheUsersSSHFilesCurrent(t *testing.T) {
	for _, named := range []bool{false, true} {
		o := newOwnerSSH(t)
		dir := filepath.Join(o.home, ".goat2", "pen")
		upOn(t, dir)
		if !named {
			t.Setenv("GOAT2_PEN_HOME", "")
		}
		if err := refreshSSHConfig(&mesh.View{Members: map[string]mesh.Member{"k": {Name: "studio", NodeID: "aaaa"}}}); err != nil {
			t.Fatal(err)
		}
		if got, _ := os.ReadFile(filepath.Join(o.home, ".ssh", "goat2-pen", "known_hosts")); string(got) != "" {
			t.Errorf("named=%v: the default node did not rewrite known_hosts: %q", named, got)
		}
		if got, _ := os.ReadFile(filepath.Join(o.home, ".ssh", "goat2-pen", "config")); !strings.Contains(string(got), "Host goat2-pen-studio\n") {
			t.Errorf("named=%v: the default node did not refresh the ssh config:\n%s", named, got)
		}
		if _, err := os.Stat(filepath.Join(dir, "ssh")); !os.IsNotExist(err) {
			t.Errorf("named=%v: the default node made a second ssh folder: %v", named, err)
		}
		RunDown(nil, io.Discard, io.Discard)
	}
}

func TestAnExplicitSSHDirStillWinsOnATemporaryHome(t *testing.T) {
	o := newOwnerSSH(t)
	st := tmpStore(t)
	dir := filepath.Join(st.Dir, "elsewhere")
	t.Setenv("GOAT2_PEN_SSH_DIR", dir)
	upOn(t, st.Dir)
	o.untouched(t)
	if _, err := os.Stat(filepath.Join(dir, "known_hosts")); err != nil {
		t.Errorf("GOAT2_PEN_SSH_DIR was not followed: %v", err)
	}
	var out, errOut bytes.Buffer
	if code := RunSSHConfig([]string{"--install"}, &out, &errOut); code != 0 {
		t.Fatalf("ssh-config --install with GOAT2_PEN_SSH_DIR exit %d: %s", code, errOut.String())
	}
	o.untouched(t)
}

func TestSSHConfigFromATemporaryHomeRefusesToChangeTheOwnersFiles(t *testing.T) {
	for _, flag := range []string{"--write", "--install", "--uninstall"} {
		t.Run(flag, func(t *testing.T) {
			o := newOwnerSSH(t)
			dir := filepath.Join(t.TempDir(), "pen")
			t.Setenv("GOAT2_PEN_HOME", dir)
			var out, errOut bytes.Buffer
			if code := RunSSHConfig([]string{flag}, &out, &errOut); code != 1 {
				t.Errorf("exit %d, want 1: %s", code, out.String())
			}
			for _, want := range []string{dir, "temporary", "GOAT2_PEN_SSH_DIR"} {
				if !strings.Contains(errOut.String(), want) {
					t.Errorf("the refusal does not name %s: %s", want, errOut.String())
				}
			}
			o.untouched(t)
			if _, err := os.Stat(dir); !os.IsNotExist(err) {
				t.Errorf("a refused command made the Pen home: %v", err)
			}
		})
	}
	o := newOwnerSSH(t)
	t.Setenv("GOAT2_PEN_HOME", t.TempDir())
	var out, errOut bytes.Buffer
	if code := RunSSHConfig(nil, &out, &errOut); code != 0 || !strings.Contains(out.String(), "Host goat2-pen-*") {
		t.Errorf("printing the config exit %d: %s", code, errOut.String())
	}
	o.untouched(t)
}
