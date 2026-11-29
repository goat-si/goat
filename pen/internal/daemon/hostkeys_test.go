package daemon

import (
	"context"
	"io/fs"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"testing"

	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
)

// P1: on Windows sshd's .pub files can be readable by Administrators only. A key file that exists but
// cannot be read must not vanish silently: the readable keys are still published, and goat2-pen ls on the
// member names the file it could not read.
func TestAnUnreadableHostKeyFileIsReportedAndTheReadableKeysArePublished(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	keys := t.TempDir()
	if err := os.WriteFile(filepath.Join(keys, "ssh_host_ed25519_key.pub"), []byte("ssh-ed25519 AAAAC3Nza host\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	// A directory matches the glob and fails to read on every OS, also for root and an administrator.
	unreadable := filepath.Join(keys, "ssh_host_rsa_key.pub")
	if err := os.Mkdir(unreadable, 0o755); err != nil {
		t.Fatal(err)
	}
	st := shortDir(t)
	id := identity(t, st, rs.URL, "w")
	if _, err := mesh.Found(st, id, "w", 1); err != nil {
		t.Fatal(err)
	}
	n := startWith(t, ctx, rs, st, func(o *Options) { o.HostKeyGlob = filepath.Join(keys, "ssh_host_*_key.pub") })
	n.d.checkHostKeys(ctx)

	if got := n.d.view().Members[n.d.selfKey()].HostKeys; !slices.Equal(got, []string{"ssh-ed25519 AAAAC3Nza"}) {
		t.Fatalf("published host keys %q, want the readable ed25519 key", got)
	}
	if e := n.d.ls().HostKeysError; !strings.Contains(e, unreadable) {
		t.Fatalf("goat2-pen ls host key error %q does not name %s", e, unreadable)
	}
	if err := os.Remove(unreadable); err != nil {
		t.Fatal(err)
	}
	n.d.checkHostKeys(ctx)
	if e := n.d.ls().HostKeysError; e != "" {
		t.Fatalf("goat2-pen ls still reports %q once every key file reads", e)
	}
}

// filepath.Glob drops the error of a folder it cannot list, so a key folder this account cannot read
// would look like a machine without sshd; a missing folder is one. The listing fails through readDir:
// an elevated CI account reads past a deny ACE, and root past mode bits.
func TestAKeyFolderThatCannotBeListedIsReportedAndAMissingOneIsNot(t *testing.T) {
	old := readDir
	t.Cleanup(func() { readDir = old })
	notDir := filepath.Join(t.TempDir(), "ssh")
	readDir = func(dir string) ([]os.DirEntry, error) {
		return nil, &fs.PathError{Op: "open", Path: dir, Err: fs.ErrPermission}
	}
	glob := filepath.Join(notDir, "ssh_host_*_key.pub")
	// The folder needs its own fix: opening up the .pub files does not make the folder listable.
	if keys, problem := ReadHostKeys(glob); len(keys) != 0 || !strings.Contains(problem, notDir) ||
		!strings.Contains(problem, hostKeysDirFix(notDir)) || strings.Contains(problem, "chmod a+r") || strings.Contains(problem, ":(R)'") {
		t.Fatalf("a key folder that cannot be listed gave keys %q, problem %q", keys, problem)
	}
	readDir = old
	if _, problem := ReadHostKeys(glob); problem != "" {
		t.Fatalf("a missing key folder was reported: %q", problem)
	}
}
