package daemon

import (
	"bufio"
	"context"
	"encoding/binary"
	"encoding/json"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
)

// dialClient is a program's end of op service.dial: frames out, raw bytes in.
type dialClient struct {
	c     net.Conn
	r     *bufio.Reader
	reply map[string]string
}

func dialLine(m mesh.Member, name string) string {
	b, _ := json.Marshal(map[string]string{"op": "service.dial", "nodeId": m.NodeID, "noisePub": m.NoisePub, "name": name})
	return string(b) + "\n"
}

// serviceDial sends the request (and extra, in the same write) and reads the answer line.
func serviceDial(t *testing.T, n *node, line string, extra []byte) *dialClient {
	t.Helper()
	c, err := net.Dial("unix", SocketPath(n.st))
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { c.Close() })
	if _, err := c.Write(append([]byte(line), extra...)); err != nil {
		t.Fatal(err)
	}
	c.SetReadDeadline(time.Now().Add(20 * time.Second))
	r := bufio.NewReader(c)
	ans, err := r.ReadBytes('\n')
	if err != nil {
		t.Fatalf("no answer to %s: %v", line, err)
	}
	c.SetReadDeadline(time.Time{})
	dc := &dialClient{c: c, r: r}
	if err := json.Unmarshal(ans, &dc.reply); err != nil {
		t.Fatalf("answer %q: %v", ans, err)
	}
	return dc
}

func frame(p []byte) []byte {
	out := make([]byte, 4+len(p))
	binary.BigEndian.PutUint32(out, uint32(len(p)))
	copy(out[4:], p)
	return out
}

func (dc *dialClient) send(t *testing.T, p string) {
	t.Helper()
	if _, err := dc.c.Write(frame([]byte(p))); err != nil {
		t.Fatal(err)
	}
}

func (dc *dialClient) fin(t *testing.T) {
	t.Helper()
	if _, err := dc.c.Write(frame(nil)); err != nil {
		t.Fatal(err)
	}
}

// readN reads exactly n stream bytes within 10 s.
func (dc *dialClient) readN(t *testing.T, n int) string {
	t.Helper()
	dc.c.SetReadDeadline(time.Now().Add(10 * time.Second))
	defer dc.c.SetReadDeadline(time.Time{})
	b := make([]byte, n)
	if _, err := io.ReadFull(dc.r, b); err != nil {
		t.Fatalf("reading %d stream bytes: %v", n, err)
	}
	return string(b)
}

// ended waits until the stream's socket ends (EOF or an error) within d.
func (dc *dialClient) ended(t *testing.T, d time.Duration) {
	t.Helper()
	dc.c.SetReadDeadline(time.Now().Add(d))
	if _, err := io.Copy(io.Discard, dc.r); err != nil {
		if ne, ok := err.(net.Error); ok && ne.Timeout() {
			t.Fatalf("the stream did not end within %v", d)
		}
	}
}

// dialSessions counts n's live service.dial sessions.
func dialSessions(n *node) int {
	n.d.mu.Lock()
	defer n.d.mu.Unlock()
	c := 0
	for _, l := range n.d.sessions {
		if l.dial {
			c++
		}
	}
	return c
}

func waitFor(t *testing.T, d time.Duration, what string, ok func() bool) {
	t.Helper()
	// discipline-allow: test-fixed-sleep bounded poll step of waitFor; no deadline is under test
	for deadline := time.Now().Add(d); !ok(); time.Sleep(20 * time.Millisecond) {
		if time.Now().After(deadline) {
			t.Fatal(what)
		}
	}
}

// trafficOf is n's 24-hour count with the member named peer on path url.
func trafficOf(t *testing.T, n *node, peer, url string) (in, out uint64) {
	for _, m := range n.ls(t).Members {
		if m.Name == peer && m.Traffic24h != nil {
			for _, r := range m.Traffic24h.Relays {
				if r.URL == url {
					return r.In, r.Out
				}
			}
		}
	}
	return 0, 0
}

