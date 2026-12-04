package netsim

import (
	"bytes"
	"errors"
	"io"
	"math/rand/v2"
	"net"
	"os"
	"runtime"
	"sync/atomic"
	"testing"
	"time"
)

// echoServer answers every connection with what it reads and counts the connections it accepted.
func echoServer(t *testing.T) (string, *atomic.Int32) {
	t.Helper()
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { ln.Close() })
	var n atomic.Int32
	go func() {
		for {
			c, err := ln.Accept()
			if err != nil {
				return
			}
			n.Add(1)
			go func() { defer c.Close(); _, _ = io.Copy(c, c) }()
		}
	}()
	return ln.Addr().String(), &n
}

func dialThrough(t *testing.T, l *Link, target string) net.Conn {
	t.Helper()
	addr, err := l.Proxy(target)
	if err != nil {
		t.Fatal(err)
	}
	c, err := net.Dial("tcp", addr)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { c.Close() })
	return c
}

func roundTrip(t *testing.T, c net.Conn, msg []byte) time.Duration {
	t.Helper()
	d, err := tryRoundTrip(c, msg)
	if err != nil {
		t.Fatal(err)
	}
	return d
}

// tryRoundTrip is roundTrip for a worker goroutine: it returns the failure instead of ending the test.
func tryRoundTrip(c net.Conn, msg []byte) (time.Duration, error) {
	start := time.Now()
	if _, err := c.Write(msg); err != nil {
		return 0, err
	}
	c.SetReadDeadline(time.Now().Add(10 * time.Second))
	got := make([]byte, len(msg))
	if _, err := io.ReadFull(c, got); err != nil {
		return 0, err
	}
	if !bytes.Equal(got, msg) {
		return 0, errors.New("echo differs")
	}
	return time.Since(start), nil
}

func TestARoundTripCostsTheProfileRTTAndOpeningCostsOneMore(t *testing.T) {
	target, _ := echoServer(t)
	l := New(Profile{Name: "rtt", RTT: 60 * time.Millisecond}, 1)
	defer l.Close()
	start := time.Now()
	c := dialThrough(t, l, target)
	first := roundTrip(t, c, []byte("ping"))
	if total := time.Since(start); total < 120*time.Millisecond {
		t.Fatalf("connect + first round trip took %v, want at least 2 RTT (120ms)", total)
	}
	if rt := roundTrip(t, c, []byte("pong")); rt < 60*time.Millisecond || rt > 60*time.Millisecond+2*time.Second {
		t.Fatalf("a round trip on an open connection took %v, want 60ms (first took %v)", rt, first)
	}
}

func TestBandwidthIsSharedByEveryConnectionOfTheLink(t *testing.T) {
	target, _ := echoServer(t)
	// 512 KiB up and back down on two connections at 1 MB/s each way: at least 0.5 s, because they share the link.
	l := New(Profile{Name: "bw", UpBytesPerSec: 1_000_000, DownBytesPerSec: 1_000_000}, 2)
	defer l.Close()
	a, b := dialThrough(t, l, target), dialThrough(t, l, target)
	payload := bytes.Repeat([]byte("x"), 256<<10)
	start := time.Now()
	done := make(chan error, 2)
	for _, c := range []net.Conn{a, b} {
		go func() { _, err := tryRoundTrip(c, payload); done <- err }()
	}
	for range 2 {
		if err := <-done; err != nil {
			t.Fatal(err)
		}
	}
	if took := time.Since(start); took < 500*time.Millisecond {
		t.Fatalf("512 KiB over a 1 MB/s link took %v, want at least 0.5s", took)
	}
}

func TestJitterAndLossesNeverReorderOrDropBytes(t *testing.T) {
	target, _ := echoServer(t)
	l := New(Profile{Name: "rough", RTT: 2 * time.Millisecond, Jitter: 20 * time.Millisecond, Loss: 0.3, Stall: 30 * time.Millisecond}, 3)
	defer l.Close()
	c := dialThrough(t, l, target)
	payload := make([]byte, 1<<20)
	rng := rand.New(rand.NewPCG(3, 3))
	for i := range payload {
		payload[i] = byte(rng.Uint32())
	}
	go func() {
		for off := 0; off < len(payload); off += 1000 {
			if _, err := c.Write(payload[off:min(off+1000, len(payload))]); err != nil {
				return
			}
		}
	}()
	c.SetReadDeadline(time.Now().Add(30 * time.Second))
	got := make([]byte, len(payload))
	if _, err := io.ReadFull(c, got); err != nil {
		t.Fatal(err)
	}
	if !bytes.Equal(got, payload) {
		t.Fatal("the echo through a jittery, lossy link differs from what was sent")
	}
}

