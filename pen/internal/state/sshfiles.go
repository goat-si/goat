package state

import (
	"os"
	"path/filepath"
	"runtime"
	"strings"
)

// SSHFiles is where one node keeps the files ssh reads.
type SSHFiles struct {
	// Dir holds <SSHDirName>/config, which the daemon keeps current once ssh-config wrote it.
	Dir string
	// KnownHosts is the file the daemon writes every member's host keys to.
	KnownHosts string
	// Isolated means the node is not the user's own, so both are in its state folder and not in ~/.ssh.
	Isolated bool
}

// SSHFilesFor is where the node with state folder dir keeps its ssh files. GOAT2_PEN_SSH_DIR names the folder.
// Without it only this channel's default node (~/.goat2/pen, however it is spelled or reached) and a node inside a
// scratch home (HOME itself in a temporary folder) use ~/.ssh. Any other node keeps them in <dir>/ssh: a test's
// node on a temporary GOAT2_PEN_HOME once replaced the owner's config and known_hosts there and broke live SSH
// (P0 2026-12-22, docs/design/devlog/2026-12-22-pen-ssh-config-isolation.md).
func SSHFilesFor(dir string) SSHFiles {
	if d := os.Getenv(Env("SSH_DIR")); d != "" {
		return SSHFiles{Dir: d, KnownHosts: filepath.Join(d, "known_hosts")}
	}
	if samePath(dir, defaultDir(HomeDirParts())) || inScratchHome(dir) {
		d := UserSSHDir()
		return SSHFiles{Dir: d, KnownHosts: filepath.Join(d, SSHDirName(), "known_hosts")}
	}
	d := filepath.Join(dir, "ssh")
	return SSHFiles{Dir: d, KnownHosts: filepath.Join(d, "known_hosts"), Isolated: true}
}

// UserSSHDir is ~/.ssh.
func UserSSHDir() string { return defaultDir([]string{".ssh"}) }

func inScratchHome(dir string) bool {
	h, err := os.UserHomeDir()
	return err == nil && IsTemporary(h) && inside(dir, h, foldsCase)
}

// IsTemporary reports whether dir is inside a folder for temporary files: this process's (TMPDIR, %TEMP%) or, on
// unix, one of the usual ones, because the shell or test that made dir can have had another TMPDIR.
func IsTemporary(dir string) bool {
	roots := []string{os.TempDir()}
	if runtime.GOOS != "windows" {
		roots = append(roots, "/tmp", "/var/tmp", "/var/folders")
	}
	for _, r := range roots {
		// A TMPDIR of / says nothing about dir.
		if abs := resolved(r); filepath.Dir(abs) != abs && inside(dir, r, foldsCase) {
			return true
		}
	}
	return false
}

// foldsCase: the default file systems ignore case there.
const foldsCase = runtime.GOOS == "darwin" || runtime.GOOS == "windows"

// inside reports whether p is strictly inside root, symlinks resolved on both sides.
func inside(p, root string, fold bool) bool {
	p, root = resolved(p), resolved(root)
	if fold {
		p, root = strings.ToLower(p), strings.ToLower(root)
	}
	rel, err := filepath.Rel(root, p)
	return err == nil && rel != "." && rel != ".." && !strings.HasPrefix(rel, ".."+string(filepath.Separator))
}
