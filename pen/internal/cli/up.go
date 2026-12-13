package cli

import (
	"bufio"
	"context"
	"errors"
	"fmt"
	"io"
	"os"
	"os/exec"
	"os/signal"
	"slices"
	"strconv"
	"strings"
	"syscall"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/daemon"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/state"
)

const readyTimeout = 20 * time.Second

// RunUp creates the identity and mesh if needed and starts the daemon.
func RunUp(args []string, stdout, stderr io.Writer) int {
	fs := newFlags("up", stderr)
	var relayURLs multiFlag
	fs.Var(&relayURLs, "relay", "relay URL (https://...); repeat for several relays")
	name := fs.String("name", "", "this node's name")
	owner := fs.String("owner", "", "mesh owner name (only when initializing a new mesh)")
	foreground := fs.Bool("foreground", false, "run the daemon in this process")
	service := fs.Bool("service", false, "internal: for the systemd and launchd service and the Windows task's daemon; a start it refuses exits 0, so the caller cannot tell it failed")
	noService := fs.Bool("no-service", false, "never install a service (systemd, launchd or a Windows logon task)")
	spawnDaemon := fs.Bool("spawn-daemon", false, "internal: start the daemon detached, print its pid and exit")
	supervise := fs.Bool("supervise", false, "internal: the Windows logon task's action; runs the daemon and restarts it after a crash")
	zeroRelayAnon := fs.Bool("zero-relay-anonymous", true, "open zero relay uplinks while anonymous (until signed in)")
	defaultRelays := fs.Bool("default-relays", false, "when config.json has no relay and none was removed on purpose (goat2-pen relay rm), use this build's relays (also GOAT2_PEN_DEFAULT_RELAYS=1)")
	if _, err := parse(fs, args); err != nil {
		return 2
	}
	if !flagPassed(fs, "default-relays") {
		// GOAT's host sets the variable: a goat2-pen from before it ignores a variable but refuses an unknown flag.
		*defaultRelays = envBool(false, state.Env("DEFAULT_RELAYS"))
	}
	ownerSet := flagPassed(fs, "owner")
	if ownerSet && !mesh.ValidOwnerName(*owner) {
		return fail(stderr, fmt.Errorf("invalid --owner %q: must be 1 to 64 characters, non-empty, and contain no control characters", *owner))
	}
	st, err := openState()
	if err != nil {
		return fail(stderr, err)
	}
	if ownerSet {
		if _, err := mesh.Load(st); err == nil {
			return fail(stderr, errors.New("--owner can only be used when initializing a new mesh"))
		} else if !errors.Is(err, os.ErrNotExist) {
			return fail(stderr, err)
		}
	}
	// Service managers restart the process without the original command line.
	if (*service || *supervise || startedByService()) && !flagPassed(fs, "zero-relay-anonymous") {
		*zeroRelayAnon = serviceZeroRelay(st, *zeroRelayAnon)
	}
	if *spawnDaemon {
		return spawnDetached(st, stdout, stderr)
	}
	if !*foreground && !*supervise && taskTurnApplies() {
		// Before ending a goat2-pen down or answering from a running daemon: a goat2-pen down holding the turn
		// finishes first, and the service start below runs in this turn.
		release, err := taskTurn(st, "goat2-pen up", stderr)
		if err != nil {
			return fail(stderr, err)
		}
		defer release()
	}
	// refused ends a start goat2-pen up cannot make: the service exits 0, since its manager restarts
	// only a failure and nothing changes between restarts; everyone else sees the failure. The
	// Windows task's supervisor is a service start too.
	asService := *service || *supervise || startedByService()
	// The start this service start serves: the supervisor reads the id goat2-pen up wrote before it checks
	// anything, and hands it to the daemon it runs.
	req := os.Getenv(state.Env("START_REQUEST"))
	if *supervise {
		req = startRequestOf(st)
	}
	refused := func(err error) int {
		if (*foreground || *supervise) && asService {
			noteRefused(st, req, *supervise, err, stderr)
			return 0
		}
		return fail(stderr, err)
	}
	if *foreground || *supervise {
		// A service manager restarting the daemon after goat2-pen leave must not mint a new node.
		if _, err := os.Stat(st.Path(daemon.LeftMarker)); err == nil {
			return refused(errors.New("this node left its mesh; run goat2-pen up or goat2-pen join to start again"))
		}
	} else if err := os.Remove(st.Path(downMarker)); err != nil && !errors.Is(err, os.ErrNotExist) {
		// A person starting Pen ends a goat2-pen down, also when Pen then runs without the service.
		return fail(stderr, err)
	}
	// A person's goat2-pen up starts the node again: the left marker goes in the same state-lock hold that
	// makes the identity, so a resumed goat2-pen leave (FinishLeave) cannot delete the new node's files.
	leftMarker := daemon.LeftMarker
	if *foreground || *supervise {
		leftMarker = "" // a service start refuses on the marker above and never clears it
	}
	id, _, err := st.EnsureIdentityClearing(leftMarker)
	if err != nil {
		return fail(stderr, err)
	}
	cfg, err := startConfig(st, relayURLs, *name, *defaultRelays)
	if err != nil {
		return fail(stderr, err)
	}
	if err := daemon.CheckConfig(cfg); err != nil {
		return refused(err)
	}
	if _, err := mesh.Load(st); errors.Is(err, os.ErrNotExist) {
		if ownerSet {
			if _, err := mesh.FoundWithOwner(st, id, cfg.Name, *owner, time.Now().UnixMilli()); err != nil {
				return fail(stderr, err)
			}
		} else if _, err := mesh.FoundV(mesh.EpochShared, st, id, cfg.Name, time.Now().UnixMilli()); err != nil {
			return fail(stderr, err)
		}
	} else if err != nil {
		return fail(stderr, err)
	} else if ownerSet {
		return fail(stderr, errors.New("--owner can only be used when initializing a new mesh"))
	}

	// A running daemon keeps the policy it started with. Refuse before writing the marker, so this
	// command does not change the next start while telling the user nothing changed.
	if RequirePQ && !*foreground && !*supervise {
		var running daemon.Status
		if err := daemon.CallWithin(st, daemon.Request{Op: "status"}, &running, probeTimeout); err == nil {
			return fail(stderr, errors.New("--require-pq does not change a node that is already running; goat2-pen down, then goat2-pen --require-pq up"))
		}
	}
	if RequirePQ {
		if err := SavePQRequire(st); err != nil {
			return fail(stderr, err)
		}
	}
	if *foreground || *supervise {
		ApplySavedPQRequire(st)
	}
	noteRequire := func() {
		if RequirePQ {
			fmt.Fprintln(stderr, "goat2-pen: --require-pq: PQ_REQUIRED (classical sessions close 4400)")
		}
	}
	if *supervise {
		noteRequire()
		return runSupervised(st, stderr, req)
	}
	if *foreground {
		noteRequire()
		return runForeground(st, stderr, *zeroRelayAnon)
	}
	var s daemon.Status
	if err := daemon.CallWithin(st, daemon.Request{Op: "status"}, &s, probeTimeout); err == nil {
		if s.Name != cfg.Name {
			daemon.CallWithin(st, daemon.Request{Op: "name", Name: cfg.Name}, &s, opTimeout)
		}
		if s.Uplink == "replaced" || !sameRelays(s.Relays, cfg.RelayList()) {
			daemon.CallWithin(st, daemon.Request{Op: "reconnect"}, &s, opTimeout)
		}
		printStatus(stdout, s)
		return 0
	}
	mode := serviceMode(*noService, st)
	if mode == "none" {
		err = startDetachedWithZeroRelay(st, *zeroRelayAnon)
	} else {
		if err = st.WriteAtomic("zero-relay-anonymous", []byte(strconv.FormatBool(*zeroRelayAnon)), 0o600); err == nil {
			err = startService(mode, st)
		}
	}
	if err != nil {
		return fail(stderr, err)
	}
	if err := daemon.CallWithin(st, daemon.Request{Op: "status"}, &s, probeTimeout); err != nil {
		return fail(stderr, err)
	}
	printStatus(stdout, s)
	if note := startNote(mode, *noService); note != "" {
		fmt.Fprintln(stderr, note) // stderr: goat2-pen join and goat2-pen login discard goat2-pen up's stdout
	}
	noteRequire()
	return 0
}

