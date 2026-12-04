package mobile

import (
	"bufio"
	"context"
	"errors"
	"fmt"
	"math/rand/v2"
	"net"
	"net/url"
	"os"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/daemon"
	"github.com/goat-si/goat/apps/pen/internal/netsim"
	"github.com/goat-si/goat/apps/pen/internal/pathrace"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
)

// recorder is a goat2 program that runs requests and remembers how often it ran each one.
type recorder struct {
	mu   sync.Mutex
	runs map[string]int
	open atomic.Int64 // delivered streams it holds now
}

func (rec *recorder) serve(c net.Conn, r *bufio.Reader) {
	rec.open.Add(1)
	defer rec.open.Add(-1)
	for {
		line, err := r.ReadString('\n')
		if err != nil {
			return
		}
		f := strings.Fields(line)
		if len(f) != 2 {
			return
		}
		switch f[0] {
		case "req":
			rec.mu.Lock()
			rec.runs[f[1]]++
			rec.mu.Unlock()
			if _, err := c.Write([]byte("ok " + f[1] + "\n")); err != nil {
				return
			}
		case "ping":
			if _, err := c.Write([]byte("pong " + f[1] + "\n")); err != nil {
				return
			}
		case "bulk":
			n, _ := strconv.Atoi(f[1])
			chunk := make([]byte, 16<<10)
			for i := range chunk {
				chunk[i] = 'b'
			}
			for left := n; left > 0; left -= len(chunk) {
				if _, err := c.Write(chunk[:min(left, len(chunk))]); err != nil {
					return
				}
			}
		default:
			return
		}
	}
}

func (rec *recorder) ran(id string) int {
	rec.mu.Lock()
	defer rec.mu.Unlock()
	return rec.runs[id]
}

// phoneConn reads a phone Stream line by line with deadlines.
type phoneConn struct {
	s    *Stream
	in   chan []byte
	err  chan error
	stop chan struct{}
	once sync.Once
	buf  []byte
}

func wrapStream(s *Stream) *phoneConn {
	p := &phoneConn{s: s, in: make(chan []byte), err: make(chan error, 1), stop: make(chan struct{})}
	go func() {
		for {
			b, err := s.Recv()
			if err != nil {
				p.err <- err
				return
			}
			select {
			case p.in <- b:
			case <-p.stop:
				return
			}
		}
	}()
	return p
}

var errNoAnswer = errors.New("no answer before the deadline")

// line returns the next line (without LF), at most d from now.
func (p *phoneConn) line(d time.Duration) (string, error) {
	timer := time.NewTimer(d)
	defer timer.Stop()
	for {
		if i := strings.IndexByte(string(p.buf), '\n'); i >= 0 {
			l := string(p.buf[:i])
			p.buf = p.buf[i+1:]
			return l, nil
		}
		select {
		case b := <-p.in:
			p.buf = append(p.buf, b...)
		case err := <-p.err:
			p.err <- err
			return "", err
		case <-timer.C:
			return "", errNoAnswer
		}
	}
}

// read discards n bytes, at most d from now.
func (p *phoneConn) read(n int, d time.Duration) error {
	timer := time.NewTimer(d)
	defer timer.Stop()
	for len(p.buf) < n {
		select {
		case b := <-p.in:
			p.buf = append(p.buf, b...)
		case err := <-p.err:
			p.err <- err
			return err
		case <-timer.C:
			return errNoAnswer
		}
	}
	p.buf = p.buf[n:]
	return nil
}

func (p *phoneConn) close() {
	p.once.Do(func() {
		close(p.stop)
		p.s.Close()
	})
}

// simRig is one phone behind a shaped link, a real node with its direct listener and a relay, and a recording program.
type simRig struct {
	t     *testing.T
	ctx   context.Context
	phone *Identity
	mac   *macNode
	rec   *recorder
	link  *netsim.Link
	node  *Node
	slots atomic.Int64 // phone slots the node holds now
	gen   int          // the program's last client list generation
}

