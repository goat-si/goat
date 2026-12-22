package cli

import (
	"bytes"
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"strings"

	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/state"
)

// RunSSHConfig prints, writes or installs an ssh_config that reaches members as goat2-pen-<name>.
func RunSSHConfig(args []string, stdout, stderr io.Writer) int {
	fs := newFlags("ssh-config", stderr)
	write := fs.Bool("write", false, "write the config to <ssh dir>/goat2-pen/config")
	install := fs.Bool("install", false, "write it and include it first in ~/.ssh/config")
	uninstall := fs.Bool("uninstall", false, "remove the Include line and <ssh dir>/goat2-pen/")
	if _, err := parse(fs, args); err != nil {
		return 2
	}
	home, err := state.Dir()
	if err != nil && os.Getenv(state.Env("SSH_DIR")) == "" {
		return fail(stderr, err)
	}
	files := state.SSHFilesFor(home)
	dir := files.Dir
	if files.Isolated {
		// A person may point ssh at a node of their own in another folder. A temporary one would leave ~/.ssh
		// with a node that is about to go, or without the default node's config (P0 2026-12-22).
		dir = state.UserSSHDir()
		if (*write || *install || *uninstall) && state.IsTemporary(home) {
			return fail(stderr, fmt.Errorf("%s is in a temporary folder, so its ssh config never replaces or removes the one in %s; set %s to a folder for it",
				home, dir, state.Env("SSH_DIR")))
		}
	}
	if *uninstall {
		if err := uninstallSSHConfig(dir); err != nil {
			return fail(stderr, err)
		}
		fmt.Fprintf(stdout, "removed %s and its Include line\n", filepath.Join(dir, state.SSHDirName(), "config"))
		return 0
	}
	cmd, err := pipeCommand()
	if err != nil {
		return fail(stderr, err)
	}
	var v *mesh.View
	st, err := openState()
	if err != nil {
		return fail(stderr, err) // e.g. the other channel's folder: never write an Include for it
	}
	// No mesh yet is fine (the fallback block alone); a mesh file that does not load is an error, not an
	// empty mesh (review of 82498b729b2, finding 7).
	if s, err := mesh.Load(st); err == nil {
		v = s.View()
	} else if !errors.Is(err, os.ErrNotExist) {
		return fail(stderr, err)
	}
	text := sshConfigText(cmd, files.KnownHosts, filepath.Join(dir, state.SSHDirName()), hostsOf(v))
	if !*write && !*install {
		fmt.Fprint(stdout, text)
		return 0
	}
	path, err := writeSSHConfig(dir, text)
	if err != nil {
		return fail(stderr, err)
	}
	fmt.Fprintf(stdout, "wrote %s\n", path)
	if *install {
		backup, err := installInclude(dir)
		if err != nil {
			return fail(stderr, err)
		}
		fmt.Fprintf(stdout, "%s includes %s\n", filepath.Join(dir, "config"), includeLine(dir))
		if backup != "" {
			fmt.Fprintf(stdout, "previous config kept in %s\n", backup)
		}
	} else {
		// v1 Pen's uninstall finds its Include only as the file's first line, so the advice never puts Pen 2's
		// line above it (review of c2a49ec87ac, finding 3).
		fmt.Fprintf(stdout, "add this line to the top of %s (below v1 Pen's Include line if it has one), or run goat2-pen ssh-config --install:\n%s\n",
			filepath.Join(dir, "config"), includeLine(dir))
	}
	if files.Isolated {
		fmt.Fprintf(stdout, "%s is not the default Pen home, so its node does not keep this file current: run this again after a machine joins\n", home)
	}
	return 0
}

// pipeCommand is the ProxyCommand up to and including "pipe" for this binary and state directory.
func pipeCommand() (string, error) {
	exe, err := exePath()
	if err != nil {
		return "", err
	}
	return proxyPrefix(exe, os.Getenv(state.HomeEnv())), nil
}

