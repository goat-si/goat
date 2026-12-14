package penbridge

import (
	"bufio"
	"context"
	"errors"
	"io"
	"strings"
	"sync"
	"sync/atomic"
	"time"

	"github.com/goat-si/goat/apps/pen/mobile"
)

// The HTTP tunnel's session pool (mobile PRD Phase 0). Every image, video, voice or file request used to dial a fresh
// Pen session (a relay WebSocket plus a Noise handshake: several round trips) and close it after one response. The pool
// keeps a finished session open as an HTTP/1.1 keep-alive connection to the host's phone router and hands it to the
// next request for the same node, so a burst of requests costs one dial.
//
// Bounds come from the contract's phone slots ("Phone slots": 4 per phone key, 8 per path, 12 per node): every open
// session holds one, and the phone's WebSocket needs its own, so a node never has more than tunnelPoolMaxLive sessions
// (busy or dialing), no more than the tunnel's two concurrent requests opened before.
//
// Idle retention keeps one session per node for tunnelPoolIdleTimeout after its last request (tunnelPoolMaxIdle 1), so
// a burst of media requests costs one dial. A kept session holds one of the phone's 4 slots at the node. From Pen
// contract v1.6 (4d44f3cefb4) a node answers a dial that finds no free slot with 4429 (busy), which the phone
// retries and which leaves a path race running, never 4401 (no longer listed); retention was off (0) until a
// published Nightly carried that node (coordinator decision 2026-12-04). A node older than v1.6 still answers 4401.
const (
	tunnelPoolMaxLive     = 2
	tunnelPoolMaxIdle     = 1
	tunnelPoolIdleTimeout = 30 * time.Second
	// tunnelPoolBusyGrace is how long a request waits for a busy session before a second one is dialed: short
	// requests queue behind each other on one warm session, a long transfer does not hold the others up.
	tunnelPoolBusyGrace = 250 * time.Millisecond
	// tunnelPoolSleepGap is the difference between wall-clock and monotonic idle time that marks a device sleep (the
	// monotonic clock may stop while the wall clock runs): sockets rarely survive one, so the session is dropped.
	tunnelPoolSleepGap = 2 * time.Second
	// tunnelPoolCloseIdleWait bounds how long a dial waits for the node's idle sessions to close (closeIdleForNode). A
	// live path closes in a round trip, well inside it even on a slow cellular link; a path that died while the app was
	// in the background answers nothing, and its close handshake (5 s + 5 s) would hold the dial while freeing no slot
	// the node still counts.
	tunnelPoolCloseIdleWait = time.Second
)

var (
	errPoolCancelled = errors.New("cancelled")
	// errSpoiled: the host sent a byte, or the stream ended, while no request was being written on it (GOAT 1 H42).
	errSpoiled = errors.New("penbridge: the pooled session sent bytes or ended before the request was written")
)

// penStream is a Pen service stream as the pool sees it: a byte stream that can say whether it is still fit to carry
// another request (open in both directions, nothing unread).
type penStream interface {
	io.ReadWriteCloser
	idleOK() bool
}

type tunnelDialFunc func(attempt *mobile.DialAttempt, id *mobile.Identity, node *mobile.Node, service string, timeoutMs int) (penStream, error)

func defaultTunnelDial(attempt *mobile.DialAttempt, id *mobile.Identity, node *mobile.Node, service string, timeoutMs int) (penStream, error) {
	stream, err := observedDial(id, node, func() (*mobile.Stream, error) {
		return attempt.Dial(id, node, service, timeoutMs)
	})
	if err != nil {
		return nil, classifyOpen(err)
	}
	return &streamIO{stream: stream}, nil
}

// tunnelPool is the process-wide pool the HTTP tunnel uses.
var tunnelPool = newSessionPool(defaultTunnelDial)

// EvictTunnelSessions interrupts pending HTTP setup, drops idle sessions and keeps busy ones out of the pool,
// so the next request dials fresh, and retires the relay's multiplexed tunnels (they take no new session and close
// with their last one). Call it when the app returns from a long background stay or the network path changed: the OS
// may have killed the sockets without the sessions noticing yet. It returns how many idle sessions it closed.
func EvictTunnelSessions() int {
	mobile.RetireTunnels()
	return tunnelPool.evict()
}

