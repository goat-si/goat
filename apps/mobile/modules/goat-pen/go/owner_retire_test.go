package penbridge

import (
	"bufio"
	"context"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/url"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/mobile"
)

// Retirement of a signed-out account key's work (devlog 2026-12-15-mobile-retired-media-routes.md). The owner names are
// per test: the owner table is process-wide.
func testOwner(t *testing.T) string {
	return "test.owner." + strings.NewReplacer("/", ".", " ", "_").Replace(t.Name())
}

func ownerOpCount(owner string) int {
	po := lookupPenOwner(owner, false)
	if po == nil {
		return 0
	}
	po.mu.Lock()
	defer po.mu.Unlock()
	return len(po.ops)
}

func TestOwnerGenerationCommitRefusesStaleTags(t *testing.T) {
	owner := testOwner(t)
	g1 := PenOwnerGeneration(owner)
	if g1 < 1 || PenOwnerGeneration(owner) != g1 {
		t.Fatalf("generation %d is not stable", g1)
	}
	g2 := CommitPenOwnerRetirement(owner)
	if g2 != g1+1 || PenOwnerGeneration(owner) != g2 {
		t.Fatalf("commit gave %d after %d", g2, g1)
	}
	if err := NewOp().SetOwner(owner, g1); !errors.Is(err, errOwnerRetired) {
		t.Fatalf("a tag of the retired generation = %v, want errOwnerRetired", err)
	}
	op := NewOp()
	if err := op.SetOwner(owner, g2); err != nil {
		t.Fatalf("a tag of the current generation: %v", err)
	}
	op.untagOwner()
	if err := NewOp().SetOwner("test.owner.never.read", 1); err == nil {
		t.Fatal("a tag for an owner whose generation was never read was accepted")
	}
	for _, bad := range []string{"", "bad\nname", strings.Repeat("x", 200)} {
		if PenOwnerGeneration(bad) != 0 || CommitPenOwnerRetirement(bad) != 0 {
			t.Fatalf("owner %q got a generation", bad)
		}
	}
}

// Two phone identities never share a URL: a route keeps the identity it was registered with, and a refresh is only for
// that identity (same phone key, node key, service and path).
func TestMediaProxyGivesEachPhoneIdentityItsOwnURL(t *testing.T) {
	idA, nodeA := makeTestIdentityAndNode(t)
	idB, nodeB := makeTestIdentityAndNode(t)
	proxy, err := newMediaProxyWithDialer(func(context.Context, *mobile.Identity, *mobile.Node, string, time.Duration) (io.ReadWriteCloser, error) {
		return nil, errors.New("unused")
	}, time.Second, time.Second)
	if err != nil {
		t.Fatal(err)
	}
	defer proxy.Close()
	const reqPath = "/api/assets/tok/clip.mp4"
	urlA, err := proxy.RegisterRoute(idA, nodeA, "goat2", reqPath)
	if err != nil {
		t.Fatal(err)
	}
	urlB, err := proxy.RegisterRoute(idB, nodeB, "goat2", reqPath)
	if err != nil {
		t.Fatal(err)
	}
	if urlA == urlB {
		t.Fatal("two phone identities share one media URL")
	}
	if again, _ := proxy.RegisterRoute(idA, nodeA, "goat2", reqPath); again != urlA {
		t.Fatalf("a refresh for the same identity changed the URL: %q -> %q", urlA, again)
	}
	owner := testOwner(t)
	g := PenOwnerGeneration(owner)
	owned, err := proxy.RegisterOwnedRoute(idA, nodeA, "goat2", reqPath, owner, g)
	if err != nil {
		t.Fatal(err)
	}
	if owned == urlA {
		t.Fatal("an owned route shares the unowned route's URL")
	}
	g2 := CommitPenOwnerRetirement(owner)
	if _, err := proxy.RegisterOwnedRoute(idA, nodeA, "goat2", reqPath, owner, g); !errors.Is(err, errOwnerRetired) {
		t.Fatalf("registration with a retired generation = %v", err)
	}
	next, err := proxy.RegisterOwnedRoute(idA, nodeA, "goat2", reqPath, owner, g2)
	if err != nil || next == owned {
		t.Fatalf("the new generation's route = %q, %v (old %q)", next, err, owned)
	}
}

