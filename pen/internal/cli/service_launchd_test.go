package cli

import (
	"bytes"
	"errors"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/state"
)

func setupLaunchdEnv(t *testing.T) (string, *state.Store, string) {
	t.Helper()
	home, err := os.MkdirTemp(tmpRoot(), "penld")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { os.RemoveAll(home) })
	setHome(t, home)
	t.Setenv("GOAT2_PEN_HOME", "")
	t.Setenv("GOAT2_PEN_SERVICE", "")

	oldOS, oldFound, oldRun, oldOut, oldExe, oldPlist :=
		serviceOS, serviceManagerFound, run, output, exePath, LaunchdPlist
	t.Cleanup(func() {
		serviceOS, serviceManagerFound, run, output, exePath, LaunchdPlist =
			oldOS, oldFound, oldRun, oldOut, oldExe, oldPlist
	})

	serviceOS = "darwin"
	serviceManagerFound = func(mode string) bool { return mode == "launchd" }
	LaunchdPlist = template(t, "si.goat.pen.plist")
	exe := filepath.Join(home, ".local", "bin", "goat2-pen")
	exePath = func() (string, error) { return exe, nil }
	output = func(name string, args ...string) (string, error) {
		return "", errors.New("unexpected output call: " + name + " " + strings.Join(args, " "))
	}

	st, err := state.Open()
	if err != nil {
		t.Fatal(err)
	}
	target := guiDomain() + "/" + launchdLabel
	return home, st, target
}

func TestStartLaunchdServiceBootstrapsKickstartsAndWaitsForControlSocket(t *testing.T) {
	_, st, target := setupLaunchdEnv(t)

	var (
		mu          sync.Mutex
		cmds        []string
		kickstarted bool
		sleeps      int
	)
	oldNow, oldSleep := taskNow, taskSleep
	t.Cleanup(func() { taskNow, taskSleep = oldNow, oldSleep })
	clock := time.Unix(0, 0)
	taskNow = func() time.Time {
		mu.Lock()
		defer mu.Unlock()
		return clock
	}
	taskSleep = func(d time.Duration) {
		mu.Lock()
		clock = clock.Add(d)
		sleeps++
		shouldStart := kickstarted && sleeps == 2
		mu.Unlock()
		if shouldStart {
			// Simulate the daemon finishing startup after kickstart on a subsequent poll.
			fakeDaemonFunc(t, st, func([]byte) string { return `{"node_id":"n1","name":"mac-studio"}` })
		}
	}

	run = func(name string, args ...string) error {
		mu.Lock()
		defer mu.Unlock()
		cmds = append(cmds, name+" "+strings.Join(args, " "))
		if name == "launchctl" && len(args) == 2 && args[0] == "kickstart" && args[1] == target {
			kickstarted = true
		}
		return nil
	}

	if err := startService("launchd", st); err != nil {
		t.Fatalf("startService(launchd) failed: %v (cmds: %q)", err, cmds)
	}

	want := []string{
		"launchctl bootout " + target,
		"launchctl enable " + target,
		"launchctl bootstrap " + guiDomain() + " " + plistPath(),
		"launchctl kickstart " + target,
	}
	if len(cmds) != len(want) {
		t.Fatalf("launchctl calls = %q, want %q", cmds, want)
	}
	for i := range want {
		if cmds[i] != want[i] {
			t.Fatalf("launchctl call[%d] = %q, want %q (all: %q)", i, cmds[i], want[i], cmds)
		}
	}
	if sleeps < 2 {
		t.Fatalf("expected bounded readiness polling before daemon answered, got %d sleep(s)", sleeps)
	}
}

func TestStartLaunchdServiceFailsWhenKickstartFails(t *testing.T) {
	_, st, target := setupLaunchdEnv(t)
	fakeTaskClock(t)

	var cmds []string
	run = func(name string, args ...string) error {
		cmds = append(cmds, name+" "+strings.Join(args, " "))
		if name == "launchctl" && len(args) > 0 && args[0] == "kickstart" {
			return errors.New("launchctl kickstart " + target + ": exit status 113: Could not find service")
		}
		return nil
	}

	err := startService("launchd", st)
	if err == nil {
		t.Fatalf("startService(launchd) succeeded despite kickstart failure (cmds: %q)", cmds)
	}
	msg := err.Error()
	for _, want := range []string{target, "kickstart", "Could not find service", st.Path("daemon.log")} {
		if !strings.Contains(msg, want) {
			t.Errorf("error %q missing %q", msg, want)
		}
	}
}

