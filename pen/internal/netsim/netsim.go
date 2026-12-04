// Package netsim shapes a phone's network in tests (backlog P1 "Network-profile CI gates for mobile latency"). A Link
// is one phone's access network: every connection the phone opens (to a relay, or to a node's direct listener) goes
// through a local proxy of that Link, and all of them share its bandwidth in each direction, its round trip time,
// its jitter and its losses, so a bulk transfer on one connection delays the control messages on another as it does
// on a real cellular link. It needs no root and no kernel queueing discipline (netem, dnctl), so it runs in any
// go test.
//
// The model, per direction: a chunk read from the sender is transmitted when the link is free (shared bandwidth),
// then arrives half a round trip later plus a random jitter. A lost chunk arrives one retransmission stall late (TCP
// retransmits it), and everything behind it on that connection waits for it (head-of-line blocking). Arrival order
// on a connection is always kept. A blackholed link delivers nothing and keeps every socket open, as when a phone
// walks out of Wi-Fi; Cut closes every connection at once, as a network change that resets them.
package netsim

import (
	"errors"
	"io"
	"math/rand/v2"
	"net"
	"sync"
	"time"
)

// Profile is the network a Link imitates.
type Profile struct {
	Name string
	// RTT is the round trip the link adds (half each way).
	RTT time.Duration
	// Jitter is the most a chunk's one-way delay can grow, drawn uniformly per chunk.
	Jitter time.Duration
	// UpBytesPerSec and DownBytesPerSec bound the link (phone to network, network to phone); 0 is unbounded.
	UpBytesPerSec, DownBytesPerSec int
	// Loss is the share of chunks that arrive one Stall late.
	Loss float64
	// Stall is a lost chunk's extra delay (a TCP retransmission timeout); zero is max(200 ms, 2 RTT).
	Stall time.Duration
	// Direct says whether the node's direct addresses (LAN, Tailscale) are reachable; false is a CGNAT network on
	// which only relays answer: a direct candidate's connection opens and then hears nothing.
	Direct bool
	// Handoff, when set, is how long the link is blackholed before the phone moves to another network.
	Handoff time.Duration
	// BufferBytes bounds the bottleneck's queue per direction (with a bandwidth bound): a sender whose bytes would
	// queue longer than BufferBytes takes to drain waits, as TCP's flow control makes it. 0 is unbounded.
	BufferBytes int
}

// QueueDelay is the longest a byte waits in the bottleneck queue of the slower direction (0 when unbounded).
func (p Profile) QueueDelay() time.Duration {
	slow := min(p.UpBytesPerSec, p.DownBytesPerSec)
	if p.BufferBytes == 0 || slow == 0 {
		return 0
	}
	return time.Duration(int64(p.BufferBytes) * int64(time.Second) / int64(slow))
}

// The profiles of the backlog row. Values are deliberately round: they are the budgets' inputs, not measurements.
var (
	// LAN: the phone on the host's Wi-Fi.
	LAN = Profile{Name: "lan", RTT: 4 * time.Millisecond, Jitter: 2 * time.Millisecond, Direct: true}
	// Good5G: 100/20 Mbit/s, 40 ms, the host reachable on its overlay (Tailscale) address.
	Good5G = Profile{Name: "good-5g", RTT: 40 * time.Millisecond, Jitter: 10 * time.Millisecond,
		UpBytesPerSec: 2_500_000, DownBytesPerSec: 12_500_000, BufferBytes: 128 << 10, Direct: true}
	// Lossy4G: 8/2 Mbit/s, 120 ms, 2 % of chunks retransmitted.
	Lossy4G = Profile{Name: "lossy-4g", RTT: 120 * time.Millisecond, Jitter: 40 * time.Millisecond,
		UpBytesPerSec: 250_000, DownBytesPerSec: 1_000_000, Loss: 0.02, BufferBytes: 32 << 10, Direct: true}
	// BlackholeHandoff: good Wi-Fi that goes silent for 3 s before the phone is on cellular.
	BlackholeHandoff = Profile{Name: "blackhole-handoff", RTT: 10 * time.Millisecond, Jitter: 4 * time.Millisecond,
		DownBytesPerSec: 6_000_000, UpBytesPerSec: 2_500_000, BufferBytes: 128 << 10, Direct: true, Handoff: 3 * time.Second}
	// CGNATRelayOnly: cellular behind carrier NAT, no direct path; 80 ms, 20/8 Mbit/s.
	CGNATRelayOnly = Profile{Name: "cgnat-relay-only", RTT: 80 * time.Millisecond, Jitter: 20 * time.Millisecond,
		UpBytesPerSec: 1_000_000, DownBytesPerSec: 2_500_000, BufferBytes: 64 << 10}
)