func hostsOf(v *mesh.View) []sshHost {
	if v == nil {
		return nil
	}
	var hosts []sshHost
	for _, m := range v.SortedMembers() {
		hosts = append(hosts, sshHost{Name: m.Name, User: m.User, NodeID: m.NodeID, NoisePub: m.NoisePub})
	}
	return hosts
}

// refreshSSHConfig rewrites <ssh dir>/goat2-pen/config from a new view, but only once ssh-config --write or
// --install created it, so a joined machine sees its new peers (and their User) without another command. The folder
// is this node's own (state.SSHFilesFor): only the default node's is ~/.ssh.
func refreshSSHConfig(v *mesh.View) error {
	home, err := state.Dir()
	if err != nil {
		return err
	}
	files := state.SSHFilesFor(home)
	dir := files.Dir
	if _, err := os.Stat(filepath.Join(dir, state.SSHDirName(), "config")); errors.Is(err, os.ErrNotExist) {
		return nil
	} else if err != nil {
		return err
	}
	cmd, err := pipeCommand()
	if err != nil {
		return err
	}
	_, err = writeSSHConfig(dir, sshConfigText(cmd, files.KnownHosts, filepath.Join(dir, state.SSHDirName()), hostsOf(v)))
	return err
}

// shellQuote quotes s for the sh -c that runs ProxyCommand.
func shellQuote(s string) string { return "'" + strings.ReplaceAll(s, "'", `'\''`) + "'" }

// sshArg double-quotes a path for ssh_config and keeps ssh from expanding % tokens in it.
func sshArg(s string) string { return `"` + strings.ReplaceAll(s, "%", "%%") + `"` }

// sshHost is one member's concrete Host block; User is empty when the member did not publish one.
// NodeID and NoisePub, when set, give the member an exact goat2-pen-<nodeId> block too.
type sshHost struct{ Name, User, NodeID, NoisePub string }

// controlSocketMax is the smallest sun_path (macOS, with its NUL); ssh binds the control socket
// first under its path plus a 17-byte ".<16 random>" suffix, and %C expands to 40 hex digits.
const controlSocketMax = 104

// sshConfigText is one Host block per member name plus a goat2-pen-* fallback for names added later
// (the alias prefix is state.SSHAlias: goat2-pen- or goat2-dev-pen-, never v1's pen-).
// cmd is the quoted command through "pipe". Each host reuses one connection for 10 minutes
// (ControlMaster), so only the first ssh to a member pays the relay and key exchange round trips;
// control sockets live in controlDir, and are left out when their path would not fit a unix socket
// address (ssh -o ControlPath=none opens a fresh connection) or the ssh has no ControlMaster (Windows).
func sshConfigText(cmd, knownHosts, controlDir string, hosts []sshHost) string {
	var b strings.Builder
	b.WriteString("# Written by goat2-pen ssh-config. goat2-pen ssh-config --uninstall removes it.\n")
	controlPrefix := filepath.Join(controlDir, "cm-")
	reuse := connectionReuse && len(controlPrefix)+40+17 < controlSocketMax
	block := func(pattern, user, node string) {
		fmt.Fprintf(&b, "Host %s\n", pattern)
		if user != "" {
			fmt.Fprintf(&b, "    User %s\n", user)
		}
		fmt.Fprintf(&b, "    ProxyCommand %s %s 22\n", strings.ReplaceAll(cmd, "%", "%%"), node)
		fmt.Fprintf(&b, "    UserKnownHostsFile %s\n", sshArg(configPath(knownHosts)))
		b.WriteString("    StrictHostKeyChecking yes\n")
		if !reuse {
			return
		}
		b.WriteString("    ControlMaster auto\n")
		fmt.Fprintf(&b, "    ControlPath %s\n", strings.TrimSuffix(sshArg(controlPrefix), `"`)+`%C"`)
		b.WriteString("    ControlPersist 10m\n")
	}
	// A member's block matches its exact, validated name, so %n there is that name. The fallback
	// matches whatever was typed after the alias prefix, which is why it alone guards the name (fallbackNode).
	alias := state.SSHAlias()
	for _, h := range hosts {
		block(alias+h.Name, h.User, "%n")
	}
	// Exact blocks come before goat2-pen-*: OpenSSH keeps the first value it reads, so goat2-pen-<nodeId> never takes the
	// fallback's ProxyCommand or its shared connection, which another route may have opened. An id another
	// member uses as a name gets none, so that alias stays exactly as it was (and is not exact).
	names := map[string]bool{}
	for _, h := range hosts {
		names[h.Name] = true
	}
	for _, h := range hosts {
		if h.NodeID == "" || names[h.NodeID] {
			continue
		}
		fmt.Fprintf(&b, "Host %s%s\n", alias, h.NodeID)
		if h.User != "" {
			fmt.Fprintf(&b, "    User %s\n", h.User)
		}
		fmt.Fprintf(&b, "    ProxyCommand %s --node %s --noise %s 22\n", strings.ReplaceAll(cmd, "%", "%%"), h.NodeID, h.NoisePub)
		fmt.Fprintf(&b, "    UserKnownHostsFile %s\n", sshArg(configPath(knownHosts)))
		b.WriteString("    StrictHostKeyChecking yes\n")
		if connectionReuse {
			b.WriteString("    ControlMaster no\n    ControlPath none\n")
		}
	}
	block(fallbackHost(), "", fallbackNode)
	return b.String()
}

