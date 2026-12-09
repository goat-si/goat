package cli

import (
	"bytes"
	"errors"
	"io"
	"os"
	"path/filepath"
	"slices"
	"strconv"
	"strings"
	"testing"

	"github.com/goat-si/goat/apps/pen/internal/daemon"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relays"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
	"github.com/goat-si/goat/apps/pen/internal/state"
)

func TestUpAsTheServiceAfterLeaveExitsZeroWithoutANewIdentityOrMesh(t *testing.T) {
	dir := t.TempDir()
	t.Setenv("GOAT2_PEN_HOME", dir)
	st, err := state.OpenDir(dir)
	if err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(st.Path(daemon.LeftMarker), nil, 0o600); err != nil {
		t.Fatal(err)
	}
	var out, errOut bytes.Buffer
	if code := RunUp([]string{"--foreground", "--service"}, &out, &errOut); code != 0 {
		t.Fatalf("exit %d (%s); a service restart after leave must not loop", code, errOut.String())
	}
	if code := RunUp([]string{"--foreground"}, &out, &errOut); code == 0 {
		t.Fatal("goat2-pen up --foreground after leave exited 0 for a person or another supervisor")
	}
	if _, err := st.LoadIdentity(); !errors.Is(err, os.ErrNotExist) {
		t.Fatalf("a new identity was created after leave: %v", err)
	}
	if _, err := os.Stat(st.Path("mesh.json")); !errors.Is(err, os.ErrNotExist) {
		t.Fatal("a new mesh was founded after leave")
	}
}

func TestNoServiceDaemonIsNotAChildOfTheCommandThatStartedIt(t *testing.T) {
	rs := relaytest.New()
	defer rs.Close()
	st := tmpStore(t)
	t.Setenv("GOAT2_PEN_TEST_MAIN", "1")
	t.Setenv("GOAT2_PEN_HOME", st.Dir)
	t.Setenv("GOAT2_PEN_SERVICE", "none")
	t.Setenv("GOAT2_PEN_HOSTKEYS", "none")
	t.Setenv("GOAT2_PEN_SSH_DIR", filepath.Join(st.Dir, "ssh"))
	var out, errOut bytes.Buffer
	code := RunUp([]string{"--no-service", "--relay", rs.URL, "--name", "t"}, &out, &errOut)
	t.Cleanup(func() { RunDown(nil, io.Discard, io.Discard) })
	if code != 0 {
		t.Fatalf("goat2-pen up exit %d: %s", code, errOut.String())
	}
	var s daemon.Status
	if err := daemon.Call(st, daemon.Request{Op: "status"}, &s); err != nil {
		t.Fatal(err)
	}
	if got := parentPID(s.PID); got == strconv.Itoa(os.Getpid()) {
		t.Fatalf("daemon %d is still a child of the goat2-pen up that started it (ppid %s)", s.PID, got)
	}
}

// #2864: the first goat2-pen up founds a mesh of the shared epoch (ADR-0026), whose record space is shared out
// by admission lineage.
func TestTheFirstPenUpFoundsAMeshOfTheSharedEpoch(t *testing.T) {
	rs := relaytest.New()
	defer rs.Close()
	st := tmpStore(t)
	t.Setenv("GOAT2_PEN_TEST_MAIN", "1")
	t.Setenv("GOAT2_PEN_HOME", st.Dir)
	t.Setenv("GOAT2_PEN_SERVICE", "none")
	t.Setenv("GOAT2_PEN_HOSTKEYS", "none")
	t.Setenv("GOAT2_PEN_SSH_DIR", filepath.Join(st.Dir, "ssh"))
	var out, errOut bytes.Buffer
	if code := RunUp([]string{"--no-service", "--relay", rs.URL, "--name", "t"}, &out, &errOut); code != 0 {
		t.Fatalf("goat2-pen up exit %d: %s", code, errOut.String())
	}
	t.Cleanup(func() { RunDown(nil, io.Discard, io.Discard) })
	s, err := mesh.Load(st)
	if err != nil {
		t.Fatal(err)
	}
	if !s.Shared() {
		t.Fatal("goat2-pen up founded a version 1 mesh")
	}
}

