// Package cli implements the pen verbs.
package cli

import (
	"context"
	"errors"
	"flag"
	"fmt"
	"io"
	"os"
	"os/signal"
	"path/filepath"
	"strings"
	"syscall"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/daemon"
	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relays"
	"github.com/goat-si/goat/apps/pen/internal/state"
)

// Stdin is what pipe reads (a variable so tests can feed it).
var Stdin io.Reader = os.Stdin

// sessionStopSignals are the signals that end a pipe or forward the way Ctrl-C does, so it still sends its last
// traffic report. SIGHUP is one of them: OpenSSH ends a ProxyCommand that is still running with SIGHUP
// (openssh-portable sshconnect.c:304-312 @ V_10_5_P1), and a closing terminal ends a forward with it. A process
// started with SIGHUP ignored (nohup) keeps ignoring it: Notify would replace the inherited ignore. (Windows never
// delivers SIGHUP; listing it is harmless.)
func sessionStopSignals() []os.Signal {
	sigs := []os.Signal{os.Interrupt, syscall.SIGTERM}
	if !signal.Ignored(syscall.SIGHUP) {
		sigs = append(sigs, syscall.SIGHUP)
	}
	return sigs
}

// Version is set by main.
var Version = "dev"

// ServiceUnit, LaunchdPlist and TaskXML are the service templates main embeds.
var ServiceUnit, LaunchdPlist, TaskXML string

func fail(stderr io.Writer, err error) int {
	fmt.Fprintln(stderr, "pen:", err)
	return 1
}

// Bounds on what goat2-pen up, goat2-pen down and goat2-pen leave wait for, so a daemon or service manager that stops
// answering cannot hold them (or the Windows task turn they may hold): a status or stop request on the
// control socket, an operation that may reach other members (leave, rename, reconnect), and one run of
// schtasks, systemctl or launchctl. probeTimeout is a variable for tests.
var probeTimeout = 2 * time.Second

// leaveTimeout is how long goat2-pen leave waits for the daemon's leave (a variable for tests).
var leaveTimeout = opTimeout

const (
	opTimeout      = time.Minute
	commandTimeout = 15 * time.Second
)

func newFlags(name string, stderr io.Writer) *flag.FlagSet {
	fs := flag.NewFlagSet("pen "+name, flag.ContinueOnError)
	fs.SetOutput(stderr)
	return fs
}

// parse parses flags that may come before or after positional arguments.
func parse(fs *flag.FlagSet, args []string) ([]string, error) {
	var pos []string
	for {
		if err := fs.Parse(args); err != nil {
			return nil, err
		}
		args = fs.Args()
		if len(args) == 0 {
			return pos, nil
		}
		if args[0] == "--" {
			return append(pos, args[1:]...), nil
		}
		pos = append(pos, args[0])
		args = args[1:]
	}
}

// flagPassed reports whether name was explicitly set on fs (even to its zero value, e.g. --owner "").
func flagPassed(fs *flag.FlagSet, name string) bool {
	passed := false
	fs.Visit(func(f *flag.Flag) {
		if f.Name == name {
			passed = true
		}
	})
	return passed
}

func openState() (*state.Store, error) { return state.Open() }

// defaultName derives a node name from the host name.
func defaultName() string {
	h, _ := os.Hostname()
	return nodeNameFromHost(h)
}

// nodeNameFromHost maps a host name to a node name. Over 32 bytes, a dotted name loses whole DNS labels from its end
// ("ip-172-16-255-2.us-west-2.compute.internal" -> "ip-172-16-255-2.us-west-2", #5611), never half a word; a single
// long label is cut at 32. Trailing separators left by either cut are dropped.
func nodeNameFromHost(h string) string {
	h = strings.ToLower(strings.TrimSuffix(strings.ToLower(h), ".local"))
	var b strings.Builder
	for _, c := range h {
		switch {
		case c >= 'a' && c <= 'z' || c >= '0' && c <= '9' || c == '-' || c == '_' || c == '.':
			b.WriteRune(c)
		default:
			b.WriteRune('-')
		}
	}
	n := strings.TrimLeft(b.String(), "-_.")
	if len(n) > 32 {
		cut := n[:32]
		if n[32] != '.' {
			if i := strings.LastIndexByte(cut, '.'); i > 0 {
				cut = cut[:i]
			}
		}
		n = strings.TrimRight(cut, "-_.")
	}
	if !ident.ValidName(n) {
		return "node"
	}
	return n
}

// envBool reads the first of names that holds a boolean word; def when none does.
func envBool(def bool, names ...string) bool {
	for _, name := range names {
		v := strings.ToLower(strings.TrimSpace(os.Getenv(name)))
		switch v {
		case "1", "true", "yes", "on":
			return true
		case "0", "false", "no", "off":
			return false
		}
	}
	return def
}

