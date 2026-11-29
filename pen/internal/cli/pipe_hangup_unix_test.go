//go:build unix

package cli

import (
	"context"
	"io"
	"net"
	"os"
	"os/exec"
	"os/signal"
	"strconv"
	"strings"
	"syscall"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/relaytest"
)

// OpenSSH ends a ProxyCommand that is still running with SIGHUP (openssh-portable sshconnect.c:304-312 @ V_10_5_P1).
// A goat2-pen pipe ended that way still sends its last traffic report, so a session shorter than the report interval
// counts on the dialing machine (owner must-fix 2026-11-29, docs/measure/pen-relay.md Limits).
func TestPipeEndedBySIGHUPReportsItsBytes(t *testing.T) {
	if signal.Ignored(syscall.SIGHUP) {
		// The child would inherit the ignore (go test run under nohup) and rightly keep running.
		t.Skip("this test process ignores SIGHUP (nohup), so its child would too")
	}
	pipeChildReportsAfter(t, false, syscall.SIGHUP)
}

// A pipe started with SIGHUP ignored (nohup) keeps ignoring it, and still reports when it is stopped.
func TestPipeUnderNohupIgnoresSIGHUPAndReportsOnSIGTERM(t *testing.T) {
	pipeChildReportsAfter(t, true, syscall.SIGHUP, syscall.SIGTERM)
}

// pipeChildReportsAfter runs goat2-pen pipe as a child, the way ssh runs a ProxyCommand, moves bytes both ways, sends
// sigs (all but the last must leave it running), and checks it ended its session and both nodes count the bytes.
func pipeChildReportsAfter(t *testing.T, nohup bool, sigs ...syscall.Signal) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a, b := meshOfTwo(t, ctx, rs)
	const greeting, sent = "hello from a", 4096
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer ln.Close()
	serverGot := make(chan struct{})
	go func() {
		c, err := ln.Accept()
		if err != nil {
			return
		}
		defer c.Close()
		c.Write([]byte(greeting))
		io.ReadFull(c, make([]byte, sent))
		close(serverGot)
		io.Copy(io.Discard, c)
	}()

	exe, err := os.Executable()
	if err != nil {
		t.Fatal(err)
	}
	args := []string{exe, "pipe", "a", strconv.Itoa(ln.Addr().(*net.TCPAddr).Port)}
	if nohup {
		path, err := exec.LookPath("nohup")
		if err != nil {
			t.Skip("no nohup on this machine")
		}
		args = append([]string{path}, args...)
	}
	cmd := exec.Command(args[0], args[1:]...)
	cmd.Env = append(os.Environ(), "GOAT2_PEN_TEST_MAIN=1", "GOAT2_PEN_HOME="+b.Dir)
	stdin, err := cmd.StdinPipe()
	if err != nil {
		t.Fatal(err)
	}
	defer stdin.Close()
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	errOut := newLockedBuffer()
	cmd.Stderr = errOut
	if err := cmd.Start(); err != nil {
		t.Fatal(err)
	}
	// Wait closes stdout, so it runs only after the reads below are done.
	readDone := make(chan struct{})
	exited := make(chan error, 1)
	go func() {
		<-readDone
		exited <- cmd.Wait()
	}()
	t.Cleanup(func() { cmd.Process.Kill() })

	got := make([]byte, len(greeting))
	greeted := make(chan error, 1)
	go func() {
		_, err := io.ReadFull(stdout, got)
		greeted <- err
	}()
	select {
	case err := <-greeted:
		if err != nil || string(got) != greeting {
			cmd.Process.Kill()
			io.Copy(io.Discard, stdout)
			close(readDone)
			<-exited
			t.Fatalf("pipe wrote %q (%v), want %q; stderr %q", got, err, greeting, errOut.String())
		}
	case <-time.After(10 * time.Second):
		cmd.Process.Kill()
		<-greeted
		close(readDone)
		<-exited
		t.Fatalf("pipe wrote nothing in 10s; stderr %q", errOut.String())
	}
	// The greeting arrived, so the pipe has set up its signal handling (before it opened the session).
	go func() {
		io.Copy(io.Discard, stdout)
		close(readDone)
	}()
	if _, err := stdin.Write(make([]byte, sent)); err != nil {
		t.Fatal(err)
	}
	select {
	case <-serverGot:
	case <-time.After(10 * time.Second):
		t.Fatalf("the server never got the pipe's %d bytes; stderr %q", sent, errOut.String())
	}
	for i, sig := range sigs {
		if err := cmd.Process.Signal(sig); err != nil {
			t.Fatal(err)
		}
		if i < len(sigs)-1 {
			select {
			case <-exited:
				t.Fatalf("pipe ended on %v; stderr %q", sig, errOut.String())
			case <-time.After(500 * time.Millisecond):
			}
		}
	}
	select {
	case <-exited:
	case <-time.After(10 * time.Second):
		t.Fatalf("pipe still runs 10s after %v; stderr %q", sigs[len(sigs)-1], errOut.String())
	}
	if ws, ok := cmd.ProcessState.Sys().(syscall.WaitStatus); ok && ws.Signaled() {
		t.Fatalf("pipe was killed by %v instead of ending its session; stderr %q", ws.Signal(), errOut.String())
	}
	// A stopped pipe exits 255 with its reason; a child built with -race reports races on stderr and must have none.
	if strings.Contains(errOut.String(), "WARNING: DATA RACE") {
		t.Fatalf("the pipe child reported a data race; stderr %q", errOut.String())
	}
	wantTraffic(t, "b's count for a after the pipe stopped", trafficOf(t, b, "a"), len(greeting), sent)
	wantTraffic(t, "a's count for b (accepted session)", trafficOf(t, a, "b"), sent, len(greeting))
}