// Profiles lists the five profiles in the backlog row's order.
func Profiles() []Profile { return []Profile{LAN, Good5G, Lossy4G, BlackholeHandoff, CGNATRelayOnly} }

// chunkSize bounds one read, so a bulk write is spread over many scheduled chunks.
const chunkSize = 16 << 10

// queueChunks bounds what a connection holds in flight per direction; a full queue stops reading from the sender.
const queueChunks = 64

var errClosed = errors.New("netsim: link closed")

// Link is one phone's network. Its zero value is not usable; call New.
type Link struct {
	p    Profile
	seed uint64

	mu         sync.Mutex
	up, down   direction
	blackholed bool
	closed     bool
	n          uint64 // connections accepted so far (seeds each one's randomness)
	scheduled  uint64 // chunks admitted with an arrival time (tests wait on it)
	conns      map[*pair]struct{}
	lns        []net.Listener
	wg         sync.WaitGroup
}

// New makes a link with profile p whose losses and jitter follow seed.
func New(p Profile, seed uint64) *Link {
	if p.Stall == 0 {
		p.Stall = max(200*time.Millisecond, 2*p.RTT)
	}
	return &Link{p: p, seed: seed, conns: map[*pair]struct{}{}}
}

// Profile is the link's profile.
func (l *Link) Profile() Profile { return l.p }

// Proxy listens on a loopback port and forwards every connection to target (host:port) through the link. It returns
// the listening address.
func (l *Link) Proxy(target string) (string, error) { return l.listen(target, false) }

// ProxyDirect is Proxy for a node's direct listener: on a profile without Direct, the connection opens and then
// hears nothing (and nothing it sends arrives), as a LAN or overlay address seen from behind carrier NAT.
func (l *Link) ProxyDirect(target string) (string, error) { return l.listen(target, !l.p.Direct) }

func (l *Link) listen(target string, silent bool) (string, error) {
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		return "", err
	}
	l.mu.Lock()
	if l.closed {
		l.mu.Unlock()
		ln.Close()
		return "", errClosed
	}
	l.lns = append(l.lns, ln)
	l.wg.Add(1)
	l.mu.Unlock()
	go func() {
		defer l.wg.Done()
		for {
			c, err := ln.Accept()
			if err != nil {
				return
			}
			l.accept(c, target, silent)
		}
	}()
	return ln.Addr().String(), nil
}

// direction is one direction's bottleneck: when it is free again, and the order in which senders enter it (a ticket
// per chunk, served first come first served, so a busy sender never starves a quiet one).
type direction struct {
	free          time.Time
	next, serving uint64
	gone          map[uint64]bool // tickets whose sender ended while waiting
}

// pair is one proxied connection: the phone's side and the network's side.
type pair struct {
	phone net.Conn
	rng   *rand.Rand // guarded by Link.mu
	once  sync.Once
	done  chan struct{}

	mu  sync.Mutex
	far net.Conn // set once dialed, unless done closed first
}