// startedByService reports whether systemd (248 and later set SYSTEMD_EXEC_PID to the pid they
// started) or launchd (XPC_SERVICE_NAME is the job's label) started this process: units written
// before --service run plain --foreground and must not restart a refused start either.
func startedByService() bool {
	return os.Getenv("SYSTEMD_EXEC_PID") == strconv.Itoa(os.Getpid()) || os.Getenv("XPC_SERVICE_NAME") == launchdLabel
}

func printStatus(w io.Writer, s daemon.Status) {
	fmt.Fprintf(w, "node         %s (%s)\n", s.NodeID, s.Name)
	fmt.Fprintf(w, "fingerprint  %s\n", s.Fingerprint)
	for _, r := range s.Relays {
		fmt.Fprintf(w, "relay        %s (uplink %s)\n", r.URL, r.Uplink)
	}
	fmt.Fprintf(w, "mesh         %s, %d member(s)\n", s.MeshID, s.Members)
}

func runForeground(st *state.Store, stderr io.Writer, zeroRelayAnon bool) int {
	ctx, cancel := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer cancel()
	opt := daemonOptions(st)
	opt.ZeroRelayAnonymous = zeroRelayAnon
	if ready := readyFile(); ready != nil {
		opt.Ready = func() {
			ready.WriteString("ready\n")
			ready.Close()
		}
	}
	d, err := daemon.New(opt)
	if err != nil {
		return fail(stderr, err)
	}
	if err := d.Run(ctx); err != nil && !errors.Is(err, context.Canceled) {
		return fail(stderr, err)
	}
	return 0
}

