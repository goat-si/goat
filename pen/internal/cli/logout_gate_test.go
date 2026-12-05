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
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	st, nodeID, _ := gatedLogin(t, ctx, rs)
	var out, errOut strings.Builder
	if code := RunLogout(nil, &out, &errOut); code != 0 {
		t.Fatalf("logout: %s", errOut.String())
	}
	signedOutFiles(t, st)
	deadline := time.Now().Add(10 * time.Second)
	for rs.Online(nodeID) {
		if time.Now().After(deadline) {
			t.Fatal("the signed-out solo node stayed on the relay")
		}
		time.Sleep(10 * time.Millisecond)
	}
	if ls := lsOf(t, st); len(ls.Members) != 1 {
		t.Fatalf("the logout changed the mesh: %d members", len(ls.Members))
	}
}

// With no daemon running, goat2-pen logout clears the daemon's account files, so its next start is signed out.
func TestLogoutWithNoDaemonRunningClearsTheDaemonsAccount(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	st, _, stop := gatedLogin(t, ctx, rs)
	(*stop)()
	var out, errOut strings.Builder
	if code := RunLogout(nil, &out, &errOut); code != 0 {
		t.Fatalf("logout: %s", errOut.String())
	}
	signedOutFiles(t, st)
}