// tunnelConn is one HTTP/1.1 connection over a Pen stream. Its buffered reader lives as long as the stream.
//
// While no request is being written, one pending read (the idle watch, GOAT 1 penFetch.ts H42) waits for the next
// byte: a byte, or the stream's end, that comes before this side starts writing spoils the connection, so bytes left
// over from an earlier response can never be read as the next request's response, and a session that died while idle
// is known before it is used. The exchange waits for that read to return before it reads the response itself.
type tunnelConn struct {
	rw   io.ReadWriteCloser
	br   *bufio.Reader
	read atomic.Int64

	watch    chan struct{} // closes when the idle watch's read returned
	sending  atomic.Bool   // this side began writing the current request
	spoiled  atomic.Bool   // the watch returned while no request was being written
	watchErr error         // the watch read's error (nil: a byte arrived); read after watch closed

	// Set per exchange by its owner (one request at a time).
	mark        int64
	reusable    bool
	writeFailed bool
	notSent     bool // the exchange stopped before writing a byte (a spoiled connection)
	timedOut    bool

	// Guarded by sessionPool.mu.
	np        *nodePool
	epoch     uint64
	idleAt    time.Time
	idleGen   uint64
	idleTimer *time.Timer

	closeOnce sync.Once
	closeErr  error
}

type countingReader struct{ c *tunnelConn }

func (r countingReader) Read(p []byte) (int, error) {
	n, err := r.c.rw.Read(p)
	r.c.read.Add(int64(n))
	return n, err
}

func newTunnelConn(rw io.ReadWriteCloser) *tunnelConn {
	c := &tunnelConn{rw: rw}
	c.br = bufio.NewReader(countingReader{c})
	c.startWatch()
	return c
}

// startWatch arms the idle watch; the previous one must have returned (the exchange waited for it).
func (c *tunnelConn) startWatch() {
	c.sending.Store(false)
	ch := make(chan struct{})
	c.watch = ch
	go func() {
		_, err := c.br.Peek(1)
		c.watchErr = err
		if !c.sending.Load() {
			c.spoiled.Store(true)
		}
		close(ch)
	}()
}

// startRequest is called before the first byte of a request: it refuses a spoiled connection.
func (c *tunnelConn) startRequest() error {
	if c.spoiled.Load() {
		c.notSent = true
		return errSpoiled
	}
	c.sending.Store(true)
	return nil
}

// awaitResponse waits for the idle watch to see the response's first byte (or the stream's end) and reports a byte
// that came before the request was being written.
func (c *tunnelConn) awaitResponse() error {
	<-c.watch
	if c.spoiled.Load() {
		return errSpoiled
	}
	return nil
}

func (c *tunnelConn) Write(p []byte) (int, error) {
	return c.rw.Write(p)
}

func (c *tunnelConn) Close() error {
	c.closeOnce.Do(func() { c.closeErr = c.rw.Close() })
	return c.closeErr
}

// begin starts one request/response exchange.
func (c *tunnelConn) begin() {
	c.mark = c.read.Load()
	c.reusable, c.writeFailed, c.notSent, c.timedOut = false, false, false, false
}

// gotResponseBytes reports whether the current exchange received any byte from the host.
func (c *tunnelConn) gotResponseBytes() bool { return c.read.Load() > c.mark }

// healthy reports whether an idle connection can carry another request: its idle watch saw nothing, and the stream
// has neither ended nor broken nor holds unread bytes.
func (c *tunnelConn) healthy() bool {
	if c.spoiled.Load() {
		return false
	}
	s, ok := c.rw.(penStream)
	return ok && s.idleOK()
}

type poolResult struct {
	c      *tunnelConn
	reused bool
	err    error
}

type poolDial func(*mobile.DialAttempt) (penStream, error)

type poolWaiter struct {
	stop <-chan struct{}
	dial poolDial
	ch   chan poolResult
	// urgent: this waiter may make a second session dial (it waited out the busy grace, or retries a dead session).
	urgent bool
	done   bool
}

type nodePool struct {
	key     string
	idle    []*tunnelConn
	live    int // sessions open (busy or idle), not counting a dial in flight
	dialing *mobile.DialAttempt
	waiters []*poolWaiter
}

type sessionPool struct {
	dialFn      tunnelDialFunc
	maxLive     int
	maxIdle     int
	idleTimeout time.Duration
	busyGrace   time.Duration
	now         func() time.Time

	dials atomic.Int64

	mu    sync.Mutex
	epoch uint64
	nodes map[string]*nodePool
}