// A service stream opened through the node carries bytes both ways, answers the member's exact identity and the path
// line the pipe writes, ends cleanly on both FINs, and is counted by both nodes under the path it won.
func TestServiceDialCarriesAStreamAndCountsItAtBothEnds(t *testing.T) {
	for _, direct := range []bool{false, true} {
		name := "relay"
		if direct {
			name = "direct"
		}
		t.Run(name, func(t *testing.T) {
			ctx, cancel := context.WithCancel(context.Background())
			defer cancel()
			rs := relaytest.New()
			defer rs.Close()
			var a *node
			if direct {
				dialLoopback.Store(true)
				defer dialLoopback.Store(false)
				st := shortDir(t)
				id := identity(t, st, rs.URL, "a")
				if _, err := mesh.Found(st, id, "a", 1); err != nil {
					t.Fatal(err)
				}
				a = startWith(t, ctx, rs, st, func(o *Options) {
					o.DirectListen = "127.0.0.1:0"
					o.DirectAddrs = []string{"127.0.0.1"}
					o.InterfaceAddrs = noInterfaces
				})
			} else {
				a = founder(t, ctx, rs, "a", nil)
			}
			b := joiner(t, ctx, rs, a.invite(t, time.Minute), "b")
			if direct {
				waitFor(t, 5*time.Second, "b never saw a's direct address", func() bool { return len(memberNamed(t, b, "a").Addrs) == 1 })
			}
			key := newKey(t)
			p := newProgram(t, "goat2", key)
			p.serve()
			register(t, a, "goat2", p.port(), key)
			am := memberNamed(t, b, "a")
			dc := serviceDial(t, b, dialLine(am, "goat2"), nil)
			wantPath, wantURL := "pen-path v1 relay "+rs.URL, rs.URL
			if direct {
				wantPath, wantURL = "pen-path v1 direct lan", "direct"
			}
			if dc.reply["t"] != "ready" || dc.reply["nodeId"] != am.NodeID || dc.reply["noisePub"] != am.NoisePub || dc.reply["path"] != wantPath {
				t.Fatalf("answer %v, want ready for %s with %q", dc.reply, am.NodeID, wantPath)
			}
			dc.send(t, "hel")
			dc.send(t, "lo")
			if got := dc.readN(t, 5); got != "hello" {
				t.Fatalf("echo %q", got)
			}
			dc.fin(t)
			dc.ended(t, 5*time.Second)
			waitFor(t, 5*time.Second, "the stream's session stayed registered", func() bool { return dialSessions(b) == 0 })
			waitFor(t, 5*time.Second, "the dialing node did not count 5 bytes each way under the path that won", func() bool {
				in, out := trafficOf(t, b, "a", wantURL)
				return in == 5 && out == 5
			})
			waitFor(t, 5*time.Second, "the member did not count 5 bytes each way", func() bool {
				in, out := trafficOf(t, a, "b", wantURL)
				return in == 5 && out == 5
			})
			if n := len(b.d.dialSlots); n != 0 {
				t.Fatalf("%d service stream slots still held", n)
			}
		})
	}
}

// Bytes a program sends right behind its request, before the answer, are the stream's first bytes.
func TestServiceDialKeepsBytesSentBeforeTheAnswer(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a := founder(t, ctx, rs, "a", nil)
	b := joiner(t, ctx, rs, a.invite(t, time.Minute), "b")
	key := newKey(t)
	p := newProgram(t, "goat2", key)
	p.serve()
	register(t, a, "goat2", p.port(), key)
	early := append(frame([]byte("early")), frame(nil)...)
	dc := serviceDial(t, b, dialLine(memberNamed(t, b, "a"), "goat2"), early)
	if dc.reply["t"] != "ready" {
		t.Fatalf("answer %v", dc.reply)
	}
	if got := dc.readN(t, 5); got != "early" {
		t.Fatalf("echo %q", got)
	}
	dc.ended(t, 5*time.Second)
}