// holdingDialer answers each media request with headers and a first chunk, then holds the rest until release closes.
type holdingDialer struct {
	mu      sync.Mutex
	dialsBy map[*mobile.Identity]int
	release chan struct{}
}

func newHoldingDialer() *holdingDialer {
	return &holdingDialer{dialsBy: map[*mobile.Identity]int{}, release: make(chan struct{})}
}

func (d *holdingDialer) dials(id *mobile.Identity) int {
	d.mu.Lock()
	defer d.mu.Unlock()
	return d.dialsBy[id]
}

func (d *holdingDialer) dial(_ context.Context, id *mobile.Identity, _ *mobile.Node, _ string, _ time.Duration) (io.ReadWriteCloser, error) {
	d.mu.Lock()
	d.dialsBy[id]++
	d.mu.Unlock()
	client, server := net.Pipe()
	go func() {
		defer server.Close()
		if _, err := http.ReadRequest(bufio.NewReader(server)); err != nil {
			return
		}
		_, _ = fmt.Fprintf(server, "HTTP/1.1 200 OK\r\nContent-Type: video/mp4\r\nContent-Length: 8\r\nConnection: close\r\n\r\nfirst")
		select {
		case <-d.release:
			_, _ = server.Write([]byte("end"))
		case <-time.After(10 * time.Second):
		}
	}()
	return client, nil
}

// startStream GETs url and returns once the first chunk arrived; the rest of the body is read by the returned channel.
func startStream(t *testing.T, url string) <-chan error {
	t.Helper()
	resp, err := http.Get(url)
	if err != nil {
		t.Fatal(err)
	}
	if resp.StatusCode != http.StatusOK {
		t.Fatalf("GET status %d", resp.StatusCode)
	}
	first := make([]byte, 5)
	if _, err := io.ReadFull(resp.Body, first); err != nil {
		t.Fatal(err)
	}
	done := make(chan error, 1)
	go func() {
		defer resp.Body.Close()
		rest, err := io.ReadAll(resp.Body)
		if err == nil && string(rest) != "end" {
			err = fmt.Errorf("body tail %q", rest)
		}
		done <- err
	}()
	return done
}

func waitErr(t *testing.T, what string, ch <-chan error) error {
	t.Helper()
	select {
	case err := <-ch:
		return err
	case <-time.After(5 * time.Second):
		t.Fatalf("timed out waiting for %s", what)
		return nil
	}
}

// The account key and a self-paired key play the same file of one machine at the same time. Retiring the account owner
// cancels the account stream and removes its route; the self-paired stream plays to its end and its route stays.
func TestRetireStopsOnlyTheAccountOwnersMediaStreams(t *testing.T) {
	idAcc, node := makeTestIdentityAndNode(t)
	idSelf, _ := makeTestIdentityAndNode(t)
	d := newHoldingDialer()
	proxy, err := newMediaProxyWithDialer(d.dial, 5*time.Second, 5*time.Second)
	if err != nil {
		t.Fatal(err)
	}
	defer proxy.Close()
	owner := testOwner(t)
	g := PenOwnerGeneration(owner)
	const reqPath = "/api/assets/tok/clip.mp4"
	accURL, err := proxy.RegisterOwnedRoute(idAcc, node, "goat2", reqPath, owner, g)
	if err != nil {
		t.Fatal(err)
	}
	selfURL, err := proxy.RegisterRoute(idSelf, node, "goat2", reqPath)
	if err != nil {
		t.Fatal(err)
	}
	accDone := startStream(t, accURL)
	selfDone := startStream(t, selfURL)

	next := CommitPenOwnerRetirement(owner)
	if n := SweepPenOwner(owner, next); n < 2 {
		t.Fatalf("sweep stopped %d, want the route and the stream", n)
	}
	if err := waitErr(t, "the account stream to end", accDone); err == nil {
		t.Fatal("the account stream played to its end after its owner was retired")
	}
	close(d.release)
	if err := waitErr(t, "the self-paired stream", selfDone); err != nil {
		t.Fatalf("the self-paired stream broke: %v", err)
	}
	resp, err := http.Get(accURL)
	if err != nil {
		t.Fatal(err)
	}
	resp.Body.Close()
	if resp.StatusCode == http.StatusOK {
		t.Fatal("the retired account URL still plays")
	}
	again := startStream(t, selfURL)
	if err := waitErr(t, "the self-paired replay", again); err != nil {
		t.Fatalf("self-paired replay: %v", err)
	}
	if got := d.dials(idAcc); got != 1 {
		t.Fatalf("account dials = %d, want 1", got)
	}
}

