//go:build unix

package cli

import (
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/goat-si/goat/apps/pen/internal/state"
)

// v1Pen is what GOAT v1 Pen keeps in a home folder: its state, binary, ssh files and service files.
var v1Pen = map[string]string{
	".pen/identity.json":                     "{\"v1\":\"identity\"}\n",
	".pen/mesh.json":                         "{\"v1\":\"mesh\"}\n",
	".local/bin/pen":                         "#!/bin/sh\necho v1 pen\n",
	".ssh/pen/config":                        "Host pen-v1\n    ProxyCommand /v1/pen pipe v1 22\nHost pen-*\n    ProxyCommand /v1/pen pipe %n 22\n",
	".ssh/pen/known_hosts":                   "pen-v1 ssh-ed25519 AAAA\n",
	".ssh/config.pen-backup":                 "# v1 Pen's backup of ~/.ssh/config\n",
	"Library/LaunchAgents/si.goat.pen.plist": "<plist>si.goat.pen</plist>\n",
	".config/systemd/user/pen.service":       "[Service]\nExecStart=%h/.local/bin/pen up --foreground --service\n",
}

// Pen 2 runs beside GOAT v1 Pen on one machine (owner 2026-11-29): installing, starting, stopping and
// removing the goat2-pen service, and installing its ssh_config, leave every v1 file as it was (v1's
// config backup included), never name v1's launchd job or systemd unit, and leave ssh resolving v1's
// pen-* aliases to v1 even though Pen 2's Include comes first.
func TestPen2LeavesV1PenAlone(t *testing.T) {
	for _, c := range []struct{ mode, os, file string }{
		{"launchd", "darwin", "Library/LaunchAgents/si.goat.goat2.pen.plist"},
		{"systemd", "linux", ".config/systemd/user/goat2-pen.service"},
	} {
		t.Run(c.mode, func(t *testing.T) {
			home, err := os.MkdirTemp(tmpRoot(), "penv1")
			if err != nil {
				t.Fatal(err)
			}
			t.Cleanup(func() { os.RemoveAll(home) })
			setHome(t, home)
			t.Setenv("GOAT2_PEN_HOME", "")
			t.Setenv("GOAT2_PEN_SSH_DIR", "")
			for p, body := range v1Pen {
				if err := writeFile(filepath.Join(home, p), body); err != nil {
					t.Fatal(err)
				}
			}
			v1Include := "Include \"" + filepath.Join(home, ".ssh", "pen", "config") + "\"\n"
			if err := writeFile(filepath.Join(home, ".ssh", "config"), v1Include); err != nil {
				t.Fatal(err)
			}
			oldOS, oldRun, oldExe, oldUnit, oldPlist := serviceOS, run, exePath, ServiceUnit, LaunchdPlist
			t.Cleanup(func() { serviceOS, run, exePath, ServiceUnit, LaunchdPlist = oldOS, oldRun, oldExe, oldUnit, oldPlist })
			ServiceUnit, LaunchdPlist = template(t, "pen.service"), template(t, "si.goat.pen.plist")
			serviceOS = c.os
			var cmds []string
			run = func(name string, args ...string) error {
				cmds = append(cmds, name+" "+strings.Join(args, " "))
				return nil
			}
			exe := filepath.Join(home, ".local", "bin", "goat2-pen")
			exePath = func() (string, error) { return exe, nil }

			st, err := state.Open()
			if err != nil {
				t.Fatal(err)
			}
			if want := filepath.Join(home, ".goat2", "pen"); st.Dir != want {
				t.Fatalf("state folder %s, want %s", st.Dir, want)
			}
			fakeDaemonFunc(t, st, func([]byte) string { return "{}" })
			if err := startService(c.mode, st); err != nil {
				t.Fatal(err)
			}
			unit, err := os.ReadFile(filepath.Join(home, c.file))
			if err != nil || !strings.Contains(string(unit), exe) {
				t.Errorf("goat2-pen service file %s: %v\n%s", c.file, err, unit)
			}
			if _, err := installInclude(filepath.Join(home, ".ssh")); err != nil {
				t.Fatal(err)
			}
			hosts := []sshHost{{Name: "v1", NodeID: "aaaaaaaaaaaaaaaaaaaaaaaaaa", NoisePub: "k"}}
			pen2 := sshConfigText("/v2/goat2-pen pipe", filepath.Join(home, ".ssh", "goat2-pen", "known_hosts"), filepath.Join(home, ".ssh", "goat2-pen"), hosts)
			if _, err := writeSSHConfig(filepath.Join(home, ".ssh"), pen2); err != nil {
				t.Fatal(err)
			}
			if err := stopService(c.mode, st); err != nil {
				t.Fatal(err)
			}
			if err := removeService(c.mode, st); err != nil {
				t.Fatal(err)
			}

			for p, body := range v1Pen {
				if got, err := os.ReadFile(filepath.Join(home, p)); err != nil || string(got) != body {
					t.Errorf("v1 file %s changed: %q, %v", p, got, err)
				}
			}
			if cfg, _ := os.ReadFile(filepath.Join(home, ".ssh", "config")); !strings.Contains(string(cfg), v1Include) {
				t.Errorf("~/.ssh/config lost v1's Include line:\n%s", cfg)
			}
			if got, _ := os.ReadFile(filepath.Join(home, ".ssh", "goat2-pen", "config")); string(got) != pen2 {
				t.Errorf("Pen 2's ssh_config is %q, want it in ~/.ssh/goat2-pen", got)
			}
			if b, err := os.ReadFile(filepath.Join(home, ".ssh", "config.goat2-pen-backup")); err != nil || string(b) != v1Include {
				t.Errorf("Pen 2's own backup of ~/.ssh/config: %q, %v", b, err)
			}
			if left, _ := filepath.Glob(filepath.Join(home, ".ssh", "*tmp*")); len(left) != 0 {
				t.Errorf("temporary files left beside ~/.ssh/config: %v", left)
			}
			cfg, _ := os.ReadFile(filepath.Join(home, ".ssh", "config"))
			for host, want := range map[string]string{
				"pen-v1":       "proxycommand /v1/pen pipe v1 22",
				"pen-other":    "proxycommand /v1/pen pipe %n 22",
				"goat2-pen-v1": "proxycommand /v2/goat2-pen pipe %n 22",
			} {
				if g := sshG(t, string(cfg), host); g != "" && !strings.Contains(g, "\n"+want+"\n") {
					t.Errorf("ssh resolves %s to\n%s\nwant %q", host, g, want)
				}
			}
			if len(cmds) == 0 {
				t.Fatal("no service command ran")
			}
			for _, cmd := range cmds {
				for _, w := range strings.Fields(cmd) {
					if w == "pen.service" || strings.HasSuffix(w, "/si.goat.pen") || w == "si.goat.pen" || strings.HasSuffix(w, "/si.goat.pen.plist") {
						t.Errorf("a service command names v1 Pen: %s", cmd)
					}
				}
			}
		})
	}
}

// A Dev build (state.Channel "dev") is its own node: its own folder, ssh folder and service names, never
// the release ones (owner 2026-11-29).
func TestTheDevChannelTakesItsOwnNames(t *testing.T) {
	old := state.Channel
	t.Cleanup(func() { state.Channel = old })
	state.Channel = "dev"
	home := t.TempDir()
	setHome(t, home)
	t.Setenv("GOAT2_PEN_HOME", "")
	d, err := state.Dir()
	if err != nil || d != filepath.Join(home, ".goat2-dev", "pen") {
		t.Fatalf("Dev state folder %q, %v", d, err)
	}
	for got, want := range map[string]string{
		state.LaunchdLabel(): "si.goat.goat2.dev.pen",
		state.SystemdUnit():  "goat2-dev-pen.service",
		state.SSHDirName():   "goat2-dev-pen",
		taskName("PC\\jun"):  "goat2-dev-pen-jun-",
	} {
		if !strings.HasPrefix(got, want) {
			t.Errorf("Dev name %q, want %q", got, want)
		}
	}
	state.Channel = "beta"
	if state.CheckChannel() == nil {
		t.Error("a build for channel beta was accepted")
	}
}