// Only the exact member is dialed: another Noise key or an unknown node is refused, malformed requests fail plainly,
// and none of them reaches the member's program.
func TestServiceDialRefusesAnythingButTheExactMember(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a := founder(t, ctx, rs, "a", nil)
	b := joiner(t, ctx, rs, a.invite(t, time.Minute), "b")
	key := newKey(t)
	p := newProgram(t, "goat2", key)
	p.serve()
	register(t, a, "goat2", p.port(), key)
	am := memberNamed(t, b, "a")
	other := am
	other.NoisePub = ident.B64.EncodeToString(newKey(t))
	unknown := am
	unknown.NodeID = strings.Repeat("a", 26)
	for _, tc := range []struct {
		what, line, t string
	}{
		{"another noise key", dialLine(other, "goat2"), "refused"},
		{"an unknown node", dialLine(unknown, "goat2"), "refused"},
		{"a bad service name", dialLine(am, "Pen"), ""},
		{"a bad node id", `{"op":"service.dial","nodeId":"x","noisePub":"` + am.NoisePub + `","name":"goat2"}` + "\n", ""},
		{"a bad noise key", `{"op":"service.dial","nodeId":"` + am.NodeID + `","noisePub":"short","name":"goat2"}` + "\n", ""},
	} {
		dc := serviceDial(t, b, tc.line, nil)
		if dc.reply["t"] != tc.t || dc.reply["error"] == "" {
			t.Errorf("%s: answer %v, want t %q with an error", tc.what, dc.reply, tc.t)
		}
		dc.ended(t, 5*time.Second)
	}
	if n := p.accepts.Load(); n != 0 {
		t.Fatalf("the program was reached %d times", n)
	}
	if n := dialSessions(b); n != 0 {
		t.Fatalf("%d sessions registered", n)
	}
}

// A member with no program for the service answers the handshake, so the stream opens and then ends (as the pipe's
// does after its ready line); a member that is offline fails the dial with {"t":"failed"}.
func TestServiceDialWithNoProgramEndsAndOfflineFails(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a := founder(t, ctx, rs, "a", nil)
	b := joiner(t, ctx, rs, a.invite(t, time.Minute), "b")
	am := memberNamed(t, b, "a")
	dc := serviceDial(t, b, dialLine(am, "nosvc"), nil)
	if dc.reply["t"] != "ready" {
		t.Fatalf("answer %v, want ready", dc.reply)
	}
	dc.ended(t, 10*time.Second)
	a.d.Stop()
	err := <-a.done
	a.done <- err
	dc = serviceDial(t, b, dialLine(am, "goat2"), nil)
	if dc.reply["t"] != "failed" || dc.reply["error"] == "" {
		t.Fatalf("answer %v, want failed", dc.reply)
	}
	waitFor(t, 5*time.Second, "slots still held", func() bool { return len(b.d.dialSlots) == 0 })
}

// openSilent opens a stream to a member whose program never answers its delivery (a quiet peer).
func openSilent(t *testing.T, ctx context.Context, rs *relaytest.Server) (a, b *node, p *program, dc *dialClient) {
	t.Helper()
	a = founder(t, ctx, rs, "a", nil)
	b = joiner(t, ctx, rs, a.invite(t, time.Minute), "b")
	key := newKey(t)
	p = newProgram(t, "goat2", key)
	p.reached = make(chan struct{}, 8)
	p.hold = make(chan struct{})
	t.Cleanup(func() { close(p.hold) })
	p.serve()
	register(t, a, "goat2", p.port(), key)
	dc = serviceDial(t, b, dialLine(memberNamed(t, b, "a"), "goat2"), nil)
	if dc.reply["t"] != "ready" {
		t.Fatalf("answer %v", dc.reply)
	}
	select {
	case <-p.reached:
	case <-time.After(10 * time.Second):
		t.Fatal("the delivery never reached the program")
	}
	return a, b, p, dc
}