// A commit is enough to refuse a request that has not dialed yet: one that arrives before the sweep, and one that was
// already waiting for a stream slot. Neither dials with the retired key.
func TestRetireRefusesRequestsThatHaveNotDialed(t *testing.T) {
	idAcc, node := makeTestIdentityAndNode(t)
	idSelf, _ := makeTestIdentityAndNode(t)
	d := newHoldingDialer()
	proxy, err := newMediaProxyWithDialer(d.dial, 5*time.Second, 5*time.Second)
	if err != nil {
		t.Fatal(err)
	}
	defer proxy.Close()
	owner := testOwner(t)
	g := PenOwnerGeneration(owner)
	accURL, err := proxy.RegisterOwnedRoute(idAcc, node, "goat2", "/a.mp4", owner, g)
	if err != nil {
		t.Fatal(err)
	}
	selfURL, err := proxy.RegisterRoute(idSelf, node, "goat2", "/a.mp4")
	if err != nil {
		t.Fatal(err)
	}
	// Both stream slots are busy with self-paired playback.
	self1 := startStream(t, selfURL)
	self2 := startStream(t, selfURL)
	waiting := make(chan int, 1)
	go func() {
		resp, err := http.Get(accURL)
		if err != nil {
			waiting <- -1
			return
		}
		resp.Body.Close()
		waiting <- resp.StatusCode
	}()
	waitFor(t, "the account request to wait for a slot", func() bool {
		proxy.mu.Lock()
		defer proxy.mu.Unlock()
		return len(proxy.streams) == 3
	})
	CommitPenOwnerRetirement(owner)
	close(d.release)
	if status := <-waiting; status == http.StatusOK {
		t.Fatal("a request waiting for a slot played after its owner was retired")
	}
	for _, ch := range []<-chan error{self1, self2} {
		if err := waitErr(t, "self-paired playback", ch); err != nil {
			t.Fatal(err)
		}
	}
	resp, err := http.Get(accURL)
	if err != nil {
		t.Fatal(err)
	}
	resp.Body.Close()
	if resp.StatusCode != http.StatusGone {
		t.Fatalf("a request after the commit got %d, want 410", resp.StatusCode)
	}
	if got := d.dials(idAcc); got != 0 {
		t.Fatalf("the retired key dialed %d times", got)
	}
}

// A sweep that runs late (after a newer generation started work) stops only the generations below the one it was given.
func TestLateSweepLeavesTheNewGenerationsWork(t *testing.T) {
	idAcc, node := makeTestIdentityAndNode(t)
	d := newHoldingDialer()
	close(d.release)
	proxy, err := newMediaProxyWithDialer(d.dial, 5*time.Second, 5*time.Second)
	if err != nil {
		t.Fatal(err)
	}
	defer proxy.Close()
	owner := testOwner(t)
	PenOwnerGeneration(owner)
	g2 := CommitPenOwnerRetirement(owner)
	op := NewOp()
	if err := op.SetOwner(owner, g2); err != nil {
		t.Fatal(err)
	}
	defer op.untagOwner()
	url, err := proxy.RegisterOwnedRoute(idAcc, node, "goat2", "/b.mp4", owner, g2)
	if err != nil {
		t.Fatal(err)
	}
	if n := SweepPenOwner(owner, g2); n != 0 {
		t.Fatalf("a late sweep for the old generation stopped %d of the new one's", n)
	}
	if op.isStopped() {
		t.Fatal("a late sweep stopped the new generation's request")
	}
	if err := waitErr(t, "the new generation's playback", startStream(t, url)); err != nil {
		t.Fatal(err)
	}
}

