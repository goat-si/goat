package cli

import (
	"bytes"
	"context"
	"errors"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"sync"
	"testing"

	"github.com/goat-si/goat/apps/pen/internal/daemon"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
	"github.com/goat-si/goat/apps/pen/internal/state"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// startNode runs a daemon for st against rs and returns once its uplink is registered.
func startNode(t *testing.T, ctx context.Context, rs *relaytest.Server, st *state.Store) {
	t.Helper()
	ready := make(chan struct{})
	d, err := daemon.New(daemon.Options{Store: st, HostKeyGlob: "none", KnownHosts: "none", Ready: func() { close(ready) }, Logf: t.Logf})
	if err != nil {
		t.Fatal(err)
	}
	done := make(chan error, 1)
	go func() { done <- d.Run(ctx) }()
	<-ready
	if err := rs.WaitOnline(ctx, d.NodeID()); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { d.Stop(); <-done })
}

func tmpStore(t *testing.T) *state.Store {
	dir, err := os.MkdirTemp(tmpRoot(), "pen")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { os.RemoveAll(dir) })
	st, err := state.OpenDir(dir)
	if err != nil {
		t.Fatal(err)
	}
	return st
}

// meshOfTwo runs members a (the founder) and b on rs and returns their state directories.
func meshOfTwo(t *testing.T, ctx context.Context, rs *relaytest.Server) (a, b *state.Store) {
	t.Helper()
	a = tmpStore(t)
	aid, _, _ := a.EnsureIdentity()
	a.SaveConfig(state.Config{Relay: rs.URL, Name: "a"})
	if _, err := mesh.Found(a, aid, "a", 1); err != nil {
		t.Fatal(err)
	}
	startNode(t, ctx, rs, a)
	var inv struct{ Token string }
	if err := daemon.Call(a, daemon.Request{Op: "invite", TTLMs: 60000}, &inv); err != nil {
		t.Fatal(err)
	}
	tok, _ := mesh.ParseToken(inv.Token)
	b = tmpStore(t)
	bid, _, _ := b.EnsureIdentity()
	b.SaveConfig(state.Config{Relay: rs.URL, Name: "b"})
	s, err := daemon.Join(ctx, b, bid, tok, "b")
	if err != nil {
		t.Fatal(err)
	}
	s.Save()
	startNode(t, ctx, rs, b)
	return a, b
}

func TestPipeEndsWith255WhenTheRemoteIsRevoked(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	_, b := meshOfTwo(t, ctx, rs)

	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer ln.Close()
	connected := make(chan struct{})
	go func() {
		c, err := ln.Accept()
		if err != nil {
			return
		}
		close(connected)
		io.Copy(c, c)
		c.Close()
	}()

	t.Setenv("GOAT2_PEN_HOME", b.Dir)
	in, keepOpen := io.Pipe()
	defer keepOpen.Close()
	Stdin = in
	defer func() { Stdin = os.Stdin }()
	var out, errOut bytes.Buffer
	code := make(chan int, 1)
	go func() { code <- RunPipe([]string{"a", strconv.Itoa(ln.Addr().(*net.TCPAddr).Port)}, &out, &errOut) }()
	<-connected
	var ls daemon.LsReply
	if err := daemon.Call(b, daemon.Request{Op: "ls"}, &ls); err != nil {
		t.Fatal(err)
	}
	var subject string
	for _, m := range ls.Members {
		if m.Name == "a" {
			subject = m.SignPub
		}
	}
	var res struct{ Results []daemon.PushResult }
	if err := daemon.Call(b, daemon.Request{Op: "revoke", Subject: subject}, &res); err != nil {
		t.Fatal(err)
	}
	if got := <-code; got != 255 || !strings.Contains(errOut.String(), "revoked") || strings.Count(errOut.String(), "\n") != 1 {
		t.Fatalf("pipe exit %d, stderr %q; want 255 and one line naming the revoke", got, errOut.String())
	}
}

type pipeTraceBuffer struct {
	mu         sync.Mutex
	out        bytes.Buffer
	rejection  string
	onRejected func()
}

func (b *pipeTraceBuffer) Write(p []byte) (int, error) {
	b.mu.Lock()
	defer b.mu.Unlock()
	if strings.Contains(string(p), b.rejection) {
		b.onRejected()
	}
	return b.out.Write(p)
}

func (b *pipeTraceBuffer) String() string {
	b.mu.Lock()
	defer b.mu.Unlock()
	return b.out.String()
}