func (p *pair) close() {
	p.once.Do(func() {
		p.mu.Lock()
		close(p.done)
		far := p.far
		p.mu.Unlock()
		p.phone.Close()
		if far != nil {
			far.Close()
		}
	})
}

// attach records far as p's network side; it reports false (and closes far) when p already ended.
func (p *pair) attach(far net.Conn) bool {
	p.mu.Lock()
	defer p.mu.Unlock()
	select {
	case <-p.done:
		far.Close()
		return false
	default:
		p.far = far
		return true
	}
}

func (l *Link) accept(c net.Conn, target string, silent bool) {
	l.mu.Lock()
	if l.closed {
		l.mu.Unlock()
		c.Close()
		return
	}
	l.n++
	p := &pair{phone: c, rng: rand.New(rand.NewPCG(l.seed, l.n)), done: make(chan struct{})}
	l.conns[p] = struct{}{}
	l.wg.Add(1)
	l.mu.Unlock()
	go func() {
		defer l.wg.Done()
		defer l.forget(p)
		if silent {
			// Read and drop until the phone gives up, as a black hole does.
			_, _ = io.Copy(io.Discard, c)
			p.close()
			return
		}
		// Opening the connection costs a round trip (SYN, SYN-ACK) and does not happen on a blackholed link: the
		// phone's side then hears nothing until it gives up.
		if !l.wait(p, time.Now().Add(l.p.RTT)) {
			return
		}
		if l.isBlackholed() {
			_, _ = io.Copy(io.Discard, c)
			return
		}
		far, err := net.Dial("tcp", target)
		if err != nil {
			return
		}
		if !p.attach(far) { // cut while dialing
			return
		}
		var wg sync.WaitGroup
		wg.Add(2)
		go func() { defer wg.Done(); l.pipe(p, c, far, true) }()
		go func() { defer wg.Done(); l.pipe(p, far, c, false) }()
		wg.Wait()
	}()
}

func (l *Link) forget(p *pair) {
	p.close()
	l.mu.Lock()
	delete(l.conns, p)
	l.mu.Unlock()
}

func (l *Link) isBlackholed() bool {
	l.mu.Lock()
	defer l.mu.Unlock()
	return l.blackholed
}

// wait sleeps until at or until the pair closes; it reports whether the pair is still open.
func (l *Link) wait(p *pair, at time.Time) bool {
	d := time.Until(at)
	if d <= 0 {
		select {
		case <-p.done:
			return false
		default:
			return true
		}
	}
	t := time.NewTimer(d)
	defer t.Stop()
	select {
	case <-t.C:
		return true
	case <-p.done:
		return false
	}
}

type chunk struct {
	b  []byte
	at time.Time
}

// pipe carries one direction of p (up: phone to network) through the link's schedule.
func (l *Link) pipe(p *pair, from, to net.Conn, up bool) {
	q := make(chan chunk, queueChunks)
	l.wg.Add(1)
	go func() {
		defer l.wg.Done()
		defer close(q)
		var last time.Time
		for {
			b := make([]byte, chunkSize)
			n, err := from.Read(b)
			if n > 0 {
				at, ok, alive := l.enqueue(p, n, up, last)
				if !alive {
					return
				}
				if ok {
					last = at
					select {
					case q <- chunk{b[:n], at}:
					case <-p.done:
						return
					}
				}
			}
			if err != nil {
				return
			}
		}
	}()
	for c := range q {
		if !l.wait(p, c.at) {
			return
		}
		if l.isBlackholed() {
			continue // in flight when the link went silent: lost
		}
		if _, err := to.Write(c.b); err != nil {
			p.close()
			return
		}
	}
	// The sender ended: once everything it sent has arrived, the whole connection ends.
	p.close()
}