// gateDials holds every dial with idAcc until the returned release is called: the test decides when the dial completes,
// not a sleep.
func gateDials(p *sessionPool, h *fakeTunnelHost, idAcc *mobile.Identity) (release func(), started *atomic.Int32) {
	gate := make(chan struct{})
	started = &atomic.Int32{}
	p.dialFn = func(a *mobile.DialAttempt, id *mobile.Identity, node *mobile.Node, service string, timeoutMs int) (penStream, error) {
		if id == idAcc {
			started.Add(1)
			<-gate
		}
		return h.dial(a, id, node, service, timeoutMs)
	}
	var once sync.Once
	return func() { once.Do(func() { close(gate) }) }, started
}

// The HTTP tunnel's pool: a request tagged with the account owner waits for a dial; retiring the owner fails it at once,
// the dial that completes later is closed instead of kept, and the self-paired key's idle session stays in the pool.
func TestRetireFailsTheOwnersPoolWaitersAndClosesTheLateDial(t *testing.T) {
	h := newFakeTunnelHost(t, echoPathHandler)
	p := useRetainingTestPool(t, h, time.Minute, time.Minute)
	idSelf, node := testPeers(t)
	idAcc, _ := testPeers(t)
	if _, _, err := fetchText(t, idSelf, node, "/self"); err != nil {
		t.Fatal(err)
	}
	selfKey := tunnelPoolKey(idSelf, node, "goat2")
	release, started := gateDials(p, h, idAcc)
	defer release()

	owner := testOwner(t)
	g := PenOwnerGeneration(owner)
	op := NewOp()
	if err := op.SetOwner(owner, g); err != nil {
		t.Fatal(err)
	}
	done := make(chan error, 1)
	go func() {
		_, err := op.FetchToSink(idAcc, node, "goat2", http.MethodGet, "/acct", "", filepath.Join(t.TempDir(), "s"), 0, 10_000)
		done <- err
	}()
	waitFor(t, "the account dial to start", func() bool { return started.Load() == 1 })
	next := CommitPenOwnerRetirement(owner)
	SweepPenOwner(owner, next)
	if err := waitErr(t, "the account request", done); !errors.Is(err, errOwnerRetired) {
		t.Fatalf("the account request = %v, want errOwnerRetired", err)
	}
	release() // the dial comes up only now, after the retirement
	waitFor(t, "the late account session to close", func() bool {
		p.mu.Lock()
		defer p.mu.Unlock()
		for key, np := range p.nodes {
			if strings.HasPrefix(key, idAcc.NoisePub()+"|") && (np.live > 0 || len(np.idle) > 0 || np.dialing != nil) {
				return false
			}
		}
		return true
	})
	p.mu.Lock()
	selfIdle := 0
	if np := p.nodes[selfKey]; np != nil {
		selfIdle = len(np.idle)
	}
	p.mu.Unlock()
	if selfIdle != 1 {
		t.Fatalf("the self-paired idle session was dropped (idle %d)", selfIdle)
	}
	if _, _, err := fetchText(t, idSelf, node, "/self2"); err != nil {
		t.Fatal(err)
	}
	if got := h.dials.Load(); got != 2 {
		t.Fatalf("dials = %d: the self-paired request did not reuse its session", got)
	}
	if ownerOpCount(owner) != 0 {
		t.Fatal("the retired request's tag was left behind")
	}
}

// Without a sweep, the commit alone stops a tagged request at the pool: a dial that succeeds for a stale generation is
// closed and its waiter fails, and a request tagged before the commit that reaches the pool after it never dials.
func TestCommitAloneFencesTheTunnelPool(t *testing.T) {
	h := newFakeTunnelHost(t, echoPathHandler)
	p := useRetainingTestPool(t, h, time.Minute, time.Minute)
	idAcc, node := testPeers(t)
	owner := testOwner(t)

	g := PenOwnerGeneration(owner)
	stale := NewOp()
	if err := stale.SetOwner(owner, g); err != nil {
		t.Fatal(err)
	}
	release, started := gateDials(p, h, idAcc)
	defer release()
	op := NewOp()
	if err := op.SetOwner(owner, g); err != nil {
		t.Fatal(err)
	}
	done := make(chan error, 1)
	go func() {
		_, err := op.FetchToSink(idAcc, node, "goat2", http.MethodGet, "/a", "", filepath.Join(t.TempDir(), "s"), 0, 10_000)
		done <- err
	}()
	waitFor(t, "the dial to start", func() bool { return started.Load() == 1 })
	CommitPenOwnerRetirement(owner)
	release() // the dial succeeds after the commit
	if err := waitErr(t, "the waiter", done); !errors.Is(err, errOwnerRetired) {
		t.Fatalf("the waiter = %v, want errOwnerRetired", err)
	}
	waitFor(t, "the stale session to close", func() bool { return h.closedConns() == 1 })
	p.mu.Lock()
	for key, np := range p.nodes {
		if len(np.idle) > 0 {
			t.Errorf("a stale session stayed idle under %q", key)
		}
	}
	p.mu.Unlock()

	_, err := stale.FetchToSink(idAcc, node, "goat2", http.MethodGet, "/b", "", filepath.Join(t.TempDir(), "s2"), 0, 10_000)
	if !errors.Is(err, errOwnerRetired) {
		t.Fatalf("a stale request = %v, want errOwnerRetired", err)
	}
	if got := h.dials.Load(); got != 1 {
		t.Fatalf("a stale request dialed (dials %d)", got)
	}
}

