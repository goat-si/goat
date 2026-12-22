package state

import (
	"os"
	"path/filepath"
	"runtime"
	"testing"
)

func setUserHome(t *testing.T, home string) {
	t.Helper()
	t.Setenv("HOME", home)
	t.Setenv("USERPROFILE", home)
}

// bothChannels runs f as a release build and as a Dev build.
func bothChannels(t *testing.T, f func(t *testing.T, product string)) {
	for _, ch := range []string{"", "dev"} {
		name := "goat2"
		if ch == "dev" {
			name = "goat2-dev"
		}
		t.Run(name, func(t *testing.T) {
			old := Channel
			Channel = ch
			t.Cleanup(func() { Channel = old })
			t.Setenv("GOAT2_PEN_SSH_DIR", "")
			t.Setenv("GOAT2_DEV_PEN_SSH_DIR", "")
			f(t, name)
		})
	}
}

func TestSSHFilesStayWithTheNodeThatOwnsThem(t *testing.T) {
	bothChannels(t, func(t *testing.T, product string) {
		root := t.TempDir()
		// A home that is in no temporary folder: it need not exist.
		home := filepath.Join(filepath.VolumeName(root)+string(filepath.Separator), "home", "owner")
		setUserHome(t, home)
		users := SSHFiles{Dir: filepath.Join(home, ".ssh"), KnownHosts: filepath.Join(home, ".ssh", product+"-pen", "known_hosts")}
		if got := SSHFilesFor(filepath.Join(home, "."+product, "pen")); got != users {
			t.Errorf("the default node's files are %+v, want %+v", got, users)
		}
		if got := SSHFilesFor(filepath.Join(home, "x", "..", "."+product, "pen")); got != users {
			t.Errorf("the default node, spelled another way: %+v", got)
		}
		for _, dir := range []string{
			filepath.Join(root, "pen"),
			filepath.Join(root, "."+product, "pen"),
			filepath.Join(home, "scratch", "pen"),
			filepath.Join(home, "."+product, "pen", "inner"),
			filepath.Join(home, "."+product),
		} {
			own := SSHFiles{Dir: filepath.Join(dir, "ssh"), KnownHosts: filepath.Join(dir, "ssh", "known_hosts"), Isolated: true}
			if got := SSHFilesFor(dir); got != own {
				t.Errorf("the files of the node at %s are %+v, want %+v", dir, got, own)
			}
		}
		// GOAT2_PEN_SSH_DIR wins everywhere, and only this channel's own.
		other, own := "GOAT2_DEV_PEN_SSH_DIR", "GOAT2_PEN_SSH_DIR"
		if Channel == "dev" {
			other, own = own, other
		}
		t.Setenv(other, filepath.Join(root, "other"))
		if got := SSHFilesFor(filepath.Join(root, "pen")); !got.Isolated {
			t.Errorf("the other channel's %s moved the files: %+v", other, got)
		}
		t.Setenv(own, filepath.Join(root, "s"))
		for _, dir := range []string{filepath.Join(root, "pen"), filepath.Join(home, "."+product, "pen")} {
			if got := SSHFilesFor(dir); got != (SSHFiles{Dir: filepath.Join(root, "s"), KnownHosts: filepath.Join(root, "s", "known_hosts")}) {
				t.Errorf("%s was not followed for %s: %+v", own, dir, got)
			}
		}
	})
}

// The installer checks and many tests set HOME to a scratch folder and keep the node anywhere in it: ~/.ssh is a
// scratch folder too, so nothing changes for them. Another scratch folder's node still stays out of it.
func TestANodeInsideAScratchHomeUsesThatHomesSSHFolder(t *testing.T) {
	bothChannels(t, func(t *testing.T, product string) {
		home := t.TempDir()
		setUserHome(t, home)
		if got := SSHFilesFor(filepath.Join(home, ".pen")); got.Isolated || got.Dir != filepath.Join(home, ".ssh") {
			t.Errorf("a node inside a scratch home: %+v", got)
		}
		if got := SSHFilesFor(filepath.Join(t.TempDir(), "pen")); !got.Isolated {
			t.Errorf("a node of another scratch folder uses %+v", got)
		}
	})
}

func TestTheDefaultNodeIsFoundThroughASymlink(t *testing.T) {
	bothChannels(t, func(t *testing.T, product string) {
		home, disk := t.TempDir(), t.TempDir()
		setUserHome(t, home)
		if err := os.Symlink(disk, filepath.Join(home, "."+product)); err != nil {
			t.Skip(err)
		}
		if got := SSHFilesFor(filepath.Join(disk, "pen")); got.Isolated {
			t.Errorf("the default node reached through its real folder: %+v", got)
		}
	})
}

func TestIsTemporary(t *testing.T) {
	root := t.TempDir()
	sep := string(filepath.Separator)
	if !IsTemporary(filepath.Join(root, "a", "b")) {
		t.Errorf("%s is not temporary", root)
	}
	// Only what is inside a temporary folder counts, not that folder: a TMPDIR of the home itself makes no home
	// temporary. One nested in a usual folder (CI's /tmp/t, macOS's /var/folders/x/T) is inside that one.
	if runtime.GOOS != "windows" {
		for _, c := range []struct {
			tmpdir, dir string
			want        bool
		}{
			{"/tmp", "/tmp", false},
			{"/tmp", "/tmp/t", true},
			{"/tmp/t", "/tmp", false},
			{"/tmp/t", "/tmp/t", true},
			{"/tmp/t", "/tmp/other", true},
			{"/home/owner", "/home/owner", false},
			{"/home/owner", "/home/owner/pen", true},
			{"/home/owner/tmp", "/home/owner", false},
		} {
			t.Setenv("TMPDIR", c.tmpdir)
			if got := IsTemporary(c.dir); got != c.want {
				t.Errorf("with TMPDIR=%s, IsTemporary(%s) = %v", c.tmpdir, c.dir, got)
			}
		}
	}
	t.Setenv("TMPDIR", sep)
	t.Setenv("TMP", filepath.VolumeName(root)+sep)
	t.Setenv("TEMP", filepath.VolumeName(root)+sep)
	if p := filepath.Join(filepath.VolumeName(root)+sep, "home", "owner"); IsTemporary(p) {
		t.Errorf("%s is temporary because TMPDIR is a root folder", p)
	}
}

func TestInsideIgnoresCaseOnlyWhereTheFileSystemDoes(t *testing.T) {
	root := t.TempDir()
	p := filepath.Join(root, "Nope", "x")
	if inside(p, filepath.Join(root, "nope"), false) || !inside(p, filepath.Join(root, "nope"), true) {
		t.Error("case")
	}
	if inside(filepath.Join(root, "ab"), filepath.Join(root, "a"), false) {
		t.Error("a folder whose name starts with root's is inside it")
	}
}
