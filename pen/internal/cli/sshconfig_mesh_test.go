package cli

import (
	"bytes"
	"os"
	"path/filepath"
	"testing"
)

// Review of 82498b729b2, finding 7: a mesh file that does not load stops ssh-config --install; it is not
// read as "no mesh yet" and no Include is written for it.
func TestSSHConfigInstallStopsOnAMeshFileThatDoesNotLoad(t *testing.T) {
	home := t.TempDir()
	setHome(t, home)
	stateDir := filepath.Join(home, "s")
	sshDir := filepath.Join(home, "ssh")
	t.Setenv("GOAT2_PEN_HOME", stateDir)
	t.Setenv("GOAT2_PEN_SSH_DIR", sshDir)
	if err := os.MkdirAll(stateDir, 0o700); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(stateDir, "mesh.json"), []byte("{not json"), 0o600); err != nil {
		t.Fatal(err)
	}
	var out, errOut bytes.Buffer
	if code := RunSSHConfig([]string{"--install"}, &out, &errOut); code == 0 {
		t.Fatalf("ssh-config --install with a broken mesh.json exited 0: %s", out.String())
	}
	if _, err := os.Stat(filepath.Join(sshDir, "config")); !os.IsNotExist(err) {
		t.Fatalf("an Include was written: %v", err)
	}
}