func newSimRig(t *testing.T, p netsim.Profile, seed uint64) *simRig {
	t.Helper()
	allowLoopbackDirect.Store(true)
	t.Cleanup(func() { allowLoopbackDirect.Store(false) })
	t.Cleanup(pathrace.ForgetRelayWinners)
	ctx, cancel := context.WithCancel(context.Background())
	t.Cleanup(cancel)
	rs := relaytest.New()
	t.Cleanup(rs.Close)
	phone, err := NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	r := &simRig{t: t, ctx: ctx, phone: phone, rec: &recorder{runs: map[string]int{}}, gen: 1}
	r.mac = startNode(t, ctx, rs, phone, func(t *testing.T, key []byte) int { return goat2Program(t, key, r.rec.serve) },
		func(o *daemon.Options) { o.PhoneSlots = func(total int) { r.slots.Store(int64(total)) } })
	r.link = netsim.New(p, seed)
	t.Cleanup(r.link.Close)
	relayURL, err := url.Parse(rs.URL)
	if err != nil {
		t.Fatal(err)
	}
	var relays []string
	for range 2 { // two paths to the relay, as a phone with two relays has
		addr, err := r.link.Proxy(relayURL.Host)
		if err != nil {
			t.Fatal(err)
		}
		relays = append(relays, relayURL.Scheme+"://"+addr)
	}
	direct, err := r.link.ProxyDirect(r.mac.direct)
	if err != nil {
		t.Fatal(err)
	}
	if r.node, err = NodeFromHints(r.mac.nodeID, r.mac.noisePub, direct, strings.Join(relays, "\n")); err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(r.node.DirectAddrs(), direct) {
		t.Fatalf("the direct candidate %s was dropped", direct)
	}
	return r
}

func (r *simRig) dial(timeout time.Duration) (*phoneConn, error) {
	s, err := Dial(r.phone, r.node, "goat2", int(timeout/time.Millisecond))
	if err != nil {
		return nil, err
	}
	return wrapStream(s), nil
}

// list puts the phone on the program's client list (true) or takes it off (false).
func (r *simRig) list(on bool) {
	r.gen++
	clients := ""
	if on {
		clients = fmt.Sprintf(`{"id":"%s","noisePub":"%s"}`, strings.Repeat("a", 26), r.phone.NoisePub())
	}
	r.mac.op(fmt.Sprintf(`{"op":"service.clients","gen":%d,"clients":[%s]}`, r.gen, clients), "clients")
}

// settle waits, bounded, until the three places the rig can see hold nothing of the phone for settleStable in a row:
// sockets on the link (every socket the phone opens, relay or direct, goes through it), streams at the program, and
// phone slots at the node (a slot is held from before message 2 until the session ends). One zero alone could come
// before a late accept, so it has to last. Relay internals and the phone's goroutines are not counted here.
func (r *simRig) settle(limit time.Duration) error {
	const settleStable = 250 * time.Millisecond
	deadline := time.Now().Add(limit)
	var zeroSince time.Time
	for {
		live, open, slots := r.link.Live(), r.rec.open.Load(), r.slots.Load()
		if live == 0 && open == 0 && slots == 0 {
			if zeroSince.IsZero() {
				zeroSince = time.Now()
			}
			if time.Since(zeroSince) >= settleStable {
				return nil
			}
		} else {
			zeroSince = time.Time{}
		}
		if time.Now().After(deadline) {
			return fmt.Errorf("after %v: %d phone sockets on the link, %d streams at the program, %d phone slots at the node",
				limit, live, open, slots)
		}
		time.Sleep(10 * time.Millisecond)
	}
}

// outcome is what the phone knows about one request.
type outcome int

const (
	notSent  outcome = iota // the dial failed or was abandoned: the request must never run
	answered                // the program said ok: it ran exactly once
	unknown                 // sent, but the answer never came: it ran at most once and is never sent again
)

func simSeed(t *testing.T) uint64 {
	if s := os.Getenv("PEN_NETSIM_SEED"); s != "" {
		n, err := strconv.ParseUint(s, 10, 64)
		if err != nil {
			t.Fatalf("PEN_NETSIM_SEED: %v", err)
		}
		return n
	}
	return 20261204
}

