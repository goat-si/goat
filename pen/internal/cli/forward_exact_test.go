package cli

import (
	"bufio"
	"bytes"
	"context"
	"crypto/rand"
	"io"
	"net"
	"strconv"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
	"github.com/goat-si/goat/apps/pen/internal/state"
)

// echoService serves one echo connection after another on a local port and returns that port.
func echoService(t *testing.T) int {
	t.Helper()
	svc, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { svc.Close() })
	go func() {
		for {
			c, err := svc.Accept()
			if err != nil {
				return
			}
			go func() {
				io.Copy(c, c)
				c.Close()
			}()
		}
	}()
	return svc.Addr().(*net.TCPAddr).Port
}

// forwardEchoes runs goat2-pen forward with args on a listener of its own, waits for its forwarding line, checks
// that a connection to it reaches the echo service, then stops it and wants exit 0. The local port in args is
// what the listener is asked for (wantLocal); the test serves on a free port instead.
func forwardEchoes(t *testing.T, args []string, wantLocal int) string {
	t.Helper()
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	var errOut bytes.Buffer
	out, outW := io.Pipe()
	code := make(chan int, 1)
	go func() {
		code <- forwardCmd(ctx, args, nil, outW, &errOut, func(local int) (net.Listener, error) {
			if local != wantLocal {
				t.Errorf("%v: listened on local port %d; want %d", args, local, wantLocal)
			}
			return ln, nil
		})
		outW.Close()
	}()
	line, err := bufio.NewReader(out).ReadString('\n')
	if err != nil {
		ln.Close()
		got := <-code // the command has returned: nothing writes errOut any more
		t.Fatalf("%v: no forwarding line (%v); exit %d, stderr %q", args, err, got, errOut.String())
	}
	go io.Copy(io.Discard, out)
	c := dialTCP(t, ln.Addr().String())
	if _, err := c.Write([]byte("hi")); err != nil {
		t.Fatal(err)
	}
	reply := make([]byte, 2)
	if _, err := io.ReadFull(c, reply); err != nil || string(reply) != "hi" {
		t.Fatalf("%v: reply %q, %v; stderr %q", args, reply, err, errOut.String())
	}
	c.Close()
	cancel()
	if got := <-code; got != 0 {
		t.Fatalf("%v: exit %d, stderr %q; want 0", args, got, errOut.String())
	}
	return line
}

func TestForwardNodeAndNoiseForwardToExactlyThatMember(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	_, b := meshOfTwo(t, ctx, rs)
	am := memberOf(t, b, "a")
	t.Setenv("GOAT2_PEN_HOME", b.Dir)
	port := strconv.Itoa(echoService(t))
	for _, args := range [][]string{
		{"--node", am.NodeID, "--noise", am.NoisePub, "18080", port},
		// Flags may come after the ports, as for every goat2-pen forward flag.
		{"18080", port, "--node", am.NodeID, "--noise", am.NoisePub},
		{"--noise=" + am.NoisePub, "--node=" + am.NodeID, "18080", port},
	} {
		if line := forwardEchoes(t, args, 18080); !strings.Contains(line, "-> a:"+port) {
			t.Fatalf("%v: forwarding line %q; want it to name a:%s", args, line, port)
		}
	}
}