// A program that drops its stream, with or without its FIN, ends the session even though the member stays quiet: a
// socket end is never taken for a half-close.
func TestServiceDialAbortsWhenTheProgramDropsTheStream(t *testing.T) {
	for _, finFirst := range []bool{false, true} {
		name := "without FIN"
		if finFirst {
			name = "after FIN"
		}
		t.Run(name, func(t *testing.T) {
			ctx, cancel := context.WithCancel(context.Background())
			defer cancel()
			rs := relaytest.New()
			defer rs.Close()
			_, b, _, dc := openSilent(t, ctx, rs)
			dc.send(t, "x")
			if finFirst {
				dc.fin(t)
			}
			waitFor(t, 5*time.Second, "the stream never registered", func() bool { return dialSessions(b) == 1 })
			dc.c.Close()
			waitFor(t, 5*time.Second, "a dropped stream's session stayed open", func() bool { return dialSessions(b) == 0 })
			waitFor(t, 5*time.Second, "a dropped stream kept its slot", func() bool { return len(b.d.dialSlots) == 0 })
		})
	}
}

// Revoking the member ends its open stream (the pipe closes 4401 on a revoke).
func TestServiceDialEndsWhenTheMemberIsRevoked(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a, b, _, dc := openSilent(t, ctx, rs)
	var res struct{}
	if err := Call(b.st, Request{Op: "revoke", Subject: ident.B64.EncodeToString(a.id.SignPub)}, &res); err != nil {
		t.Fatal(err)
	}
	dc.ended(t, 5*time.Second)
	waitFor(t, 5*time.Second, "the revoked member's session stayed open", func() bool { return dialSessions(b) == 0 })
}

// A daemon that stops ends its streams and returns, even with a program that stopped reading and a socket full of
// unread bytes in both directions.
func TestServiceDialEndsWhenTheDaemonStopsUnderBackpressure(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a := founder(t, ctx, rs, "a", nil)
	b := joiner(t, ctx, rs, a.invite(t, time.Minute), "b")
	key := newKey(t)
	p := newProgram(t, "goat2", key)
	p.serve()
	register(t, a, "goat2", p.port(), key)
	dc := serviceDial(t, b, dialLine(memberNamed(t, b, "a"), "goat2"), nil)
	if dc.reply["t"] != "ready" {
		t.Fatalf("answer %v", dc.reply)
	}
	var sent atomic.Int64
	go func() {
		chunk := frame(make([]byte, 64<<10))
		for {
			n, err := dc.c.Write(chunk)
			sent.Add(int64(n))
			if err != nil {
				return
			}
		}
	}()
	// The echo comes back faster than nobody reads it: both socket buffers and the session window fill up.
	waitFor(t, 10*time.Second, "the writer never got going", func() bool { return sent.Load() > 4<<20 })
	// discipline-allow: test-fixed-sleep lets the stalled buffers fill a little more; the stop must return either way
	time.Sleep(200 * time.Millisecond)
	b.d.Stop()
	select {
	case err := <-b.done:
		b.done <- err
	case <-time.After(10 * time.Second):
		t.Fatal("the daemon did not return with a stalled service stream open")
	}
	dc.ended(t, 5*time.Second)
}

// Service streams take their own slots: past serviceDialCap a dial is answered busy (the program falls back to a
// pipe), and the shared control slots stay free for status and the rest.
func TestServiceDialPastItsCapIsBusyAndLeavesControlFree(t *testing.T) {
	old := serviceDialCap
	serviceDialCap = 1
	defer func() { serviceDialCap = old }()
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	_, b, _, _ := openSilent(t, ctx, rs)
	dc := serviceDial(t, b, dialLine(memberNamed(t, b, "a"), "goat2"), nil)
	if dc.reply["t"] != "busy" {
		t.Fatalf("answer %v, want busy", dc.reply)
	}
	if got := len(b.d.controlSlots); got > 1 {
		t.Fatalf("%d shared control slots held with one stream open (want at most this answer's own)", got)
	}
	var s Status
	if err := Call(b.st, Request{Op: "status"}, &s); err != nil {
		t.Fatal(err)
	}
}