// daemonOptions builds the daemon options from the environment.
func daemonOptions(st *state.Store) daemon.Options {
	// GOAT2_PEN_SSH_USER overrides the published SSH login name; "none" publishes none.
	opt := daemon.Options{Store: st, HostKeyGlob: os.Getenv(state.Env("HOSTKEYS")), SSHUser: os.Getenv(state.Env("SSH_USER"))}
	opt.DirectListen, opt.DirectPrivatePeersOnly = directListen(os.Getenv(state.Env("DIRECT")))
	// "tailnet" starts in tailnet mode: listeners on the Tailscale addresses only, at the default port, no mDNS.
	if strings.EqualFold(strings.TrimSpace(os.Getenv(state.Env("DIRECT"))), daemon.DirectModeTailnet) {
		opt.DirectMode = daemon.DirectModeTailnet
	}
	// What op direct.set opens when GOAT2_PEN_DIRECT says off.
	opt.DirectLAN = fmt.Sprintf(":%d", DefaultDirectPort())
	// GOAT2_PEN_DIRECT_ADDRS adds stable IP addresses (comma separated, e.g. a fixed LAN address) to the addrs record.
	for _, a := range strings.Split(os.Getenv(state.Env("DIRECT_ADDRS")), ",") {
		if a = strings.TrimSpace(a); a != "" {
			opt.DirectAddrs = append(opt.DirectAddrs, a)
		}
	}
	if d := os.Getenv(state.Env("SSH_DIR")); d != "" {
		opt.KnownHosts = filepath.Join(d, "known_hosts")
	}
	// The zero-relay gate (anonymous nodes nobody is meant to reach hold no relay uplink until signed in, Part 10) is
	// on unless GOAT2_PEN_ZERO_RELAY_ANONYMOUS (or PEN_ZERO_RELAY_ANONYMOUS) turns it off: the same default as
	// goat2-pen up's --zero-relay-anonymous and the host's Pen supervisor.
	opt.ZeroRelayAnonymous = envBool(true, state.Env("ZERO_RELAY_ANONYMOUS"), "PEN_ZERO_RELAY_ANONYMOUS")
	opt.StrictRelayEntitlement = envBool(false, state.Env("STRICT_RELAY_ENTITLEMENT"))
	// GOAT2_PEN_PUSH_URL wires signed remote push device revocation on delete/logout/revoke.
	if pushURL := strings.TrimSpace(os.Getenv(state.Env("PUSH_URL"))); pushURL != "" && st != nil {
		if id, err := st.LoadIdentity(); err == nil {
			if revoker, rerr := daemon.NewHTTPPushRevoker(pushURL, id, nil); rerr == nil {
				opt.OnPushRevoke = revoker
			} else {
				opt.OnPushRevoke = func(context.Context, string, []string) error { return rerr }
			}
		}
	}
	// Relay recovery (daemon relayrecovery.go): a node whose relays were retired while it slept falls back to, and learns,
	// this build's relays (the list a phone may dial). GOAT2_PEN_RELAY_RECOVERY=off turns it off.
	if envBool(true, state.Env("RELAY_RECOVERY")) {
		opt.FallbackRelays = relays.List
	}
	opt.OnView = refreshSSHConfig
	return opt
}

// DefaultDirectPort is the direct listener's port when GOAT2_PEN_DIRECT is unset (contract "Direct listener"): 47021
// for release, 47022 for Dev, so the two channels' nodes on one machine each get one.
func DefaultDirectPort() int {
	if state.Channel == "dev" {
		return 47022
	}
	return 47021
}

// directListen reads GOAT2_PEN_DIRECT: "lan" or "on" listens on every interface at DefaultDirectPort and admits peers
// from private networks only (privateOnly); unset, blank, "off", "none", "false" or "0" runs no listener (owner decision
// 2026-12-07: connections on this network stay off until the person turns them on; docs/design/pen-lan-off.md); any
// other value is the address to listen on, admitting any peer. "tailnet" runs no wildcard listener here: the daemon
// listens on the Tailscale addresses only (Options.DirectMode). The host's switch (Settings › Machines) sets "off",
// "tailnet" or "lan" when it starts Pen and changes it live with op direct.set, also for a Pen a service unit started.
// On Windows the daemon never listens beyond loopback (relay only).
func directListen(v string) (addr string, privateOnly bool) {
	v = strings.TrimSpace(v)
	switch strings.ToLower(v) {
	case "lan", "on":
		return fmt.Sprintf(":%d", DefaultDirectPort()), true
	case "", "off", "none", "false", "0", "tailnet":
		return "", false
	}
	return v, false
}

func knownHostsPath() string {
	if d := os.Getenv(state.Env("SSH_DIR")); d != "" {
		return filepath.Join(d, "known_hosts")
	}
	p, _ := daemon.DefaultKnownHosts()
	return p
}

// localView reads the mesh view from disk (no daemon needed).
func localView(st *state.Store) (*mesh.View, error) {
	s, err := mesh.Load(st)
	if errors.Is(err, os.ErrNotExist) {
		return nil, errors.New("no mesh here yet; run goat2-pen login, goat2-pen join <token>, or goat2-pen up")
	}
	if err != nil {
		return nil, err
	}
	return s.View(), nil
}

func short(nodeID string) string {
	if len(nodeID) > 8 {
		return nodeID[:8]
	}
	return nodeID
}