func TestDownReturnsOnlyOnceTheDaemonHasExited(t *testing.T) {
	rs := relaytest.New()
	defer rs.Close()
	st := tmpStore(t)
	t.Setenv("GOAT2_PEN_TEST_MAIN", "1")
	t.Setenv("GOAT2_PEN_HOME", st.Dir)
	t.Setenv("GOAT2_PEN_SERVICE", "none")
	t.Setenv("GOAT2_PEN_HOSTKEYS", "none")
	t.Setenv("GOAT2_PEN_SSH_DIR", filepath.Join(st.Dir, "ssh"))
	var out, errOut bytes.Buffer
	if code := RunUp([]string{"--no-service", "--relay", rs.URL, "--name", "t"}, &out, &errOut); code != 0 {
		t.Fatalf("goat2-pen up exit %d: %s", code, errOut.String())
	}
	t.Cleanup(func() { RunDown(nil, io.Discard, io.Discard) })
	var s daemon.Status
	if err := daemon.Call(st, daemon.Request{Op: "status"}, &s); err != nil {
		t.Fatal(err)
	}
	if code := RunDown(nil, io.Discard, &errOut); code != 0 {
		t.Fatalf("goat2-pen down exit %d: %s", code, errOut.String())
	}
	// Scripts remove or replace the state directory and the binary right after goat2-pen down.
	if running(s.PID) {
		t.Fatalf("goat2-pen down returned while daemon %d was still running", s.PID)
	}
}

// goat2-pen down with no node running still records the person's intent, so a supervisor that is about to start the
// node again (GOAT's host, between stopping an older node and starting its own) leaves it down.
func TestDownWithNothingRunningLeavesTheDownMarker(t *testing.T) {
	st := tmpStore(t)
	t.Setenv("GOAT2_PEN_HOME", st.Dir)
	t.Setenv("GOAT2_PEN_SERVICE", "none")
	var out, errOut bytes.Buffer
	if code := RunDown(nil, &out, &errOut); code != 0 {
		t.Fatalf("goat2-pen down exit %d: %s", code, errOut.String())
	}
	if _, err := os.Stat(st.Path(downMarker)); err != nil {
		t.Fatalf("no down marker after goat2-pen down with nothing running (%v); said %q", err, out.String())
	}
}

// storeWithRelay is a founded node whose config.json names relay, as an older pen could write it.
func storeWithRelay(t *testing.T, relay string) *state.Store {
	t.Helper()
	st := tmpStore(t)
	id, _, err := st.EnsureIdentity()
	if err != nil {
		t.Fatal(err)
	}
	if err := st.SaveConfig(state.Config{Relay: relay, Name: "t"}); err != nil {
		t.Fatal(err)
	}
	if _, err := mesh.Found(st, id, "t", 1); err != nil {
		t.Fatal(err)
	}
	return st
}

// A relay list the daemon refuses is a reason goat2-pen up must print, not a service that never answers.
func TestUpWithAStoredRelayTheDaemonRefusesPrintsWhyAndStartsNothing(t *testing.T) {
	st := storeWithRelay(t, "http://relay.example.com")
	t.Setenv("GOAT2_PEN_TEST_MAIN", "1")
	t.Setenv("GOAT2_PEN_HOME", st.Dir)
	t.Setenv("GOAT2_PEN_SERVICE", "none")
	var out, errOut bytes.Buffer
	code := RunUp([]string{"--no-service"}, &out, &errOut)
	t.Cleanup(func() { RunDown(nil, io.Discard, io.Discard) })
	if code == 0 || !strings.Contains(errOut.String(), "cannot be used") {
		t.Fatalf("goat2-pen up exit %d: %q; want the relay refusal", code, errOut.String())
	}
	var s daemon.Status
	if err := daemon.Call(st, daemon.Request{Op: "status"}, &s); err == nil {
		t.Fatal("a daemon runs with a relay list it refuses")
	}
}

// The service runs goat2-pen up --foreground --service and restarts it on a non-zero exit (systemd
// Restart=on-failure, launchd SuccessfulExit=false); a configuration it refuses would restart forever.
func TestUpAsTheServiceWithARefusedRelayListExitsZeroWithTheReason(t *testing.T) {
	st := storeWithRelay(t, "http://relay.example.com")
	t.Setenv("GOAT2_PEN_HOME", st.Dir)
	var out, errOut bytes.Buffer
	if code := RunUp([]string{"--foreground", "--service"}, &out, &errOut); code != 0 || !strings.Contains(errOut.String(), "cannot be used") {
		t.Fatalf("exit %d: %q; want 0 and the refusal", code, errOut.String())
	}
}

