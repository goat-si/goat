package cli

import (
	"bytes"
	"os"
	"path/filepath"
	"testing"
)

func TestRunDownWritesDownMarkerForLaunchdService(t *testing.T) {
	home, st, _ := setupLaunchdEnv(t)
	plist := filepath.Join(home, "Library", "LaunchAgents", launchdLabel+".plist")
	if err := os.MkdirAll(filepath.Dir(plist), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(plist, []byte("<plist/>"), 0o644); err != nil {
		t.Fatal(err)
	}
	run = func(name string, args ...string) error { return nil }

	var stdout, stderr bytes.Buffer
	if code := RunDown(nil, &stdout, &stderr); code != 0 {
		t.Fatalf("RunDown exited %d: stdout=%q stderr=%q", code, stdout.String(), stderr.String())
	}
	if _, err := os.Stat(st.Path(downMarker)); err != nil {
		t.Fatalf("expected down marker %s to be written on launchd service stop: %v", downMarker, err)
	}
}