// enqueue admits n bytes read now into the bottleneck in arrival order and decides when they arrive. While the
// bottleneck holds more than BufferBytes take to drain, the sender waits (TCP flow control). ok is false when the
// link dropped the bytes (blackholed); alive is false when the pair ended while waiting.
func (l *Link) enqueue(p *pair, n int, up bool, last time.Time) (at time.Time, ok, alive bool) {
	l.mu.Lock()
	if l.blackholed {
		l.mu.Unlock()
		return time.Time{}, false, true
	}
	d, bps := &l.down, l.p.DownBytesPerSec
	if up {
		d, bps = &l.up, l.p.UpBytesPerSec
	}
	var limit time.Duration
	if bps > 0 && l.p.BufferBytes > 0 {
		limit = time.Duration(int64(l.p.BufferBytes) * int64(time.Second) / int64(bps))
	}
	ticket := d.next
	d.next++
	for {
		for d.gone[d.serving] {
			delete(d.gone, d.serving)
			d.serving++
		}
		wait := time.Millisecond // not this sender's turn yet
		if d.serving == ticket {
			wait = 0
			if limit > 0 && d.free.After(time.Now()) { // time.Until of a zero free saturates; minus limit it would wrap
				wait = time.Until(d.free) - limit
			}
			if wait <= 0 {
				d.serving++
				at, ok = l.scheduleLocked(p, d, bps, n, last)
				l.mu.Unlock()
				return at, ok, true
			}
		}
		l.mu.Unlock()
		if !l.wait(p, time.Now().Add(wait)) {
			l.mu.Lock()
			if d.serving == ticket {
				d.serving++
			} else {
				if d.gone == nil {
					d.gone = map[uint64]bool{}
				}
				d.gone[ticket] = true
			}
			l.mu.Unlock()
			return time.Time{}, false, false
		}
		l.mu.Lock()
	}
}

// scheduleLocked decides when n bytes entering d now arrive; false means the link dropped them (blackholed while the
// sender waited). Link.mu is held.
func (l *Link) scheduleLocked(p *pair, d *direction, bps, n int, last time.Time) (time.Time, bool) {
	if l.blackholed {
		return time.Time{}, false
	}
	start := time.Now()
	if d.free.After(start) {
		start = d.free
	}
	sent := start
	if bps > 0 {
		sent = start.Add(time.Duration(int64(n) * int64(time.Second) / int64(bps)))
	}
	d.free = sent
	l.scheduled++
	at := sent.Add(l.p.RTT / 2)
	if l.p.Jitter > 0 {
		at = at.Add(time.Duration(p.rng.Int64N(int64(l.p.Jitter) + 1)))
	}
	if l.p.Loss > 0 && p.rng.Float64() < l.p.Loss {
		at = at.Add(l.p.Stall)
	}
	if at.Before(last) {
		at = last
	}
	return at, true
}

// Blackhole makes the link drop everything sent on it (true) or carry it again (false); sockets stay open.
func (l *Link) Blackhole(on bool) {
	l.mu.Lock()
	defer l.mu.Unlock()
	l.blackholed = on
}

// Cut closes every connection on the link at once; the link keeps accepting new ones.
func (l *Link) Cut() {
	l.mu.Lock()
	ps := make([]*pair, 0, len(l.conns))
	for p := range l.conns {
		ps = append(ps, p)
	}
	l.mu.Unlock()
	for _, p := range ps {
		p.close()
	}
}

// Live is the number of connections open on the link now.
func (l *Link) Live() int {
	l.mu.Lock()
	defer l.mu.Unlock()
	return len(l.conns)
}

// Accepted is the number of connections the link has accepted so far.
func (l *Link) Accepted() int {
	l.mu.Lock()
	defer l.mu.Unlock()
	return int(l.n)
}

// Close stops every listener, cuts every connection and waits until all of the link's goroutines have ended.
func (l *Link) Close() {
	l.mu.Lock()
	l.closed = true
	lns := l.lns
	l.lns = nil
	l.mu.Unlock()
	for _, ln := range lns {
		ln.Close()
	}
	l.Cut()
	l.wg.Wait()
}
