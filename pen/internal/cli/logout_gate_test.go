package cli

import (
	"context"
	"errors"
	"io"
	"os"
	"strings"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/daemon"
	"github.com/goat-si/goat/apps/pen/internal/login"
	"github.com/goat-si/goat/apps/pen/internal/logintest"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
	"github.com/goat-si/goat/apps/pen/internal/state"
)

// startGatedNode runs a daemon on st as the host's Pen supervisor does (gate on) and returns its stop.
func startGatedNode(t *testing.T, ctx context.Context, st *state.Store) (stop func()) {
	t.Helper()
	ready := make(chan struct{})
	d, err := daemon.New(daemon.Options{Store: st, HostKeyGlob: "none", KnownHosts: "none", ZeroRelayAnonymous: true, MDNSDisabled: true,
		ReachEvery: 20 * time.Millisecond, Ready: func() { close(ready) }, Logf: t.Logf})
	if err != nil {
		t.Fatal(err)
	}
	done := make(chan error, 1)
	go func() { done <- d.Run(ctx) }()
	<-ready
	var once bool
	stop = func() {
		if !once {
			once = true
			d.Stop()
			<-done
		}
	}
	t.Cleanup(stop)
	return stop
}

// gatedLogin signs a fresh node in with goat2-pen login, its daemon gated.
func gatedLogin(t *testing.T, ctx context.Context, rs *relaytest.Server) (st *state.Store, nodeID string, stop *func()) {
	t.Helper()
	f := logintest.New()
	f.MinPoll = 0
	f.AutoApprove = &login.Account{Sub: "1001", Email: "me@example.com"}
	f.Start()
	t.Cleanup(f.Close)
	loginSeams(t, ctx, rs)
	stop = new(func())
	startDaemon = func(st *state.Store, _ bool, _ io.Writer) error {
		var s daemon.Status
		if daemon.Call(st, daemon.Request{Op: "status"}, &s) == nil {
			return nil
		}
		*stop = startGatedNode(t, ctx, st)
		return nil
	}
	st = tmpStore(t)
	t.Setenv("GOAT2_PEN_HOME", st.Dir)
	var out, errOut strings.Builder
	if code := RunLogin([]string{"--login-url", f.URL, "--relay", rs.URL, "--name", "solo", "--yes", "--no-service"}, &out, &errOut); code != 0 {
		t.Fatalf("login: %s", errOut.String())
	}
	var ds daemon.Status
	if err := daemon.Call(st, daemon.Request{Op: "status"}, &ds); err != nil {
		t.Fatal(err)
	}
	if err := rs.WaitOnline(ctx, ds.NodeID); err != nil {
		t.Fatal(err)
	}
	return st, ds.NodeID, stop
}

func signedOutFiles(t *testing.T, st *state.Store) {
	t.Helper()
	for _, name := range []string{"account_state.json", "entitlement.token", loginFile} {
		if _, err := os.Stat(st.Path(name)); !errors.Is(err, os.ErrNotExist) {
			t.Fatalf("goat2-pen logout left %s (%v)", name, err)
		}
	}
}

// goat2-pen logout signs the daemon out too: its account goes, and a solo node (nobody is meant to
// reach it) leaves the relay. Before, it removed login.json only and the daemon kept both, and the relay.
func TestLogoutSignsTheDaemonOutAndASoloGatedNodeLeavesTheRelay(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), time.Minute) // bounds every wait on ctx
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	st, nodeID, _ := gatedLogin(t, ctx, rs)
	var out, errOut strings.Builder
	if code := RunLogout(nil, &out, &errOut); code != 0 {
		t.Fatalf("logout: %s", errOut.String())
	}
	signedOutFiles(t, st)
	offRelay(t, rs, nodeID, "the signed-out solo node stayed on the relay")
	if ls := lsOf(t, st); len(ls.Members) != 1 {
		t.Fatalf("the logout changed the mesh: %d members", len(ls.Members))
	}
}