func newSessionPool(dial tunnelDialFunc) *sessionPool {
	return &sessionPool{
		dialFn:      dial,
		maxLive:     tunnelPoolMaxLive,
		maxIdle:     tunnelPoolMaxIdle,
		idleTimeout: tunnelPoolIdleTimeout,
		busyGrace:   tunnelPoolBusyGrace,
		now:         time.Now,
		nodes:       map[string]*nodePool{},
	}
}

func tunnelPoolKey(id *mobile.Identity, node *mobile.Node, service string) string {
	return id.NoisePub() + "|" + node.NodeID() + "|" + node.NoisePub() + "|" + service
}

// acquire returns a session for key: an idle one (reused), the result of a dial, or one another request released.
// fresh skips idle sessions and may dial at once (a retry after a reused session turned out dead). stop abandons the
// wait.
func (p *sessionPool) acquire(key string, fresh bool, stop <-chan struct{}, dial poolDial) (*tunnelConn, bool, error) {
	p.mu.Lock()
	select {
	case <-stop:
		p.mu.Unlock()
		return nil, false, errPoolCancelled
	default:
	}
	np := p.nodes[key]
	if np == nil {
		np = &nodePool{key: key}
		p.nodes[key] = np
	}
	if !fresh {
		if c := p.takeIdleLocked(np); c != nil {
			p.mu.Unlock()
			return c, true, nil
		}
	}
	w := &poolWaiter{stop: stop, dial: dial, ch: make(chan poolResult, 1), urgent: fresh}
	np.waiters = append(np.waiters, w)
	p.maybeDialLocked(np)
	p.mu.Unlock()

	var graceC <-chan time.Time
	if !fresh {
		grace := time.NewTimer(p.busyGrace)
		defer grace.Stop()
		graceC = grace.C
	}
	for {
		select {
		case r := <-w.ch:
			return r.c, r.reused, r.err
		case <-graceC:
			graceC = nil
			p.mu.Lock()
			if !w.done {
				w.urgent = true
				p.maybeDialLocked(np)
			}
			p.mu.Unlock()
		case <-stop:
			p.mu.Lock()
			if !w.done {
				w.done = true
				np.removeWaiter(w)
				p.gcLocked(np)
				p.mu.Unlock()
				return nil, false, errPoolCancelled
			}
			p.mu.Unlock()
			if r := <-w.ch; r.c != nil {
				// Handed over just as this request gave up: it is unused, so it goes back for the next one.
				r.c.reusable = true
				p.release(r.c)
			}
			return nil, false, errPoolCancelled
		}
	}
}

func (np *nodePool) removeWaiter(w *poolWaiter) {
	for i, x := range np.waiters {
		if x == w {
			np.waiters = append(np.waiters[:i], np.waiters[i+1:]...)
			return
		}
	}
}

// maybeDialLocked starts the node's one dial when a waiter needs it: nothing is open, or a waiter waited out the busy
// grace, and the node is below its session cap.
func (p *sessionPool) maybeDialLocked(np *nodePool) {
	if np.dialing != nil || np.live >= p.maxLive {
		return
	}
	// Use the latest live request's paths and timeout. A stopped waiter may
	// still be queued while its acquire goroutine waits for the pool lock.
	var dial poolDial
	need := false
	for _, w := range np.waiters {
		select {
		case <-w.stop:
			continue
		default:
		}
		dial = w.dial
		need = need || np.live == 0 || w.urgent
	}
	if !need {
		return
	}
	attempt := mobile.NewDialAttempt(nil)
	np.dialing = attempt
	epoch := p.epoch
	p.dials.Add(1)
	go func() {
		s, err := dial(attempt)
		_ = attempt.Close()
		p.mu.Lock()
		defer p.mu.Unlock()
		np.dialing = nil
		if epoch != p.epoch && evictedSetupError(err) {
			// No HTTP bytes were sent. An open on the new path may already
			// be waiting behind this one. Keep the original Op deadlines.
			p.maybeDialLocked(np)
			p.gcLocked(np)
			return
		}
		if err == nil && epoch != p.epoch {
			// Dialed before an eviction (a network path change): it may sit on the old path. Dial again.
			np.live++
			p.dropLocked(np, newTunnelConn(s))
			return
		}
		if err != nil {
			// One dial answers every request waiting on it: a node that is offline fails them all at once. With a session
			// still busy, the requests that asked for this dial (they waited out the busy grace) get its failure; the
			// others keep waiting for that session.
			kept := np.waiters[:0]
			for _, w := range np.waiters {
				switch {
				case w.done:
				case np.live == 0 || w.urgent:
					w.done = true
					w.ch <- poolResult{err: err}
				default:
					kept = append(kept, w)
				}
			}
			np.waiters = kept
			p.gcLocked(np)
			return
		}
		c := newTunnelConn(s)
		c.np = np
		c.epoch = epoch
		np.live++
		if !p.handLocked(np, c, false) {
			p.putIdleLocked(np, c)
		}
		p.maybeDialLocked(np)
	}()
}