// The native side tags an op right before it calls one of these methods; every exit, early validation failures
// included, releases the tag.
func TestOwnerTagIsReleasedOnEveryExit(t *testing.T) {
	id, node := testPeers(t)
	owner := testOwner(t)
	g := PenOwnerGeneration(owner)
	missing := filepath.Join(t.TempDir(), "missing")
	calls := map[string]func(o *Op) error{
		"FetchToSink bad path": func(o *Op) error {
			_, err := o.FetchToSink(id, node, "goat2", http.MethodGet, "no-slash", "", missing, 0, 1000)
			return err
		},
		"FetchToSinkResume bad method": func(o *Op) error {
			_, err := o.FetchToSinkResume(id, node, "goat2", http.MethodPost, "/x", "", missing, 0, 1000, false, false)
			return err
		},
		"UploadFile missing source": func(o *Op) error {
			_, err := o.UploadFile(id, node, "goat2", http.MethodPost, "/x", "", missing, 1000)
			return err
		},
		"UploadBytes no identity": func(o *Op) error {
			_, err := o.UploadBytes(nil, node, "goat2", http.MethodPost, "/x", "", nil, 1000)
			return err
		},
	}
	for name, call := range calls {
		op := NewOp()
		if err := op.SetOwner(owner, g); err != nil {
			t.Fatal(err)
		}
		if err := call(op); err == nil {
			t.Fatalf("%s succeeded", name)
		}
		if n := ownerOpCount(owner); n != 0 {
			t.Fatalf("%s left %d tags", name, n)
		}
	}
	if _, err := os.Stat(missing); err == nil {
		t.Fatal("a refused call wrote its sink")
	}
}

// The tag table is bounded: when it is full a new tag is refused (the request fails closed) and no live tag is evicted.
func TestOwnerTagTableRefusesWhenFull(t *testing.T) {
	owner := testOwner(t)
	g := PenOwnerGeneration(owner)
	live := make([]*Op, 0, maxPenOwnerOps)
	for range maxPenOwnerOps {
		op := NewOp()
		if err := op.SetOwner(owner, g); err != nil {
			t.Fatal(err)
		}
		live = append(live, op)
	}
	if err := NewOp().SetOwner(owner, g); !errors.Is(err, errOwnerBusy) {
		t.Fatalf("a tag beyond the bound = %v, want errOwnerBusy", err)
	}
	if n := ownerOpCount(owner); n != maxPenOwnerOps {
		t.Fatalf("tags = %d after a refused one, want %d", n, maxPenOwnerOps)
	}
	next := CommitPenOwnerRetirement(owner)
	if n := SweepPenOwner(owner, next); n != maxPenOwnerOps {
		t.Fatalf("sweep stopped %d tagged ops, want %d", n, maxPenOwnerOps)
	}
	for _, op := range live {
		if !op.isStopped() {
			t.Fatal("a tagged op of the retired generation was not stopped")
		}
		op.untagOwner()
	}
}