func TestPipeTraceOnPinnedRelaysNamesTheWinnerAndTheFirstByte(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	_, b := meshOfTwo(t, ctx, rs)
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer ln.Close()
	go func() {
		c, err := ln.Accept()
		if err != nil {
			return
		}
		c.Write([]byte("SSH-2.0-test\r\n"))
		io.Copy(io.Discard, c)
		c.Close()
	}()
	rejecting := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
		w.WriteHeader(http.StatusServiceUnavailable)
	}))
	defer rejecting.Close()
	deadURL := rejecting.URL
	// Let the losing dial be traced before the real relay can finish its handshake.
	release := rs.HoldForwarding()
	defer release()
	errOut := pipeTraceBuffer{rejection: "relay=" + deadURL + " failed", onRejected: release}

	t.Setenv("GOAT2_PEN_HOME", b.Dir)
	t.Setenv("GOAT2_PEN_TRACE", "1")
	t.Setenv("GOAT2_PEN_RELAYS", deadURL+" "+rs.URL)
	Stdin = strings.NewReader("")
	defer func() { Stdin = os.Stdin }()
	var out bytes.Buffer
	if code := RunPipe([]string{"a", strconv.Itoa(ln.Addr().(*net.TCPAddr).Port)}, &out, &errOut); code != 0 {
		t.Fatalf("pipe exit %d: %s", code, errOut.String())
	}
	if out.String() != "SSH-2.0-test\r\n" {
		t.Fatalf("pipe output %q", out.String())
	}
	trace := errOut.String()
	for _, want := range []string{"relay=" + deadURL + " failed", "relay=" + rs.URL + " winner", "relay=" + rs.URL + " confirmed", "relay=" + rs.URL + " first-byte"} {
		if !strings.Contains(trace, want) {
			t.Fatalf("trace lacks %q:\n%s", want, trace)
		}
	}
}

// ssh on Windows runs ProxyCommand without a shell, so the state directory comes as --home.
func TestPipeHomeFlagPicksTheStateDirectoryOverPEN_HOME(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	_, b := meshOfTwo(t, ctx, rs)
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer ln.Close()
	go func() {
		c, err := ln.Accept()
		if err != nil {
			return
		}
		c.Write([]byte("SSH-2.0-test\r\n"))
		io.Copy(io.Discard, c)
		c.Close()
	}()
	t.Setenv("GOAT2_PEN_HOME", t.TempDir()) // an empty state directory: pipe would fail from here
	Stdin = strings.NewReader("")
	defer func() { Stdin = os.Stdin }()
	var out, errOut bytes.Buffer
	if code := RunPipe([]string{"--home", b.Dir, "a", strconv.Itoa(ln.Addr().(*net.TCPAddr).Port)}, &out, &errOut); code != 0 {
		t.Fatalf("pipe exit %d: %s", code, errOut.String())
	}
	if out.String() != "SSH-2.0-test\r\n" {
		t.Fatalf("pipe output %q", out.String())
	}
}

// Win32-OpenSSH puts the host name into ProxyCommand's command line unquoted and starts it without
// a shell, so a name with spaces arrives as several arguments after the node.
func TestPipeReadsNoFlagAfterTheNodeSoAHostNameCannotNameAStateDirectory(t *testing.T) {
	t.Setenv("GOAT2_PEN_HOME", t.TempDir())
	elsewhere := filepath.Join(t.TempDir(), "elsewhere")
	var out, errOut bytes.Buffer
	if code := RunPipe([]string{"pen-a", "--home", elsewhere, "22"}, &out, &errOut); code != 255 {
		t.Fatalf("pipe exit %d, want 255: %s", code, errOut.String())
	}
	if !strings.Contains(errOut.String(), "usage: goat2-pen pipe") {
		t.Fatalf("pipe said %q, want its usage", errOut.String())
	}
	if _, err := os.Stat(elsewhere); !errors.Is(err, os.ErrNotExist) {
		t.Fatalf("pipe opened %s as its state directory (stat: %v)", elsewhere, err)
	}
}

func TestOpenServiceErrDistinguishesConfirmedVsUnconfirmed4429(t *testing.T) {
	m := mesh.Member{Name: "cc-01"}
	err4429 := &relay.CloseError{Code: wire.CodeCaps}

	unconfirmed := openServiceErr(err4429, m, "goat2", false).Error()
	if strings.Contains(unconfirmed, "busy delivering other streams") {
		t.Fatalf("unconfirmed 4429 misreported as service delivery cap: %q", unconfirmed)
	}
	if !strings.Contains(unconfirmed, "4429") || !strings.Contains(unconfirmed, "cc-01") {
		t.Fatalf("unconfirmed 4429 missing node/code: %q", unconfirmed)
	}

	confirmed := openServiceErr(err4429, m, "goat2", true).Error()
	if !strings.Contains(confirmed, "busy delivering other streams to goat2 (4429)") {
		t.Fatalf("confirmed 4429 = %q, want service delivery busy message", confirmed)
	}
}