// lockSSHConfig serializes edits of ~/.ssh/config between the release and the Dev build (one lock name for
// both), so two installs at once never lose either Include (review of 82498b729b2, finding 6).
func lockSSHConfig(dir string) (func(), error) {
	if err := os.MkdirAll(dir, 0o700); err != nil {
		return nil, err
	}
	return state.WaitLock(filepath.Join(dir, ".goat2-pen-config.lock"))
}

// includeLine quotes the path; Include takes no % tokens, so none are escaped.
func includeLine(dir string) string {
	return "Include \"" + configPath(filepath.Join(dir, state.SSHDirName(), "config")) + "\""
}

// withoutOwnInclude returns cfg without any of this build's Include lines (today's, or an older build's:
// unquoted, or with native Windows separators), wherever they stand, and how many it removed. GOAT 2
// (review of e3ba01cca05, finding 4): v1 looked only at the first line, so with the release and the Dev
// node each putting its Include first, an uninstall left the other's below and a reinstall doubled it.
func withoutOwnInclude(dir string, cfg []byte) ([]byte, int) {
	path := filepath.Join(dir, state.SSHDirName(), "config")
	own := map[string]bool{includeLine(dir): true, "Include \"" + path + "\"": true, "Include " + path: true}
	var out []byte
	n := 0
	for rest := cfg; len(rest) > 0; {
		line := rest
		if i := bytes.IndexByte(rest, '\n'); i >= 0 {
			line = rest[:i+1]
		}
		rest = rest[len(line):]
		if own[strings.TrimRight(string(line), "\r\n")] {
			n++
			continue
		}
		out = append(out, line...)
	}
	return out, n
}

func writeSSHConfig(dir, text string) (string, error) {
	if err := os.MkdirAll(filepath.Join(dir, state.SSHDirName()), 0o700); err != nil {
		return "", err
	}
	path := filepath.Join(dir, state.SSHDirName(), "config")
	tmp, err := os.CreateTemp(filepath.Dir(path), ".config.tmp*")
	if err != nil {
		return "", err
	}
	_, err = tmp.WriteString(text)
	if cerr := tmp.Close(); err == nil {
		err = cerr
	}
	if err == nil {
		err = state.RestrictFile(tmp.Name())
	}
	if err == nil {
		err = state.Replace(tmp.Name(), path)
	}
	if err != nil {
		os.Remove(tmp.Name())
		return "", err
	}
	return path, nil
}