// A program that hangs up while the dial runs cancels it: the relay sees its request end. b's own mesh syncs to a
// (the uplink-up push among them) would dial a through the stalling relay too, and the relay cannot tell them from the
// program's dial, so b's pushes are shut, and any still running waited out, before the relay list changes.
func TestServiceDialHangupCancelsTheDial(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a := founder(t, ctx, rs, "a", nil)
	b, gate := quietJoiner(t, ctx, rs, a.invite(t, time.Minute), "b")
	shutPushes(t, gate)
	reached := make(chan struct{}, 8)
	gone := make(chan struct{}, 8)
	quit := make(chan struct{})
	stall := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if !strings.Contains(r.URL.Path, "/v1/client/") {
			select {
			case <-r.Context().Done():
			case <-quit:
			}
			return
		}
		reached <- struct{}{}
		<-r.Context().Done()
		gone <- struct{}{}
	}))
	defer stall.Close()
	defer close(quit)
	var st Status
	if err := Call(b.st, Request{Op: "relays", Relays: []string{stall.URL}}, &st); err != nil {
		t.Fatal(err)
	}
	c, err := net.Dial("unix", SocketPath(b.st))
	if err != nil {
		t.Fatal(err)
	}
	if _, err := c.Write([]byte(dialLine(memberNamed(t, b, "a"), "goat2"))); err != nil {
		t.Fatal(err)
	}
	select {
	case <-reached:
	case <-time.After(10 * time.Second):
		t.Fatal("the dial never reached the relay")
	}
	c.Close()
	select {
	case <-gone:
	case <-time.After(5 * time.Second):
		t.Fatal("the dial went on after the program hung up")
	}
	waitFor(t, 5*time.Second, "the cancelled dial kept its slot", func() bool { return len(b.d.dialSlots) == 0 })
}

// status lists service.dial/1 among its features.
func TestStatusNamesServiceDial(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	a := founder(t, ctx, rs, "a", nil)
	var s Status
	if err := Call(a.st, Request{Op: "status"}, &s); err != nil {
		t.Fatal(err)
	}
	for _, f := range s.Features {
		if f == ServiceDialFeature {
			return
		}
	}
	t.Fatalf("features %v lack %s", s.Features, ServiceDialFeature)
}

// status names the build's version, so a host can tell a node older than the goat2-pen it ships.
func TestStatusNamesTheVersion(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	old := Version
	Version = "0.1.0-nightly.20261208.1"
	defer func() { Version = old }()
	a := founder(t, ctx, rs, "a", nil)
	var s Status
	if err := Call(a.st, Request{Op: "status"}, &s); err != nil {
		t.Fatal(err)
	}
	if s.Version != "0.1.0-nightly.20261208.1" {
		t.Fatalf("status version %q, want the build's", s.Version)
	}
}

// With both FINs in and the daemon still writing the member's last bytes to a program that stopped reading, a stop and
// a revoke still end the stream at once (the socket is closed under the blocked write).
func TestServiceDialEndsAfterBothFinsWithAFullSocket(t *testing.T) {
	for _, how := range []string{"revoke", "stop"} {
		t.Run(how, func(t *testing.T) {
			ctx, cancel := context.WithCancel(context.Background())
			defer cancel()
			rs := relaytest.New()
			defer rs.Close()
			a := founder(t, ctx, rs, "a", nil)
			b := joiner(t, ctx, rs, a.invite(t, time.Minute), "b")
			key := newKey(t)
			p := newProgram(t, "goat2", key)
			p.ended = make(chan error, 1)
			p.serve()
			register(t, a, "goat2", p.port(), key)
			dc := serviceDial(t, b, dialLine(memberNamed(t, b, "a"), "goat2"), nil)
			if dc.reply["t"] != "ready" {
				t.Fatalf("answer %v", dc.reply)
			}
			// Less than the session window, more than the socket holds: the member's echo and its FIN all arrive, and
			// the daemon blocks writing them to a program that reads nothing.
			payload := make([]byte, 384<<10)
			go func() {
				for off := 0; off < len(payload); off += (32 << 10) {
					if _, err := dc.c.Write(frame(payload[off : off+(32<<10)])); err != nil {
						return
					}
				}
				dc.c.Write(frame(nil))
			}()
			select {
			case <-p.ended:
			case <-time.After(10 * time.Second):
				t.Fatal("the member's program never got the program's FIN")
			}
			// discipline-allow: test-fixed-sleep lets the member's FIN reach b behind its echo; the end must come either way
			time.Sleep(300 * time.Millisecond)
			if how == "stop" {
				b.d.Stop()
				select {
				case err := <-b.done:
					b.done <- err
				case <-time.After(10 * time.Second):
					t.Fatal("the daemon did not return with a stream blocked on a full socket")
				}
				return
			}
			var res struct{}
			if err := Call(b.st, Request{Op: "revoke", Subject: ident.B64.EncodeToString(a.id.SignPub)}, &res); err != nil {
				t.Fatal(err)
			}
			waitFor(t, 5*time.Second, "a revoked member's stream blocked on a full socket kept its slot", func() bool { return len(b.d.dialSlots) == 0 })
		})
	}
}