// A person's goat2-pen up ends a goat2-pen down even when Pen then runs without the service, so a later sign-in
// starts the task again.
func TestUpClearsTheDownRecordAlsoWithoutTheService(t *testing.T) {
	rs := relaytest.New()
	defer rs.Close()
	st := tmpStore(t)
	t.Setenv("GOAT2_PEN_TEST_MAIN", "1")
	t.Setenv("GOAT2_PEN_HOME", st.Dir)
	t.Setenv("GOAT2_PEN_HOSTKEYS", "none")
	t.Setenv("GOAT2_PEN_SSH_DIR", filepath.Join(st.Dir, "ssh"))
	if err := st.WriteAtomic(downMarker, nil, 0o600); err != nil {
		t.Fatal(err)
	}
	var out, errOut bytes.Buffer
	code := RunUp([]string{"--no-service", "--relay", rs.URL, "--name", "t"}, &out, &errOut)
	t.Cleanup(func() { RunDown(nil, io.Discard, io.Discard) })
	if code != 0 {
		t.Fatalf("goat2-pen up exit %d: %s", code, errOut.String())
	}
	if _, err := os.Stat(st.Path(downMarker)); !errors.Is(err, os.ErrNotExist) {
		t.Fatalf("the down record survived goat2-pen up: %v", err)
	}
}

// A person or another supervisor running goat2-pen up --foreground must not read a refused start as success.
func TestUpForegroundWithARefusedRelayListFails(t *testing.T) {
	t.Setenv("SYSTEMD_EXEC_PID", "")
	t.Setenv("XPC_SERVICE_NAME", "")
	for _, relay := range []string{"http://relay.example.com", "ftp://relay.example.com"} {
		st := storeWithRelay(t, relay)
		t.Setenv("GOAT2_PEN_HOME", st.Dir)
		var out, errOut bytes.Buffer
		if code := RunUp([]string{"--foreground"}, &out, &errOut); code == 0 {
			t.Fatalf("relay %q: exit 0 (%q); want a failure", relay, errOut.String())
		}
	}
}

func TestUpStartsCleanlyWithZeroRelays(t *testing.T) {
	st := tmpStore(t)
	t.Setenv("GOAT2_PEN_TEST_MAIN", "1")
	t.Setenv("GOAT2_PEN_HOME", st.Dir)
	t.Setenv("GOAT2_PEN_SERVICE", "none")
	t.Setenv("GOAT2_PEN_HOSTKEYS", "none")
	t.Setenv("GOAT2_PEN_SSH_DIR", filepath.Join(st.Dir, "ssh"))
	t.Cleanup(func() { RunDown(nil, io.Discard, io.Discard) })

	var out, errOut bytes.Buffer
	if code := RunUp([]string{"--no-service", "--name", "direct-only"}, &out, &errOut); code != 0 {
		t.Fatalf("goat2-pen up without relay exit %d: %s", code, errOut.String())
	}
	var s daemon.Status
	if err := daemon.Call(st, daemon.Request{Op: "status"}, &s); err != nil {
		t.Fatalf("status on zero-relay daemon: %v", err)
	}
	if s.Name != "direct-only" || s.Relay != "" || len(s.Relays) != 0 {
		t.Fatalf("zero-relay status = %+v, want name direct-only and empty relays", s)
	}
}

// A unit written before --service runs plain goat2-pen up --foreground. Started by systemd (which sets
// SYSTEMD_EXEC_PID to the pid it started) or by launchd (XPC_SERVICE_NAME is the job's label), a
// refused start still exits 0 so an upgraded machine does not restart it every 2 s; a shell that
// only inherited systemd's variable does not count.
func TestUpForegroundStartedByAServiceManagerExitsZeroOnARefusedRelayList(t *testing.T) {
	for _, c := range []struct {
		pid, label string
		want       bool
	}{
		{strconv.Itoa(os.Getpid()), "", true},
		{"", launchdLabel, true},
		{strconv.Itoa(os.Getpid() + 1), "com.apple.Terminal", false},
	} {
		st := storeWithRelay(t, "http://relay.example.com")
		t.Setenv("GOAT2_PEN_HOME", st.Dir)
		t.Setenv("SYSTEMD_EXEC_PID", c.pid)
		t.Setenv("XPC_SERVICE_NAME", c.label)
		var out, errOut bytes.Buffer
		if code := RunUp([]string{"--foreground"}, &out, &errOut); (code == 0) != c.want {
			t.Fatalf("SYSTEMD_EXEC_PID=%q XPC_SERVICE_NAME=%q: exit %d, want exit 0 %v", c.pid, c.label, code, c.want)
		}
	}
}