func TestABlackholeDeliversNothingAndKeepsTheSocketACutClosesIt(t *testing.T) {
	target, _ := echoServer(t)
	l := New(Profile{Name: "hole"}, 4)
	defer l.Close()
	c := dialThrough(t, l, target)
	roundTrip(t, c, []byte("before"))
	l.Blackhole(true)
	if _, err := c.Write([]byte("lost")); err != nil {
		t.Fatal(err)
	}
	c.SetReadDeadline(time.Now().Add(300 * time.Millisecond))
	if n, err := c.Read(make([]byte, 16)); !errors.Is(err, os.ErrDeadlineExceeded) {
		t.Fatalf("read on a blackholed link = %d, %v; want nothing until the deadline", n, err)
	}
	if l.Live() != 1 {
		t.Fatalf("Live() = %d while blackholed, want the socket kept", l.Live())
	}
	l.Blackhole(false)
	l.Cut()
	c.SetReadDeadline(time.Now().Add(10 * time.Second))
	if _, err := c.Read(make([]byte, 16)); err == nil || errors.Is(err, os.ErrDeadlineExceeded) {
		t.Fatalf("read after Cut = %v, want the connection closed", err)
	}
	waitLive(t, l, 0)
}

// Bytes already on their way when the link goes silent are lost too, as packets in flight are when a phone leaves
// Wi-Fi; the socket stays open and carries what is sent after the link comes back.
func TestABlackholeAlsoDropsBytesAlreadyInFlight(t *testing.T) {
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer ln.Close()
	var got atomic.Int64
	accepted := make(chan struct{})
	go func() {
		c, err := ln.Accept()
		if err != nil {
			return
		}
		close(accepted)
		defer c.Close()
		buf := make([]byte, 64)
		for {
			n, err := c.Read(buf)
			got.Add(int64(n))
			if err != nil {
				return
			}
		}
	}()
	l := New(Profile{Name: "slow", RTT: 400 * time.Millisecond}, 8)
	defer l.Close()
	c := dialThrough(t, l, ln.Addr().String())
	select { // the link opened the far side (one RTT) before anything is sent
	case <-accepted:
	case <-time.After(10 * time.Second):
		t.Fatal("the far side never accepted the link's connection")
	}
	before := scheduledChunks(l)
	if _, err := c.Write([]byte("in flight")); err != nil {
		t.Fatal(err)
	}
	waitFor(t, "the link to admit the bytes (due 200 ms later)", func() bool { return scheduledChunks(l) > before })
	l.Blackhole(true)
	time.Sleep(400 * time.Millisecond)
	if n := got.Load(); n != 0 {
		t.Fatalf("the far side received %d bytes sent before the link went silent, want them lost", n)
	}
	l.Blackhole(false)
	if _, err := c.Write([]byte("after")); err != nil {
		t.Fatal(err)
	}
	deadline := time.Now().Add(10 * time.Second)
	for got.Load() != int64(len("after")) {
		if time.Now().After(deadline) {
			t.Fatalf("the far side received %d bytes after the link came back, want %d", got.Load(), len("after"))
		}
		time.Sleep(5 * time.Millisecond)
	}
}

func TestADirectAddressBehindCGNATOpensAndHearsNothing(t *testing.T) {
	target, accepted := echoServer(t)
	l := New(CGNATRelayOnly, 5)
	defer l.Close()
	addr, err := l.ProxyDirect(target)
	if err != nil {
		t.Fatal(err)
	}
	c, err := net.Dial("tcp", addr)
	if err != nil {
		t.Fatal(err)
	}
	defer c.Close()
	c.Write([]byte("hello"))
	c.SetReadDeadline(time.Now().Add(300 * time.Millisecond))
	if _, err := c.Read(make([]byte, 8)); !errors.Is(err, os.ErrDeadlineExceeded) {
		t.Fatalf("read from a direct address behind CGNAT = %v, want silence", err)
	}
	if n := accepted.Load(); n != 0 {
		t.Fatalf("the direct listener accepted %d connections, want 0", n)
	}
	c.Close()
	waitLive(t, l, 0)
}