// The backlog row's deterministic simulation (P1 "Network-profile CI gates for mobile latency"): a seeded sequence of
// requests, link cuts, blackhole handoffs, foreground switches and revoked access against a real node, after which no
// request ran twice, every answered request ran once, no failed dial ran at all, and no phone socket on the link, no
// stream at the program and no phone slot at the node is left (simRig.settle says what it cannot see). The steps run
// one after another; an abandoned dial is one given a very short timeout. PEN_NETSIM_SEED replays another sequence.
func TestASeededSimulationOfDropsForegroundSwitchesAndRevocationLeavesNoOrphansAndNoDuplicateRuns(t *testing.T) {
	seed := simSeed(t)
	r := newSimRig(t, netsim.LAN, seed)
	rng := rand.New(rand.NewPCG(seed, 1))
	outcomes := map[string]outcome{}
	counts := map[string]int{}
	request := func(id string, mid func(*phoneConn)) {
		c, err := r.dial(5 * time.Second)
		if err != nil {
			outcomes[id] = notSent
			return
		}
		defer c.close()
		if err := c.s.Send([]byte("req " + id + "\n")); err != nil {
			outcomes[id] = unknown
			return
		}
		if mid != nil {
			mid(c)
		}
		if l, err := c.line(5 * time.Second); err == nil && l == "ok "+id {
			outcomes[id] = answered
			return
		}
		outcomes[id] = unknown
	}
	const steps = 40
	for i := range steps {
		id := fmt.Sprintf("r%02d", i)
		kind := []string{"request", "request", "request", "cut", "handoff", "background", "abandon", "revoke"}[rng.IntN(8)]
		counts[kind]++
		switch kind {
		case "request":
			request(id, nil)
		case "cut": // the network resets every connection at a random moment of the request
			request(id, func(*phoneConn) {
				time.Sleep(time.Duration(rng.IntN(20)) * time.Millisecond)
				r.link.Cut()
			})
		case "handoff": // Wi-Fi goes silent mid-request, then the phone is on another network
			request(id, func(*phoneConn) {
				r.link.Blackhole(true)
				time.Sleep(time.Duration(200+rng.IntN(400)) * time.Millisecond)
				r.link.Cut()
				r.link.Blackhole(false)
				RetireTunnels()
			})
		case "background": // the app leaves the foreground mid-request: streams close, tunnels retire
			request(id, func(c *phoneConn) {
				time.Sleep(time.Duration(rng.IntN(10)) * time.Millisecond)
				c.close()
				RetireTunnels()
			})
		case "abandon": // the app leaves the foreground while a dial runs: the dial is given up
			c, err := r.dial(time.Duration(1+rng.IntN(15)) * time.Millisecond)
			if err == nil {
				c.close() // won before the switch: closed unused
			}
			outcomes[id] = notSent
		case "revoke": // the host takes the phone off its list: dials are refused 4401 and never run
			r.list(false)
			c, err := r.dial(5 * time.Second)
			if err == nil {
				c.close()
				t.Fatalf("step %d: a revoked phone was admitted", i)
			}
			if code := RelayCloseCode(err); code != CloseCodeNotAdmitted {
				t.Fatalf("step %d: a revoked phone's dial failed with %v (code %d), want 4401", i, err, code)
			}
			outcomes[id] = notSent
			r.list(true)
		}
	}
	r.link.Blackhole(false)
	if err := r.settle(20 * time.Second); err != nil {
		t.Fatalf("seed %d: orphans: %v", seed, err)
	}
	tally := map[outcome]int{}
	for id, o := range outcomes {
		tally[o]++
		switch n := r.rec.ran(id); {
		case n > 1:
			t.Errorf("seed %d: %s ran %d times", seed, id, n)
		case o == answered && n != 1:
			t.Errorf("seed %d: %s was answered but ran %d times", seed, id, n)
		case o == notSent && n != 0:
			t.Errorf("seed %d: %s ran %d times although its dial failed", seed, id, n)
		}
	}
	r.rec.mu.Lock()
	for id := range r.rec.runs {
		if _, ok := outcomes[id]; !ok {
			t.Errorf("seed %d: the program ran %s, which the phone never sent", seed, id)
		}
	}
	r.rec.mu.Unlock()
	if tally[answered] == 0 {
		t.Fatalf("seed %d: no request was answered (%v)", seed, tally)
	}
	t.Logf("seed %d: steps %v; answered %d, unknown %d, not sent %d; %d connections on the link",
		seed, counts, tally[answered], tally[unknown], tally[notSent], r.link.Accepted())
}