// The service files run the service invocation, so a refused configuration stops them instead of looping.
func TestTheServiceFilesRunTheServiceInvocation(t *testing.T) {
	for name, tmpl := range map[string]string{"pen.service": "../../install/pen.service", "si.goat.pen.plist": "../../install/si.goat.pen.plist"} {
		b, err := os.ReadFile(tmpl)
		if err != nil {
			t.Fatal(err)
		}
		if !strings.Contains(string(b), "--service") {
			t.Fatalf("%s does not pass --service", name)
		}
	}
}

// After the service stopped on a refused relay list, goat2-pen up --relay with a usable relay starts the node.
func TestUpWithAUsableRelayRecoversAfterTheServiceStoppedOnARefusedOne(t *testing.T) {
	rs := relaytest.New()
	defer rs.Close()
	st := storeWithRelay(t, "http://relay.example.com")
	t.Setenv("GOAT2_PEN_TEST_MAIN", "1")
	t.Setenv("GOAT2_PEN_HOME", st.Dir)
	t.Setenv("GOAT2_PEN_SERVICE", "none")
	t.Setenv("GOAT2_PEN_HOSTKEYS", "none")
	t.Setenv("GOAT2_PEN_SSH_DIR", filepath.Join(st.Dir, "ssh"))
	var out, errOut bytes.Buffer
	if code := RunUp([]string{"--foreground", "--service"}, &out, &errOut); code != 0 {
		t.Fatalf("service start exit %d: %s", code, errOut.String())
	}
	code := RunUp([]string{"--no-service", "--relay", rs.URL}, &out, &errOut)
	t.Cleanup(func() { RunDown(nil, io.Discard, io.Discard) })
	if code != 0 {
		t.Fatalf("goat2-pen up --relay exit %d: %s", code, errOut.String())
	}
	var s daemon.Status
	if err := daemon.Call(st, daemon.Request{Op: "status"}, &s); err != nil {
		t.Fatalf("no daemon after goat2-pen up --relay: %v", err)
	}
}

func TestDaemonOptionsWiresZeroRelayAnonymousAndPushRevoker(t *testing.T) {
	st := tmpStore(t)
	if _, _, err := st.EnsureIdentity(); err != nil {
		t.Fatal(err)
	}

	// Defaults: the anonymous relay gate is on (as goat2-pen up's flag and the host's supervisor), OnPushRevoke off.
	t.Setenv(state.Env("ZERO_RELAY_ANONYMOUS"), "")
	t.Setenv("PEN_ZERO_RELAY_ANONYMOUS", "")
	t.Setenv(state.Env("PUSH_URL"), "")
	opt := daemonOptions(st)
	if !opt.ZeroRelayAnonymous {
		t.Fatal("ZeroRelayAnonymous defaulted to false")
	}
	if opt.OnPushRevoke != nil {
		t.Fatal("OnPushRevoke defaulted to non-nil")
	}

	// The channel env turns the gate off only when it says so, and PUSH_URL wires OnPushRevoke.
	t.Setenv(state.Env("ZERO_RELAY_ANONYMOUS"), "0")
	t.Setenv(state.Env("PUSH_URL"), "https://push.example.com")
	opt = daemonOptions(st)
	if opt.ZeroRelayAnonymous {
		t.Fatal("ZERO_RELAY_ANONYMOUS=0 left the gate on")
	}
	t.Setenv(state.Env("ZERO_RELAY_ANONYMOUS"), "junk")
	if !daemonOptions(st).ZeroRelayAnonymous {
		t.Fatal("an unreadable ZERO_RELAY_ANONYMOUS turned the gate off")
	}
	if opt.OnPushRevoke == nil {
		t.Fatal("OnPushRevoke not wired from PUSH_URL")
	}

	// The fallback PEN_ZERO_RELAY_ANONYMOUS is read too.
	t.Setenv(state.Env("ZERO_RELAY_ANONYMOUS"), "")
	t.Setenv("PEN_ZERO_RELAY_ANONYMOUS", "false")
	opt = daemonOptions(st)
	if opt.ZeroRelayAnonymous {
		t.Fatal("PEN_ZERO_RELAY_ANONYMOUS=false left the gate on")
	}
}