func TestCloseEndsEveryGoroutineOfTheLink(t *testing.T) {
	target, _ := echoServer(t)
	runtime.GC()
	base := runtime.NumGoroutine()
	l := New(Lossy4G, 6)
	for range 4 {
		addr, err := l.Proxy(target)
		if err != nil {
			t.Fatal(err)
		}
		c, err := net.Dial("tcp", addr)
		if err != nil {
			t.Fatal(err)
		}
		defer c.Close()
		c.Write([]byte("in flight"))
	}
	l.Blackhole(true)
	l.Close()
	if l.Live() != 0 {
		t.Fatalf("Live() = %d after Close", l.Live())
	}
	// The echo server's own goroutines end when their sockets close; allow them a bounded moment.
	deadline := time.Now().Add(5 * time.Second)
	for runtime.NumGoroutine() > base+8 { // 4 dialed client sockets' echo goroutines may still be closing
		if time.Now().After(deadline) {
			t.Fatalf("goroutines after Close: %d, baseline %d", runtime.NumGoroutine(), base)
		}
		time.Sleep(10 * time.Millisecond)
	}
}

// A bulk transfer fills the bottleneck only up to its buffer: a small message on another connection of the same link
// waits at most the buffer's drain time behind it.
func TestABoundedBufferLimitsHowLongControlWaitsBehindBulk(t *testing.T) {
	target, _ := echoServer(t)
	p := Profile{Name: "buffered", RTT: 20 * time.Millisecond, UpBytesPerSec: 1_000_000, DownBytesPerSec: 1_000_000, BufferBytes: 32 << 10}
	l := New(p, 7)
	defer l.Close()
	bulk, ctl := dialThrough(t, l, target), dialThrough(t, l, target)
	roundTrip(t, ctl, []byte("warm"))
	stop := make(chan struct{})
	defer close(stop)
	go func() { // 1 MB/s of echo traffic both ways, far more than the link carries
		chunk := bytes.Repeat([]byte("b"), 16<<10)
		go io.Copy(io.Discard, bulk)
		for {
			select {
			case <-stop:
				return
			default:
			}
			if _, err := bulk.Write(chunk); err != nil {
				return
			}
		}
	}()
	time.Sleep(200 * time.Millisecond) // the bottleneck is full well before this
	var worst time.Duration
	for range 5 {
		worst = max(worst, roundTrip(t, ctl, []byte("ping")))
	}
	// RTT, plus up to the buffer's drain time in each direction, plus one 16 KiB chunk in transmission each way.
	budget := p.RTT + 2*p.QueueDelay() + 2*16*time.Millisecond + 500*time.Millisecond
	if worst > budget {
		t.Fatalf("control round trip behind bulk: worst %v, want at most %v", worst, budget)
	}
	if worst < p.RTT {
		t.Fatalf("control round trip %v is below the link's RTT %v", worst, p.RTT)
	}
}

func scheduledChunks(l *Link) uint64 {
	l.mu.Lock()
	defer l.mu.Unlock()
	return l.scheduled
}

// waitFor polls cond, bounded at 10 s.
func waitFor(t *testing.T, what string, cond func() bool) {
	t.Helper()
	deadline := time.Now().Add(10 * time.Second)
	for !cond() {
		if time.Now().After(deadline) {
			t.Fatalf("timed out waiting for %s", what)
		}
		time.Sleep(time.Millisecond)
	}
}

func waitLive(t *testing.T, l *Link, want int) {
	t.Helper()
	deadline := time.Now().Add(10 * time.Second)
	for l.Live() != want {
		if time.Now().After(deadline) {
			t.Fatalf("Live() = %d, want %d", l.Live(), want)
		}
		time.Sleep(5 * time.Millisecond)
	}
}

func TestTheFiveProfilesOfTheBacklogRow(t *testing.T) {
	var names []string
	for _, p := range Profiles() {
		names = append(names, p.Name)
	}
	want := []string{"lan", "good-5g", "lossy-4g", "blackhole-handoff", "cgnat-relay-only"}
	if len(names) != len(want) {
		t.Fatalf("profiles %v, want %v", names, want)
	}
	for i := range want {
		if names[i] != want[i] {
			t.Fatalf("profiles %v, want %v", names, want)
		}
	}
	if CGNATRelayOnly.Direct || !LAN.Direct || BlackholeHandoff.Handoff == 0 || Lossy4G.Loss == 0 {
		t.Fatal("a profile lost its defining trait")
	}
}