// The exact form takes a member by nodeId and Noise key text only. A name, a prefix, another key, a malformed value or
// a half-given identity is refused before the command listens or dials, and never falls back to a name lookup.
func TestForwardNodeRefusesAnythingButAnExactMemberBeforeListeningOrDialing(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	gone := "aaaaaaaaaaaaaaaaaaaaaaaaaa" // the shape of a node id that is not a member, used as a member's name
	_, b := meshNamed(t, ctx, rs, gone)
	named := memberOf(t, b, gone)
	url, dials := countingRelay(t)
	t.Setenv("GOAT2_PEN_HOME", b.Dir)
	t.Setenv("GOAT2_PEN_RELAYS", url)
	other := make([]byte, 32)
	rand.Read(other)
	otherKey := ident.B64.EncodeToString(other)
	const usage = "usage: goat2-pen forward --node <nodeId> --noise <noisePub> <localPort> <port>"
	for _, tc := range []struct {
		args []string
		code int
		want string
	}{
		{[]string{"--node", gone, "--noise", named.NoisePub, "18080", "22"}, 1, "is not a member"},
		{[]string{"--node", named.NodeID, "--noise", otherKey, "18080", "22"}, 1, "different Noise key"},
		{[]string{"--node", strings.ToUpper(named.NodeID), "--noise", named.NoisePub, "18080", "22"}, 1, "bad --node"},
		{[]string{"--node", named.NodeID[:8], "--noise", named.NoisePub, "18080", "22"}, 1, "bad --node"},
		{[]string{"--node", state.SSHAlias() + gone, "--noise", named.NoisePub, "18080", "22"}, 1, "bad --node"},
		{[]string{"--node", named.NodeID, "--noise", "not-a-key", "18080", "22"}, 1, "bad --noise"},
		{[]string{"--node", named.NodeID, "--noise", named.NoisePub + "=", "18080", "22"}, 1, "bad --noise"},
		{[]string{"--node", named.NodeID, "--noise", named.NoisePub, "18080", gone + ":22"}, 1, "takes <port> alone"},
		{[]string{"--node", named.NodeID, "--noise", named.NoisePub, "18080", "0"}, 1, "bad port"},
		{[]string{"--node", named.NodeID, "18080", "22"}, 2, usage},
		{[]string{"--noise", named.NoisePub, "18080", "22"}, 2, usage},
		{[]string{"--node", named.NodeID, "--noise", "", "18080", "22"}, 2, usage},
		{[]string{"--node", "", "--noise", "", "18080", gone + ":22"}, 2, usage},
		{[]string{"--node", named.NodeID, "--noise", named.NoisePub, "18080"}, 2, usage},
		{[]string{"--node", named.NodeID, "--noise", named.NoisePub, "18080", "22", "23"}, 2, usage},
		// A second --node or --noise is refused, never taken over the first, wherever it comes.
		{[]string{"--node", gone, "--noise", named.NoisePub, "18080", "22", "--node", named.NodeID}, 2, "given more than once"},
		{[]string{"--node", named.NodeID, "--noise", otherKey, "--noise", named.NoisePub, "18080", "22"}, 2, "given more than once"},
		{[]string{"--node", named.NodeID, "--noise", named.NoisePub, "--", "18080", "22", "--noise", otherKey}, 2, "given more than once"},
	} {
		var listened atomic.Bool
		var out, errOut bytes.Buffer
		code := forwardCmd(ctx, tc.args, nil, &out, &errOut, func(int) (net.Listener, error) {
			listened.Store(true)
			return nil, net.ErrClosed
		})
		if code != tc.code || !strings.Contains(errOut.String(), tc.want) {
			t.Errorf("%q: exit %d, stderr %q; want %d and %q", tc.args, code, errOut.String(), tc.code, tc.want)
		}
		if listened.Load() || out.Len() != 0 {
			t.Errorf("%q: the refused forward listened (stdout %q)", tc.args, out.String())
		}
	}
	if n := dials.Load(); n != 0 {
		t.Fatalf("a refused forward dialed %d time(s)", n)
	}
}

// The name form is unchanged: <localPort> <node>:<port> by name, nodeId, prefix or ssh alias, with its own usage line.
func TestForwardByNameStillForwardsAndKeepsItsUsage(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	_, b := meshOfTwo(t, ctx, rs)
	am := memberOf(t, b, "a")
	t.Setenv("GOAT2_PEN_HOME", b.Dir)
	port := strconv.Itoa(echoService(t))
	for _, node := range []string{"a", state.SSHAlias() + "a", am.NodeID, am.NodeID[:6]} {
		if line := forwardEchoes(t, []string{"18080", node + ":" + port}, 18080); !strings.Contains(line, "-> a:"+port) {
			t.Fatalf("%s: forwarding line %q; want it to name a:%s", node, line, port)
		}
	}
	for _, args := range [][]string{{"18080"}, {"18080", "a:" + port, "extra"}} {
		var errOut bytes.Buffer
		code := forwardCmd(ctx, args, nil, io.Discard, &errOut, func(int) (net.Listener, error) {
			t.Fatalf("%q: listened", args)
			return nil, nil
		})
		if code != 2 || !strings.Contains(errOut.String(), "usage: goat2-pen forward <localPort> <node>:<port>") {
			t.Fatalf("%q: exit %d, stderr %q; want 2 and the name form's usage", args, code, errOut.String())
		}
	}
}

// --stop-on-stdin-eof ties a forward to the program that started it: it stops (exit 0, listener closed) once its
// stdin ends, which happens when that program exits or dies, so a crashed parent never leaves it listening.
func TestForwardStopsWhenItsParentsStdinEnds(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	_, b := meshOfTwo(t, ctx, rs)
	am := memberOf(t, b, "a")
	t.Setenv("GOAT2_PEN_HOME", b.Dir)
	port := strconv.Itoa(echoService(t))
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	stdin, stdinW := io.Pipe()
	out, outW := io.Pipe()
	var errOut bytes.Buffer
	code := make(chan int, 1)
	args := []string{"--node", am.NodeID, "--noise", am.NoisePub, "--stop-on-stdin-eof", "18080", port}
	go func() {
		code <- forwardCmd(ctx, args, stdin, outW, &errOut, func(int) (net.Listener, error) { return ln, nil })
		outW.Close()
	}()
	if line, err := bufio.NewReader(out).ReadString('\n'); err != nil || !strings.HasPrefix(line, "forwarding "+ln.Addr().String()+" -> a:"+port) {
		ln.Close()
		t.Fatalf("no forwarding line (%q, %v); exit %d, stderr %q", line, err, <-code, errOut.String())
	}
	go io.Copy(io.Discard, out)
	stdinW.Close()
	select {
	case got := <-code:
		if got != 0 {
			t.Fatalf("exit %d after stdin ended, stderr %q; want 0", got, errOut.String())
		}
	case <-time.After(10 * time.Second):
		t.Fatal("the forward kept running after its stdin ended")
	}
	if c, err := net.DialTimeout("tcp", ln.Addr().String(), time.Second); err == nil {
		c.Close()
		t.Fatal("the forward's listener still accepts after it stopped")
	}
}