// readyFile is the ready pipe the starting goat2-pen up handed down (fd 3, or a handle on Windows).
func readyFile() *os.File {
	n, err := strconv.ParseUint(os.Getenv(state.Env("READY_FD")), 10, 64)
	if err != nil {
		return nil
	}
	return os.NewFile(uintptr(n), "ready")
}

// startDetached starts the daemon through "goat2-pen up --spawn-daemon", which exits once the daemon runs, so the
// daemon is owned by init from the start and a kill of this command's process tree does not reach it.
// The ready pipe passes through to the daemon.
func startDetached(st *state.Store) error {
	return startDetachedWithZeroRelay(st, true) // goat2-pen up's default
}

func startDetachedWithZeroRelay(st *state.Store, zeroRelayAnon bool) error {
	exe, err := os.Executable()
	if err != nil {
		return err
	}
	logf, err := os.OpenFile(st.Path("daemon.log"), os.O_CREATE|os.O_WRONLY|os.O_APPEND, 0o600)
	if err != nil {
		return err
	}
	defer logf.Close()
	r, w, err := os.Pipe()
	if err != nil {
		return err
	}
	defer r.Close()
	var out []byte
	err = startDetachedCmd(func() *exec.Cmd {
		cmd := exec.Command(exe, "up", "--spawn-daemon")
		env := append(os.Environ(), state.HomeEnv()+"="+st.Dir)
		env = append(env, state.Env("ZERO_RELAY_ANONYMOUS")+"="+strconv.FormatBool(zeroRelayAnon))
		cmd.Env = WithPQEnv(env)
		cmd.Stderr = logf
		return cmd
	}, w, func(cmd *exec.Cmd) (err error) {
		out, err = cmd.Output()
		return err
	})
	w.Close()
	if err != nil {
		return fmt.Errorf("could not start the daemon (%v); see %s", err, st.Path("daemon.log"))
	}
	pid := strings.TrimSpace(string(out))
	line := make(chan string, 1)
	go func() {
		s, _ := bufio.NewReader(r).ReadString('\n')
		line <- s
	}()
	select {
	case s := <-line:
		if s != "ready\n" {
			return fmt.Errorf("the daemon (pid %s) exited during start; see %s", pid, st.Path("daemon.log"))
		}
	case <-time.After(readyTimeout):
		return fmt.Errorf("the daemon (pid %s) did not report ready within %v; see %s", pid, readyTimeout, st.Path("daemon.log"))
	}
	return nil
}