func TestServiceRestoresExplicitZeroRelaySetting(t *testing.T) {
	st := tmpStore(t)
	if !serviceZeroRelay(st, true) {
		t.Fatal("anonymous default lost")
	}
	for _, value := range []bool{true, false} {
		if err := st.WriteAtomic("zero-relay-anonymous", []byte(strconv.FormatBool(value)), 0o600); err != nil {
			t.Fatal(err)
		}
		if got := serviceZeroRelay(st, !value); got != value {
			t.Fatalf("got %v want %v", got, value)
		}
	}
}

func TestDaemonOptionsWiresRelayRecoveryToThisBuildsRelays(t *testing.T) {
	st := tmpStore(t)
	t.Setenv(state.Env("RELAY_RECOVERY"), "")
	opt := daemonOptions(st)
	if opt.FallbackRelays == nil || !slices.Equal(opt.FallbackRelays(), relays.List()) {
		t.Fatal("relay recovery is not wired to this build's relay list by default")
	}
	t.Setenv(state.Env("RELAY_RECOVERY"), "off")
	if daemonOptions(st).FallbackRelays != nil {
		t.Fatal("RELAY_RECOVERY=off left relay recovery on")
	}
}

func TestUpComparesOnlyTheConfiguredRelaysWithConfig(t *testing.T) {
	states := []daemon.RelayState{{URL: "https://a.example", Uplink: "connecting"}, {URL: "https://b.example", Uplink: "up", Source: "learned"}}
	if !sameRelays(states, []string{"https://a.example"}) {
		t.Fatal("a learned relay made goat2-pen up think the relays changed")
	}
	if sameRelays(states, []string{"https://a.example", "https://b.example"}) {
		t.Fatal("a learned relay counted as configured")
	}
}

// P0 2026-12-09 (fresh install NoPath): the host's start (GOAT2_PEN_DEFAULT_RELAYS=1, a variable so an older goat2-pen
// still starts) gives a fresh node this build's relays, and while the zero-relay gate holds a signed-out node's uplinks
// its status still lists them, with the gate as the uplink.
func TestAHostStartGivesAFreshNodeTheChannelRelaysHeldWhileSignedOut(t *testing.T) {
	st := tmpStore(t)
	t.Setenv("GOAT2_PEN_TEST_MAIN", "1")
	t.Setenv("GOAT2_PEN_HOME", st.Dir)
	t.Setenv("GOAT2_PEN_SERVICE", "none")
	t.Setenv("GOAT2_PEN_HOSTKEYS", "none")
	t.Setenv("GOAT2_PEN_SSH_DIR", filepath.Join(st.Dir, "ssh"))
	t.Setenv("GOAT2_PEN_ZERO_RELAY_ANONYMOUS", "")
	t.Setenv("PEN_ZERO_RELAY_ANONYMOUS", "")
	t.Setenv(state.Env("DEFAULT_RELAYS"), "1")
	t.Cleanup(func() { RunDown(nil, io.Discard, io.Discard) })

	var out, errOut bytes.Buffer
	if code := RunUp([]string{"--no-service", "--name", "fresh"}, &out, &errOut); code != 0 {
		t.Fatalf("goat2-pen up exit %d: %s", code, errOut.String())
	}
	saved, err := st.LoadConfig()
	if err != nil {
		t.Fatal(err)
	}
	if !slices.Equal(saved.RelayList(), relays.List()) {
		t.Fatalf("config.json relays %v, want this build's %v", saved.RelayList(), relays.List())
	}
	var s daemon.Status
	if err := daemon.Call(st, daemon.Request{Op: "status"}, &s); err != nil {
		t.Fatal(err)
	}
	var urls []string
	for _, r := range s.Relays {
		urls = append(urls, r.URL)
		if r.Uplink != "anonymous" {
			t.Fatalf("relay %s uplink %q, want anonymous (signed out, gated)", r.URL, r.Uplink)
		}
	}
	if !slices.Equal(urls, relays.List()) || s.Uplink != "anonymous" {
		t.Fatalf("status relays %v uplink %q, want %v and anonymous", urls, s.Uplink, relays.List())
	}
}