// A dial set up before the commit that reaches the network after it never starts: the fence is checked right before
// attempt.Dial on both dial paths (after observedDial took the direct-address cache), so no relay or direct
// connection is made with the retired key.
func TestARetiredDialNeverReachesTheNetwork(t *testing.T) {
	ln, err := net.Listen("tcp4", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer ln.Close()
	var accepted atomic.Int32
	go func() {
		for {
			c, err := ln.Accept()
			if err != nil {
				return
			}
			accepted.Add(1)
			_ = c.Close()
		}
	}()
	id, err := mobile.NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	peer, err := mobile.NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	node, err := mobile.NewNode(strings.Repeat("c", 26), peer.NoisePub(), "ws://"+ln.Addr().String())
	if err != nil {
		t.Fatal(err)
	}
	owner := testOwner(t)
	g := PenOwnerGeneration(owner)
	fence := ownerDialFence{owner: lookupPenOwner(owner, false), gen: g}
	if fence.Canceled() {
		t.Fatal("a current generation reads as cancelled")
	}
	attempt := newFencedDialAttempt(fence)
	defer releaseDialAttempt(attempt)
	CommitPenOwnerRetirement(owner)
	if !fence.Canceled() {
		t.Fatal("the retired generation does not cancel its dial")
	}
	if _, err := defaultTunnelDial(attempt, id, node, "goat2", 2000); !errors.Is(err, errOwnerRetired) {
		t.Fatalf("pool dial = %v, want errOwnerRetired", err)
	}
	ctx := withOwnerDialFence(context.Background(), fence)
	if _, err := defaultProxyDial(ctx, id, node, "goat2", 2*time.Second); !errors.Is(err, errOwnerRetired) {
		t.Fatalf("proxy dial = %v, want errOwnerRetired", err)
	}
	// discipline-allow: test-fixed-sleep Grace for a connection that should never come; the assertion is that none arrives.
	time.Sleep(100 * time.Millisecond)
	if n := accepted.Load(); n != 0 {
		t.Fatalf("the retired key reached the network %d times", n)
	}
}

// A retirement committed after a request acquired its session, before it wrote: the request is refused before its
// first byte (GOAT 1 penFetch rechecks after acquisition), and the session is not kept.
func TestRetireAfterAcquireRefusesTheWrite(t *testing.T) {
	h := newFakeTunnelHost(t, echoPathHandler)
	p := useRetainingTestPool(t, h, time.Minute, time.Minute)
	idAcc, node := testPeers(t)
	owner := testOwner(t)
	g := PenOwnerGeneration(owner)
	op := NewOp()
	if err := op.SetOwner(owner, g); err != nil {
		t.Fatal(err)
	}
	defer op.untagOwner()
	ran := false
	r := p.exchange(op, idAcc, node, "goat2", 10_000, func() { CommitPenOwnerRetirement(owner) }, nil, func(c *tunnelConn) (any, error) {
		ran = true
		return nil, nil
	})
	if !errors.Is(r.err, errOwnerRetired) || ran {
		t.Fatalf("exchange = %v (ran %v), want errOwnerRetired before the write", r.err, ran)
	}
	waitFor(t, "the session to close", func() bool { return h.closedConns() == 1 })

	// The last check is right before the first byte: a pooled connection of a retired pool refuses to start a request.
	c := newTunnelConn(&fakeStream{Conn: newNopConn()})
	defer c.Close() // ends the idle watch's read
	c.np = &nodePool{owner: lookupPenOwner(owner, false), ownerGen: g}
	if err := c.startRequest(); !errors.Is(err, errOwnerRetired) {
		t.Fatalf("startRequest on a retired pool = %v", err)
	}
}

// nopConn takes every write and blocks reads until it is closed.
type nopConn struct {
	net.Conn
	done chan struct{}
	once *sync.Once
}

func newNopConn() nopConn { return nopConn{done: make(chan struct{}), once: &sync.Once{}} }

func (c nopConn) Read([]byte) (int, error)  { <-c.done; return 0, io.EOF }
func (nopConn) Write(p []byte) (int, error) { return len(p), nil }
func (c nopConn) Close() error              { c.once.Do(func() { close(c.done) }); return nil }

// Two local players that stop reading hold both stream slots of the account's routes. Retiring the account frees them
// at once, so self-paired playback is not blocked behind a write that never ends.
func TestRetireFreesTheSlotsOfPlayersThatStopReading(t *testing.T) {
	idAcc, node := makeTestIdentityAndNode(t)
	idSelf, _ := makeTestIdentityAndNode(t)
	endless := func(_ context.Context, id *mobile.Identity, _ *mobile.Node, _ string, _ time.Duration) (io.ReadWriteCloser, error) {
		client, server := net.Pipe()
		go func() {
			defer server.Close()
			if _, err := http.ReadRequest(bufio.NewReader(server)); err != nil {
				return
			}
			if id == idSelf {
				_, _ = fmt.Fprintf(server, "HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\nself")
				return
			}
			_, _ = fmt.Fprintf(server, "HTTP/1.1 200 OK\r\nContent-Type: video/mp4\r\nConnection: close\r\n\r\n")
			chunk := make([]byte, 64*1024)
			for {
				if _, err := server.Write(chunk); err != nil {
					return
				}
			}
		}()
		return client, nil
	}
	proxy, err := newMediaProxyWithDialer(endless, 5*time.Second, 30*time.Second)
	if err != nil {
		t.Fatal(err)
	}
	defer proxy.Close()
	owner := testOwner(t)
	g := PenOwnerGeneration(owner)
	accURL, err := proxy.RegisterOwnedRoute(idAcc, node, "goat2", "/a.mp4", owner, g)
	if err != nil {
		t.Fatal(err)
	}
	selfURL, err := proxy.RegisterRoute(idSelf, node, "goat2", "/a.mp4")
	if err != nil {
		t.Fatal(err)
	}
	u, err := url.Parse(accURL)
	if err != nil {
		t.Fatal(err)
	}
	for range 2 {
		c, err := net.Dial("tcp4", u.Host)
		if err != nil {
			t.Fatal(err)
		}
		defer c.Close()
		// A player that asks and never reads.
		_, _ = fmt.Fprintf(c, "GET %s HTTP/1.1\r\nHost: %s\r\n\r\n", u.Path, u.Host)
	}
	waitFor(t, "both slots to be taken", func() bool { return len(proxy.sem) == maxProxyStreams })
	next := CommitPenOwnerRetirement(owner)
	SweepPenOwner(owner, next)
	client := &http.Client{Timeout: 3 * time.Second}
	resp, err := client.Get(selfURL)
	if err != nil {
		t.Fatalf("self-paired playback is blocked behind the retired players: %v", err)
	}
	body, _ := io.ReadAll(resp.Body)
	resp.Body.Close()
	if string(body) != "self" {
		t.Fatalf("self-paired body %q", body)
	}
}

// A proxy dial that comes up after the commit never writes its request: the generation is checked right before the
// first upstream write, and the player gets 410.
func TestARetiredProxyDialNeverWritesItsRequest(t *testing.T) {
	idAcc, node := makeTestIdentityAndNode(t)
	gate := make(chan struct{})
	dialing := make(chan struct{}, 1)
	var wrote atomic.Int32
	dial := func(_ context.Context, _ *mobile.Identity, _ *mobile.Node, _ string, _ time.Duration) (io.ReadWriteCloser, error) {
		dialing <- struct{}{}
		<-gate
		client, server := net.Pipe()
		go func() {
			defer server.Close()
			if _, err := http.ReadRequest(bufio.NewReader(server)); err != nil {
				return
			}
			wrote.Add(1)
			_, _ = fmt.Fprintf(server, "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
		}()
		return client, nil
	}
	proxy, err := newMediaProxyWithDialer(dial, 5*time.Second, 5*time.Second)
	if err != nil {
		t.Fatal(err)
	}
	defer proxy.Close()
	owner := testOwner(t)
	accURL, err := proxy.RegisterOwnedRoute(idAcc, node, "goat2", "/a.mp4", owner, PenOwnerGeneration(owner))
	if err != nil {
		t.Fatal(err)
	}
	status := make(chan int, 1)
	go func() {
		resp, err := http.Get(accURL)
		if err != nil {
			status <- -1
			return
		}
		resp.Body.Close()
		status <- resp.StatusCode
	}()
	<-dialing
	CommitPenOwnerRetirement(owner) // committed; the sweep has not run
	close(gate)
	if got := <-status; got != http.StatusGone {
		t.Fatalf("the player got %d, want 410", got)
	}
	// discipline-allow: test-fixed-sleep Grace for an upstream write that should never come; the assertion is that none arrives.
	time.Sleep(50 * time.Millisecond)
	if n := wrote.Load(); n != 0 {
		t.Fatalf("the retired key's request reached the node %d times", n)
	}
}

// A request cancelled by the retirement must not leave its write deadline behind on a kept-alive player connection:
// the next request on that connection (self-paired playback) gets its whole response. proxyWriteCancelHook holds the
// cancellation callback so it runs after the handler would otherwise have returned.
func TestACancelledRequestsWriteDeadlineNeverHitsTheNextResponse(t *testing.T) {
	idAcc, node := makeTestIdentityAndNode(t)
	idSelf, _ := makeTestIdentityAndNode(t)
	selfDialing := make(chan struct{}, 1)
	selfGo := make(chan struct{})
	dial := func(ctx context.Context, id *mobile.Identity, _ *mobile.Node, _ string, _ time.Duration) (io.ReadWriteCloser, error) {
		if id == idAcc {
			<-ctx.Done()
			return nil, ctx.Err()
		}
		selfDialing <- struct{}{}
		<-selfGo
		client, server := net.Pipe()
		go func() {
			defer server.Close()
			if _, err := http.ReadRequest(bufio.NewReader(server)); err != nil {
				return
			}
			_, _ = fmt.Fprintf(server, "HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\nself")
		}()
		return client, nil
	}
	proxy, err := newMediaProxyWithDialer(dial, 5*time.Second, 5*time.Second)
	if err != nil {
		t.Fatal(err)
	}
	defer proxy.Close()
	entered := make(chan struct{})
	release := make(chan struct{})
	var held sync.Once
	proxyWriteCancelHook = func() {
		// Holds the first cancellation callback (the retired account request's) only.
		held.Do(func() {
			close(entered)
			<-release
		})
	}
	defer func() { proxyWriteCancelHook = nil }()
	owner := testOwner(t)
	accURL, err := proxy.RegisterOwnedRoute(idAcc, node, "goat2", "/a.mp4", owner, PenOwnerGeneration(owner))
	if err != nil {
		t.Fatal(err)
	}
	selfURL, err := proxy.RegisterRoute(idSelf, node, "goat2", "/a.mp4")
	if err != nil {
		t.Fatal(err)
	}
	ua, _ := url.Parse(accURL)
	us, _ := url.Parse(selfURL)
	conn, err := net.Dial("tcp4", ua.Host)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	_, _ = fmt.Fprintf(conn, "GET %s HTTP/1.1\r\nHost: %s\r\n\r\n", ua.Path, ua.Host)
	waitFor(t, "the account request to dial", func() bool {
		proxy.mu.Lock()
		defer proxy.mu.Unlock()
		return len(proxy.streams) == 1
	})
	SweepPenOwner(owner, CommitPenOwnerRetirement(owner))
	<-entered
	_, _ = fmt.Fprintf(conn, "GET %s HTTP/1.1\r\nHost: %s\r\n\r\n", us.Path, us.Host)
	// Without the join the account handler has returned and the self request is already being served: let the held
	// callback run in the middle of it. With the join the self request starts only after the callback ran.
	select {
	case <-selfDialing:
	case <-time.After(200 * time.Millisecond):
	}
	close(release)
	// discipline-allow: test-fixed-sleep Gives the released callback time to set its deadline before the self response is written.
	time.Sleep(20 * time.Millisecond)
	close(selfGo)
	_ = conn.SetReadDeadline(time.Now().Add(5 * time.Second))
	br := bufio.NewReader(conn)
	first, err := http.ReadResponse(br, nil)
	if err != nil {
		t.Fatalf("the account response: %v", err)
	}
	_, _ = io.Copy(io.Discard, first.Body)
	first.Body.Close()
	if first.StatusCode == http.StatusOK {
		t.Fatal("the retired account request answered 200")
	}
	second, err := http.ReadResponse(br, nil)
	if err != nil {
		t.Fatalf("the self-paired response on the same connection was lost: %v", err)
	}
	body, err := io.ReadAll(second.Body)
	second.Body.Close()
	if err != nil || string(body) != "self" {
		t.Fatalf("self-paired body %q, %v", body, err)
	}
}