// spawnDetached is "goat2-pen up --spawn-daemon": it starts "goat2-pen up --foreground" in its own session with the
// inherited ready pipe, prints the daemon's pid and returns without waiting for it.
func spawnDetached(st *state.Store, stdout, stderr io.Writer) int {
	exe, err := os.Executable()
	if err != nil {
		return fail(stderr, err)
	}
	logf, err := os.OpenFile(st.Path("daemon.log"), os.O_CREATE|os.O_WRONLY|os.O_APPEND, 0o600)
	if err != nil {
		return fail(stderr, err)
	}
	defer logf.Close()
	ready := readyFile()
	if ready == nil {
		return fail(stderr, errors.New("--spawn-daemon needs the ready pipe goat2-pen up passes"))
	}
	var cmd *exec.Cmd
	err = startDetachedCmd(func() *exec.Cmd {
		cmd = exec.Command(exe, "up", "--foreground")
		if setting := os.Getenv(state.Env("ZERO_RELAY_ANONYMOUS")); setting != "" {
			cmd.Args = append(cmd.Args, "--zero-relay-anonymous="+setting)
		}
		cmd.Env = WithPQEnv(append(os.Environ(), state.HomeEnv()+"="+st.Dir))
		cmd.Stdout, cmd.Stderr = logf, logf
		return cmd
	}, ready, (*exec.Cmd).Start)
	if err != nil {
		return fail(stderr, err)
	}
	fmt.Fprintln(stdout, cmd.Process.Pid)
	if err := cmd.Process.Release(); err != nil {
		return fail(stderr, err)
	}
	return 0
}

// waitControl waits for a service-started daemon to answer on its control socket.
func waitControl(st *state.Store) error {
	deadline := taskNow().Add(readyTimeout)
	for {
		var s daemon.Status
		if err := daemon.CallWithin(st, daemon.Request{Op: "status"}, &s, probeTimeout); err == nil {
			return nil
		}
		if !taskNow().Before(deadline) {
			return fmt.Errorf("the goat2-pen service did not answer within %v", readyTimeout)
		}
		taskSleep(100 * time.Millisecond)
	}
}

// multiFlag collects a repeatable string flag.
type multiFlag []string

func (m *multiFlag) String() string     { return strings.Join(*m, ",") }
func (m *multiFlag) Set(v string) error { *m = append(*m, v); return nil }

func sameRelays(states []daemon.RelayState, want []string) bool {
	states = slices.DeleteFunc(slices.Clone(states), func(r daemon.RelayState) bool { return r.Source != "" })
	if len(states) != len(want) {
		return false
	}
	for i, r := range states {
		if r.URL != want[i] {
			return false
		}
	}
	return true
}

// serviceZeroRelay restores the setting selected when the service was installed.
func serviceZeroRelay(st *state.Store, fallback bool) bool {
	b, err := os.ReadFile(st.Path("zero-relay-anonymous"))
	if err != nil {
		return fallback
	}
	saved, err := strconv.ParseBool(strings.TrimSpace(string(b)))
	if err != nil {
		return fallback
	}
	return saved
}