// uplinkOf is the daemon's uplink state on st ("signed-out" or "anonymous" while the gate holds it).
func uplinkOf(t *testing.T, st *state.Store) string {
	t.Helper()
	var s daemon.Status
	if err := daemon.Call(st, daemon.Request{Op: "status"}, &s); err != nil {
		t.Fatal(err)
	}
	return s.Uplink
}

// offRelay waits, bounded, until the relay no longer holds nodeID's uplink (a stopped daemon's socket ends there
// a moment after the daemon itself).
func offRelay(t *testing.T, rs *relaytest.Server, nodeID, what string) {
	t.Helper()
	deadline := time.Now().Add(10 * time.Second)
	for rs.Online(nodeID) {
		if time.Now().After(deadline) {
			t.Fatal(what)
		}
		time.Sleep(10 * time.Millisecond)
	}
}

// With no daemon running, goat2-pen logout leaves a sign-out request; the next start honours it before any uplink.
func TestLogoutWithNoDaemonRunningSignsTheDaemonOutAtItsNextStart(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), time.Minute) // bounds every wait on ctx
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	st, nodeID, stop := gatedLogin(t, ctx, rs)
	(*stop)()
	offRelay(t, rs, nodeID, "the stopped daemon stayed on the relay")
	var out, errOut strings.Builder
	if code := RunLogout(nil, &out, &errOut); code != 0 {
		t.Fatalf("logout: %s", errOut.String())
	}
	if !strings.Contains(out.String(), "signs out as soon as one runs") {
		t.Fatalf("logout output: %s", out.String())
	}
	if _, err := os.Stat(st.Path(loginFile)); !errors.Is(err, os.ErrNotExist) {
		t.Fatalf("login.json left: %v", err)
	}
	startGatedNode(t, ctx, st)
	if u := uplinkOf(t, st); u != "signed-out" {
		t.Fatalf("the next start came up %q, want signed out", u)
	}
	signedOutFiles(t, st)
	if _, err := os.Stat(st.Path("signout.pending")); !errors.Is(err, os.ErrNotExist) {
		t.Fatalf("the honoured request stayed: %v", err)
	}
	if rs.Online(nodeID) {
		t.Fatal("the signed-out solo node is on the relay")
	}
}

// Review r1 P1: a daemon loads its account in New, before Run takes daemon.lock and opens its socket. A logout that
// finds no socket in that window must still sign that daemon out before its first uplink.
func TestLogoutWhileTheDaemonIsStartingSignsItOutBeforeItsFirstUplink(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), time.Minute) // bounds every wait on ctx
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	st, nodeID, stop := gatedLogin(t, ctx, rs)
	(*stop)()
	offRelay(t, rs, nodeID, "the stopped daemon stayed on the relay")
	ready := make(chan struct{})
	d, err := daemon.New(daemon.Options{Store: st, HostKeyGlob: "none", KnownHosts: "none", ZeroRelayAnonymous: true, MDNSDisabled: true,
		ReachEvery: 20 * time.Millisecond, Ready: func() { close(ready) }, Logf: t.Logf})
	if err != nil {
		t.Fatal(err)
	}
	// The account is loaded; the socket does not exist yet.
	var out, errOut strings.Builder
	if code := RunLogout(nil, &out, &errOut); code != 0 {
		t.Fatalf("logout: %s", errOut.String())
	}
	done := make(chan error, 1)
	go func() { done <- d.Run(ctx) }()
	t.Cleanup(func() { d.Stop(); <-done })
	<-ready
	if u := uplinkOf(t, st); u != "signed-out" {
		t.Fatalf("the starting daemon came up %q with the account it loaded before the logout", u)
	}
	signedOutFiles(t, st)
	if rs.Online(nodeID) {
		t.Fatal("the signed-out solo node is on the relay")
	}
}
