//go:build unix

package cli

import (
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
)

// ctl is the connection reuse every pen host gets, with its control sockets under /k.
const ctl = "    ControlMaster auto\n    ControlPath \"/k/cm-%C\"\n    ControlPersist 10m\n"

// fallback is the goat2-pen-* block for /bin/pen: the only block that quotes the name it is given.
const fallback = "Host goat2-pen-* \"!*'*\"\n    ProxyCommand '/bin/pen' pipe '%n' 22\n    UserKnownHostsFile \"/k/known_hosts\"\n    StrictHostKeyChecking yes\n" + ctl

func TestSSHConfigTextNamesEveryMemberAndAFallback(t *testing.T) {
	got := sshConfigText(shellQuote("/bin/pen")+" pipe", "/k/known_hosts", "/k", []sshHost{{Name: "studio"}, {Name: "sbx"}})
	block := func(host string) string {
		return "Host " + host + "\n    ProxyCommand '/bin/pen' pipe %n 22\n    UserKnownHostsFile \"/k/known_hosts\"\n    StrictHostKeyChecking yes\n" + ctl
	}
	want := "# Written by goat2-pen ssh-config. goat2-pen ssh-config --uninstall removes it.\n" + block("goat2-pen-studio") + block("goat2-pen-sbx") + fallback
	if got != want {
		t.Fatalf("config text:\n%s\nwant:\n%s", got, want)
	}
}

func TestSSHConfigTextSetsUserOnHostsThatPublishedOne(t *testing.T) {
	got := sshConfigText(shellQuote("/bin/pen")+" pipe", "/k/known_hosts", "/k", []sshHost{{Name: "sbx", User: "ubuntu"}, {Name: "studio"}})
	want := "# Written by goat2-pen ssh-config. goat2-pen ssh-config --uninstall removes it.\n" +
		"Host goat2-pen-sbx\n    User ubuntu\n    ProxyCommand '/bin/pen' pipe %n 22\n    UserKnownHostsFile \"/k/known_hosts\"\n    StrictHostKeyChecking yes\n" + ctl +
		"Host goat2-pen-studio\n    ProxyCommand '/bin/pen' pipe %n 22\n    UserKnownHostsFile \"/k/known_hosts\"\n    StrictHostKeyChecking yes\n" + ctl +
		fallback
	if got != want {
		t.Fatalf("config text:\n%s\nwant:\n%s", got, want)
	}
}

func TestSSHConfigQuotesPathsWithSpacesQuotesAndPercent(t *testing.T) {
	got := sshConfigText(shellQuote("/Users/a b/it's/pen")+" pipe", "/k 100%/known_hosts", "/k 100%", nil)
	want := "# Written by goat2-pen ssh-config. goat2-pen ssh-config --uninstall removes it.\n" +
		"Host goat2-pen-* \"!*'*\"\n    ProxyCommand '/Users/a b/it'\\''s/pen' pipe '%n' 22\n    UserKnownHostsFile \"/k 100%%/known_hosts\"\n    StrictHostKeyChecking yes\n" +
		"    ControlMaster auto\n    ControlPath \"/k 100%%/cm-%C\"\n    ControlPersist 10m\n"
	if got != want {
		t.Fatalf("config text:\n%s\nwant:\n%s", got, want)
	}
}

// ssh before 9.6 takes any host name, replaces %n with it and hands ProxyCommand to a shell as
// "exec <command>". A name the fallback matches (none holds a quote) must reach pen as one word.
func TestTheFallbacksProxyCommandGivesTheShellNothingToRunFromATypedHostName(t *testing.T) {
	dir := t.TempDir()
	pen, log, marker := filepath.Join(dir, "pen"), filepath.Join(dir, "args"), filepath.Join(dir, "ran")
	script := "#!/bin/sh\nfor a in \"$@\"; do printf '%s\\n' \"$a\"; done > '" + log + "'\n"
	if err := os.WriteFile(pen, []byte(script), 0o700); err != nil {
		t.Fatal(err)
	}
	text := sshConfigText(shellQuote(pen)+" pipe", "/k/known_hosts", "/k", nil)
	_, command, ok := strings.Cut(text, "    ProxyCommand ")
	if !ok {
		t.Fatalf("no ProxyCommand in:\n%s", text)
	}
	command, _, _ = strings.Cut(command, "\n")
	for _, name := range []string{
		"goat2-pen-x$(touch " + marker + ")",
		"goat2-pen-x`touch " + marker + "`",
		"goat2-pen-x;touch " + marker + ";",
		"goat2-pen-x && touch " + marker,
		"goat2-pen-x | touch " + marker,
	} {
		os.Remove(log)
		exec.Command("sh", "-c", "exec "+strings.ReplaceAll(command, "%n", name)).Run()
		if _, err := os.Stat(marker); err == nil {
			t.Fatalf("the host name %q ran a command through the fallback's ProxyCommand", name)
		}
		got, _ := os.ReadFile(log)
		if want := "pipe\n" + name + "\n22\n"; string(got) != want {
			t.Fatalf("pen got %q for the host name %q, want %q", got, name, want)
		}
	}
}

// The quoting above is only safe if ssh itself reads the fallback's Host line as meant: every pen- alias but one
// holding a quote. OpenSSH 9.6 and later refuse such a name outright; older ones must find no fallback for it.
func TestSSHReadsTheFallbackHostLineAsEveryPenAliasWithoutAQuote(t *testing.T) {
	if _, err := exec.LookPath("ssh"); err != nil {
		t.Skip("no ssh on this machine")
	}
	path := filepath.Join(t.TempDir(), "config")
	if err := os.WriteFile(path, []byte(sshConfigText(shellQuote("/bin/pen")+" pipe", "/k/known_hosts", "/k", nil)), 0o600); err != nil {
		t.Fatal(err)
	}
	proxy := func(host string) (string, bool) {
		out, err := exec.Command("ssh", "-G", "-F", path, host).Output()
		if err != nil {
			return "", false // ssh refused the name itself
		}
		for _, line := range strings.Split(string(out), "\n") {
			if v, ok := strings.CutPrefix(line, "proxycommand "); ok {
				return v, true
			}
		}
		return "", true
	}
	if got, ok := proxy("goat2-pen-studio"); !ok || got != "'/bin/pen' pipe '%n' 22" {
		t.Fatalf("goat2-pen-studio: proxycommand %q (ssh accepted the name: %v), want the fallback's", got, ok)
	}
	for _, name := range []string{"goat2-pen-it's", "goat2-pen-x'$(touch y)'"} {
		if got, ok := proxy(name); ok && got != "" && got != "none" {
			t.Fatalf("%s took the fallback's proxycommand %q; a quoted name must not", name, got)
		}
	}
}

func TestSSHConfigLeavesOutConnectionReuseWhenTheControlSocketPathWouldNotFit(t *testing.T) {
	long := "/" + strings.Repeat("d", 50)
	got := sshConfigText(shellQuote("/bin/pen")+" pipe", "/k/known_hosts", long, []sshHost{{Name: "studio"}})
	if strings.Contains(got, "Control") {
		t.Fatalf("control dir %s gives sockets over 104 bytes, yet the config sets:\n%s", long, got)
	}
	if !strings.Contains(got, "ProxyCommand") {
		t.Fatalf("config lost its ProxyCommand:\n%s", got)
	}
}