// installInclude puts the Include line first in <dir>/config (OpenSSH keeps the first value it reads),
// keeping a byte-for-byte backup of an existing file. It returns the backup path, if one was made.
func installInclude(dir string) (string, error) {
	release, err := lockSSHConfig(dir)
	if err != nil {
		return "", err
	}
	defer release()
	cfg := filepath.Join(dir, "config")
	old, err := os.ReadFile(cfg)
	if err != nil && !errors.Is(err, os.ErrNotExist) {
		return "", err
	}
	rest, _ := withoutOwnInclude(dir, old)
	// First, except after v1 Pen's own Include: v1's "pen ssh-config --uninstall" removes its line only when
	// it is the file's first, so Pen 2 never goes above it (review of ec4e8f28e4f, finding 2). The aliases do
	// not overlap (pen-* against goat2-pen-*), so the order between the two does not matter to ssh.
	k := leadingV1Include(dir, rest)
	want := append(append(append([]byte{}, rest[:k]...), includeLine(dir)+"\n"...), rest[k:]...)
	if bytes.Equal(want, old) {
		return "", nil // already in place, once
	}
	backup := ""
	if err == nil {
		// v1 Pen writes config.pen-backup; Pen 2 never touches it (review finding 3).
		backup = cfg + "." + state.SSHDirName() + "-backup"
		if err := os.WriteFile(backup, rest, 0o600); err != nil {
			return "", err
		}
	}
	return backup, replaceFile(cfg, want)
}

// leadingV1Include is how many leading bytes of cfg are v1 Pen's Include lines (today's form, or the
// unquoted or native-separator ones v1 also recognizes as its own).
func leadingV1Include(dir string, cfg []byte) int {
	path := filepath.Join(dir, "pen", "config")
	v1 := map[string]bool{"Include \"" + configPath(path) + "\"": true, "Include \"" + path + "\"": true, "Include " + path: true}
	n := 0
	for n < len(cfg) {
		line := cfg[n:]
		if i := bytes.IndexByte(line, '\n'); i >= 0 {
			line = line[:i+1]
		}
		if !v1[strings.TrimRight(string(line), "\r\n")] {
			break
		}
		n += len(line)
	}
	return n
}

// replaceFile writes through a symlinked config (dotfile managers link it) by replacing the link's target.
func replaceFile(path string, data []byte) error {
	if target, err := filepath.EvalSymlinks(path); err == nil {
		path = target
	}
	// A unique name beside the target: v1 Pen's .pen-tmp or another writer's file is never reused.
	f, err := os.CreateTemp(filepath.Dir(path), filepath.Base(path)+"."+state.SSHDirName()+"-tmp-*")
	if err != nil {
		return err
	}
	tmp := f.Name()
	_, werr := f.Write(data)
	if cerr := f.Close(); werr == nil {
		werr = cerr
	}
	if werr != nil {
		os.Remove(tmp)
		return werr
	}
	if err := state.Replace(tmp, path); err != nil {
		os.Remove(tmp)
		return err
	}
	return nil
}

// uninstallSSHConfig removes exactly the line installInclude added and the config pen wrote. The daemon's
// known_hosts beside it stays; goat2-pen leave or goat2-pen down owns that.
func uninstallSSHConfig(dir string) error {
	release, err := lockSSHConfig(dir)
	if err != nil {
		return err
	}
	defer release()
	cfg := filepath.Join(dir, "config")
	old, err := os.ReadFile(cfg)
	if err == nil {
		if rest, n := withoutOwnInclude(dir, old); n > 0 {
			if err := replaceFile(cfg, rest); err != nil {
				return err
			}
		}
	} else if !errors.Is(err, os.ErrNotExist) {
		return err
	}
	if err := os.Remove(filepath.Join(dir, state.SSHDirName(), "config")); err != nil && !errors.Is(err, os.ErrNotExist) {
		return err
	}
	return nil
}