func TestStartLaunchdServiceFailsWithActionableErrorWhenDaemonNeverAnswers(t *testing.T) {
	t.Run("launchctl print shows not running", func(t *testing.T) {
		_, st, target := setupLaunchdEnv(t)
		fakeTaskClock(t)

		var cmds []string
		run = func(name string, args ...string) error {
			cmds = append(cmds, name+" "+strings.Join(args, " "))
			return nil
		}
		var printCalls []string
		output = func(name string, args ...string) (string, error) {
			printCalls = append(printCalls, name+" "+strings.Join(args, " "))
			return target + " = {\n" +
				"\tactive count = 0\n" +
				"\tstate = not running\n" +
				"\tenvironment = {\n" +
				"\t\tSECRET_TOKEN => super-secret-value\n" +
				"\t}\n" +
				"\truns = 0\n" +
				"\tlast exit code = (never exited)\n" +
				"\tresource coalition = {\n" +
				"\t\tstate = active\n" +
				"\t}\n" +
				"}\n", nil
		}

		err := startService("launchd", st)
		if err == nil {
			t.Fatalf("startService(launchd) succeeded without a running daemon (cmds: %q)", cmds)
		}
		msg := err.Error()
		for _, want := range []string{
			target,
			"state = not running",
			"runs = 0",
			"last exit code = (never exited)",
			"launchctl print " + target,
			"launchctl kickstart " + target,
			st.Path("daemon.log"),
		} {
			if !strings.Contains(msg, want) {
				t.Errorf("error %q missing %q", msg, want)
			}
		}
		for _, forbid := range []string{"state = active", "SECRET_TOKEN", "super-secret-value"} {
			if strings.Contains(msg, forbid) {
				t.Errorf("error %q must not contain %q", msg, forbid)
			}
		}
		if len(printCalls) != 1 || printCalls[0] != "launchctl print "+target {
			t.Fatalf("output calls = %q, want [launchctl print %s]", printCalls, target)
		}
	})

	t.Run("launchctl print fails", func(t *testing.T) {
		_, st, target := setupLaunchdEnv(t)
		fakeTaskClock(t)

		run = func(name string, args ...string) error { return nil }
		output = func(name string, args ...string) (string, error) {
			return "", errors.New("Could not find service")
		}

		err := startService("launchd", st)
		if err == nil {
			t.Fatal("startService(launchd) succeeded without a running daemon")
		}
		msg := err.Error()
		for _, want := range []string{target, "launchctl print failed", "Could not find service", st.Path("daemon.log")} {
			if !strings.Contains(msg, want) {
				t.Errorf("error %q missing %q", msg, want)
			}
		}
	})
}

func TestRunUpOnLaunchdSurfacesStartFailureAndSucceedsAfterKickstart(t *testing.T) {
	t.Run("fails non-zero when launchd job never answers", func(t *testing.T) {
		_, _, target := setupLaunchdEnv(t)
		fakeTaskClock(t)

		run = func(name string, args ...string) error { return nil }
		output = func(name string, args ...string) (string, error) {
			return target + " = {\n\tstate = not running\n\truns = 0\n}\n", nil
		}

		var out, errOut bytes.Buffer
		code := RunUp([]string{"--relay", "https://relay.example.com", "--name", "mac-studio"}, &out, &errOut)
		if code == 0 {
			t.Fatalf("RunUp exited 0 when launchd daemon never started (stdout=%q stderr=%q)", out.String(), errOut.String())
		}
		for _, want := range []string{target, "state = not running", "launchctl kickstart " + target} {
			if !strings.Contains(errOut.String(), want) {
				t.Errorf("stderr %q missing %q", errOut.String(), want)
			}
		}
	})

	t.Run("succeeds once kickstart starts the daemon", func(t *testing.T) {
		_, st, target := setupLaunchdEnv(t)
		fakeTaskClock(t)

		var cmds []string
		run = func(name string, args ...string) error {
			cmds = append(cmds, name+" "+strings.Join(args, " "))
			if name == "launchctl" && len(args) == 2 && args[0] == "kickstart" && args[1] == target {
				fakeDaemonFunc(t, st, func([]byte) string {
					return `{"node_id":"node-mac","name":"mac-studio","fingerprint":"fp","mesh_id":"m1","members":1,"relays":[{"url":"https://relay.example.com","uplink":"connected"}]}`
				})
			}
			return nil
		}

		var out, errOut bytes.Buffer
		code := RunUp([]string{"--relay", "https://relay.example.com", "--name", "mac-studio"}, &out, &errOut)
		if code != 0 {
			t.Fatalf("RunUp exit %d: %s (cmds: %q)", code, errOut.String(), cmds)
		}
		if !strings.Contains(out.String(), "mac-studio") {
			t.Errorf("stdout %q missing node status", out.String())
		}
	})
}