// During handshake receive Pen reports context cancellation as timeout
// (4408). Only an explicit eviction makes either result replaceable. Never
// replace a refusal, crypto failure, offline answer or capacity error.
func evictedSetupError(err error) bool {
	code := mobile.RelayCloseCode(err)
	return code == 4408 || (code == 0 && errors.Is(err, context.Canceled))
}

// handLocked gives c to the oldest waiter, if any.
func (p *sessionPool) handLocked(np *nodePool, c *tunnelConn, reused bool) bool {
	for len(np.waiters) > 0 {
		w := np.waiters[0]
		np.waiters = np.waiters[1:]
		if w.done {
			continue
		}
		w.done = true
		w.ch <- poolResult{c: c, reused: reused}
		return true
	}
	return false
}

// release returns c after an exchange: to a waiting request or the idle list when the exchange left it reusable,
// otherwise it closes it.
func (p *sessionPool) release(c *tunnelConn) {
	np := c.np
	if np == nil {
		_ = c.Close()
		return
	}
	p.mu.Lock()
	defer p.mu.Unlock()
	if !c.reusable || c.epoch != p.epoch || !c.healthy() {
		p.dropLocked(np, c)
		p.maybeDialLocked(np)
		p.gcLocked(np)
		return
	}
	c.reusable = false
	c.startWatch()
	if p.handLocked(np, c, true) {
		return
	}
	p.putIdleLocked(np, c)
}

// dropLocked closes c in the background. It stays counted in np.live until its Close returns, so a node never has
// more than maxLive sessions open, closing ones included.
func (p *sessionPool) dropLocked(np *nodePool, c *tunnelConn) {
	go func() {
		_ = c.Close()
		p.closed(np)
	}()
}

// closed uncounts a session whose Close returned and lets a waiting request dial in its place.
func (p *sessionPool) closed(np *nodePool) {
	p.mu.Lock()
	defer p.mu.Unlock()
	np.live--
	p.maybeDialLocked(np)
	p.gcLocked(np)
}

func (p *sessionPool) putIdleLocked(np *nodePool, c *tunnelConn) {
	if c.epoch != p.epoch || len(np.idle) >= p.maxIdle {
		p.dropLocked(np, c)
		p.gcLocked(np)
		return
	}
	c.idleAt = p.now()
	c.idleGen++
	gen := c.idleGen
	np.idle = append(np.idle, c)
	c.idleTimer = time.AfterFunc(p.idleTimeout, func() {
		p.mu.Lock()
		defer p.mu.Unlock()
		if c.idleGen != gen || !np.removeIdle(c) {
			return
		}
		p.dropLocked(np, c)
		p.gcLocked(np)
	})
}

func (np *nodePool) removeIdle(c *tunnelConn) bool {
	for i, x := range np.idle {
		if x == c {
			np.idle = append(np.idle[:i], np.idle[i+1:]...)
			return true
		}
	}
	return false
}

// takeIdleLocked pops the newest idle session that still looks alive, closing the ones that do not.
func (p *sessionPool) takeIdleLocked(np *nodePool) *tunnelConn {
	for len(np.idle) > 0 {
		c := np.idle[len(np.idle)-1]
		np.idle = np.idle[:len(np.idle)-1]
		c.idleGen++
		if c.idleTimer != nil {
			c.idleTimer.Stop()
		}
		if p.idleFreshLocked(c) {
			return c
		}
		p.dropLocked(np, c)
	}
	return nil
}

// idleFreshLocked is the health check before reuse: within the idle timeout by both clocks (a timer does not fire while
// the app is suspended, so the age is checked here too), no device sleep in between, and a stream still open.
func (p *sessionPool) idleFreshLocked(c *tunnelConn) bool {
	now := p.now()
	mono := now.Sub(c.idleAt)
	wall := now.Round(0).Sub(c.idleAt.Round(0))
	if mono < 0 || wall < 0 || mono >= p.idleTimeout || wall >= p.idleTimeout {
		return false
	}
	if wall-mono > tunnelPoolSleepGap {
		return false
	}
	return c.epoch == p.epoch && c.healthy()
}