// slowRelay puts a front before rs that holds every client dial for d, so bytes can be sent while a dial runs.
func slowRelay(t *testing.T, rs *relaytest.Server, d time.Duration) string {
	front := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if strings.Contains(r.URL.Path, "/v1/client/") {
			// discipline-allow: test-fixed-sleep the front delays the dial on purpose; nothing waits on its length
			time.Sleep(d)
		}
		rs.Handler().ServeHTTP(w, r)
	}))
	t.Cleanup(front.Close)
	return front.URL
}

// Bytes sent while the dial runs reach the member as soon as the stream starts, with nothing more sent after them;
// more than the node keeps ends the dial without an answer.
func TestServiceDialHandsOverBytesSentDuringTheDial(t *testing.T) {
	for _, overflow := range []bool{false, true} {
		name := "kept"
		if overflow {
			name = "overflow"
		}
		t.Run(name, func(t *testing.T) {
			ctx, cancel := context.WithCancel(context.Background())
			defer cancel()
			rs := relaytest.New()
			defer rs.Close()
			a := founder(t, ctx, rs, "a", nil)
			b := joiner(t, ctx, rs, a.invite(t, time.Minute), "b")
			key := newKey(t)
			p := newProgram(t, "goat2", key)
			p.serve()
			register(t, a, "goat2", p.port(), key)
			am := memberNamed(t, b, "a")
			var st Status
			if err := Call(b.st, Request{Op: "relays", Relays: []string{slowRelay(t, rs, 500*time.Millisecond)}}, &st); err != nil {
				t.Fatal(err)
			}
			c, err := net.Dial("unix", SocketPath(b.st))
			if err != nil {
				t.Fatal(err)
			}
			defer c.Close()
			if _, err := c.Write([]byte(dialLine(am, "goat2"))); err != nil {
				t.Fatal(err)
			}
			// discipline-allow: test-fixed-sleep separates the early bytes from the request line inside the 500 ms dial
			time.Sleep(100 * time.Millisecond)
			early := frame([]byte("early"))
			if overflow {
				early = frame(make([]byte, maxEarly+1))
			}
			if _, err := c.Write(early); err != nil {
				t.Fatal(err)
			}
			c.SetReadDeadline(time.Now().Add(10 * time.Second))
			r := bufio.NewReader(c)
			ans, err := r.ReadBytes('\n')
			if overflow {
				if err == nil {
					t.Fatalf("answered %q to a program that sent more than the node keeps", ans)
				}
				waitFor(t, 5*time.Second, "the overflowing dial kept its slot", func() bool { return len(b.d.dialSlots) == 0 })
				return
			}
			if err != nil || !strings.Contains(string(ans), "\"ready\"") {
				t.Fatalf("answer %q: %v", ans, err)
			}
			got := make([]byte, 5)
			if _, err := io.ReadFull(r, got); err != nil || string(got) != "early" {
				t.Fatalf("echo %q: %v (the early bytes waited for more)", got, err)
			}
		})
	}
}
