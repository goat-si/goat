//go:build unix

package cli

import (
	"context"
	"io"
	"net"
	"os"
	"os/exec"
	"strconv"
	"strings"
	"syscall"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/relaytest"
)

// A goat2-pen pipe whose output nobody can read any more (the program that started it was killed: an ssh ended with
// SIGKILL, a host that crashed) ends its session and exits, even while its stdin stays open and the service at the
// other end never closes. Before, such a pipe was reparented to init and lingered until the far end gave up.
func TestPipeExitsWhenNothingReadsItsOutput(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	_, b := meshOfTwo(t, ctx, rs)
	const greeting, sent = "hello from a", 1024
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer ln.Close()
	serverGot := make(chan struct{})
	hold := make(chan struct{})
	defer close(hold)
	go func() {
		c, err := ln.Accept()
		if err != nil {
			return
		}
		defer c.Close()
		c.Write([]byte(greeting))
		io.ReadFull(c, make([]byte, sent))
		close(serverGot)
		<-hold // the service never closes on its own
	}()

	exe, err := os.Executable()
	if err != nil {
		t.Fatal(err)
	}
	cmd := exec.Command(exe, "pipe", "a", strconv.Itoa(ln.Addr().(*net.TCPAddr).Port))
	// The child gets none of the GOAT host's runtime variables this test may run under (AGENTS.md self-hosting).
	var env []string
	for _, kv := range os.Environ() {
		if !strings.HasPrefix(kv, "GOAT2_") && !strings.HasPrefix(kv, "GOAT_") && !strings.HasPrefix(kv, "ELECTRON_RUN_AS_NODE=") {
			env = append(env, kv)
		}
	}
	cmd.Env = append(env, "GOAT2_PEN_TEST_MAIN=1", "GOAT2_PEN_HOME="+b.Dir)
	stdin, err := cmd.StdinPipe()
	if err != nil {
		t.Fatal(err)
	}
	defer stdin.Close() // stays open until the end: the pipe must not need its EOF
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	errOut := newLockedBuffer()
	cmd.Stderr = errOut
	if err := cmd.Start(); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { cmd.Process.Kill() })

	// The pipe proves it runs and spliced: the greeting arrives, and the server gets its bytes.
	got := make([]byte, len(greeting))
	greeted := make(chan error, 1)
	go func() {
		_, err := io.ReadFull(stdout, got)
		greeted <- err
	}()
	select {
	case err := <-greeted:
		if err != nil || string(got) != greeting {
			t.Fatalf("pipe wrote %q (%v), want %q; stderr %q", got, err, greeting, errOut.String())
		}
	case <-time.After(10 * time.Second):
		t.Fatalf("pipe wrote nothing in 10s; stderr %q", errOut.String())
	}
	if _, err := stdin.Write(make([]byte, sent)); err != nil {
		t.Fatal(err)
	}
	select {
	case <-serverGot:
	case <-time.After(10 * time.Second):
		t.Fatalf("the server never got the pipe's %d bytes; stderr %q", sent, errOut.String())
	}

	// Only now is the deadline armed: the reader of the pipe's output goes away, as when its parent is killed.
	exited := make(chan error, 1)
	stdout.Close()
	go func() { exited <- cmd.Wait() }()
	select {
	case <-exited:
	case <-time.After(5 * time.Second):
		t.Fatalf("pipe still runs 5s after nothing reads its output; stderr %q", errOut.String())
	}
	if ws, ok := cmd.ProcessState.Sys().(syscall.WaitStatus); ok && ws.Signaled() {
		t.Fatalf("pipe was killed by %v instead of ending its session; stderr %q", ws.Signal(), errOut.String())
	}
	if !strings.Contains(errOut.String(), "nothing reads") {
		t.Fatalf("pipe did not say why it ended; stderr %q", errOut.String())
	}
	wantTraffic(t, "b's count for a after the pipe ended", trafficOf(t, b, "a"), len(greeting), sent)
}