func (p *sessionPool) gcLocked(np *nodePool) {
	if np.live == 0 && np.dialing == nil && len(np.waiters) == 0 && len(np.idle) == 0 && p.nodes[np.key] == np {
		delete(p.nodes, np.key)
	}
}

func (p *sessionPool) evict() int {
	p.mu.Lock()
	defer p.mu.Unlock()
	p.epoch++
	n := 0
	for _, np := range p.nodes {
		if np.dialing != nil {
			// Close cancels setup only. Keep the slot until Dial returns.
			_ = np.dialing.Close()
		}
		for _, c := range np.idle {
			c.idleGen++
			if c.idleTimer != nil {
				c.idleTimer.Stop()
			}
			p.dropLocked(np, c)
			n++
		}
		np.idle = nil
		p.gcLocked(np)
	}
	return n
}

// closeIdleForNode closes every idle session the phone key id holds to node, all at once, and waits for them up to
// tunnelPoolCloseIdleWait. A dial that needs a phone slot of its own (the phone's WebSocket, a pairing) calls it first:
// an idle HTTP session must not be the slot that makes the node refuse that dial (contract "Phone slots": 4 per phone
// key, and a racing dial holds one per path). A close still running after the wait goes on behind the dial. If the
// node still counts that slot when the dial reaches it, that path answers 4429 (busy) while the race keeps its other
// paths, and an open that fails anyway is retried by the app's reconnect backoff, as any refused open is.
func (p *sessionPool) closeIdleForNode(id *mobile.Identity, node *mobile.Node) {
	prefix := id.NoisePub() + "|" + node.NodeID() + "|"
	var closing []idleClose
	p.mu.Lock()
	for key, np := range p.nodes {
		if !strings.HasPrefix(key, prefix) {
			continue
		}
		for _, c := range np.idle {
			c.idleGen++
			if c.idleTimer != nil {
				c.idleTimer.Stop()
			}
			closing = append(closing, idleClose{np, c})
		}
		np.idle = nil
	}
	p.mu.Unlock()
	if len(closing) == 0 {
		return
	}
	done := make(chan struct{}, len(closing))
	for _, ic := range closing {
		go func() {
			_ = ic.c.Close()
			p.closed(ic.np)
			done <- struct{}{}
		}()
	}
	wait := time.NewTimer(tunnelPoolCloseIdleWait)
	defer wait.Stop()
	for range closing {
		select {
		case <-done:
		case <-wait.C:
			return
		}
	}
}

type idleClose struct {
	np *nodePool
	c  *tunnelConn
}

// exchange runs one HTTP exchange for (id, node, service) on a pooled session. A reused session that fails before the
// host sent a byte (it died while idle: the OS killed its socket in background, or the host closed it) is replaced by a
// fresh dial once, when retry allows it for that failure. o's cancellation closes the session in use.
func (p *sessionPool) exchange(
	o *Op,
	id *mobile.Identity,
	node *mobile.Node,
	service string,
	timeoutMs int,
	touch func(),
	retry func(c *tunnelConn) bool,
	run func(c *tunnelConn) (any, error),
) openResult {
	key := tunnelPoolKey(id, node, service)
	dial := func(attempt *mobile.DialAttempt) (penStream, error) {
		return p.dialFn(attempt, id, node, service, timeoutMs)
	}
	for attempt := 0; ; attempt++ {
		c, reused, err := p.acquire(key, attempt > 0, o.stopped, dial)
		if err != nil {
			return openResult{err: err}
		}
		if touch != nil {
			touch()
		}
		if !o.attach(c) {
			c.reusable = false
			p.release(c)
			return openResult{err: errors.New("cancelled")}
		}
		c.begin()
		v, runErr := run(c)
		if !o.detach(c) {
			// The op was cancelled meanwhile and its close of c may still be running.
			c.reusable = false
		}
		// A spoiled session never got a byte of the request: any request moves on. Otherwise only a reused session that
		// died before the host answered, and only as far as retry allows for the request.
		retryable := runErr != nil && attempt == 0 && !c.timedOut &&
			(c.notSent || (reused && !c.gotResponseBytes() && retry(c)))
		p.release(c)
		if retryable && !o.isStopped() {
			continue
		}
		if runErr != nil {
			return openResult{err: runErr}
		}
		return openResult{value: v}
	}
}

func (s *streamIO) idleOK() bool {
	// s.pending belongs to the reader (the idle watch may be in Read): the stream's own state says enough.
	return !s.stream.Ended() && !s.stream.Unread()
}
