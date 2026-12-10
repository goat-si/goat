package penbridge

import (
	"math/rand/v2"
	"net/url"
	"strings"
	"sync"
	"time"

	"github.com/goat-si/goat/apps/pen/mobile"
)

// Moving a phone socket back to the node's primary relay.
//
// A dial races the node's relays and gives the first (the node's primary) a head start, but a socket keeps the path it
// won for as long as it lives: one that landed on a slow fallback relay while the primary blinked (a relay redeploy, a
// node renewing its uplinks) stayed there for hours. While a socket runs on another relay, watchPrimary asks the
// primary every failbackEvery (plus jitter) whether it carries the node now (mobile.ProbeRelay: one client socket and a
// ping, which the node sees as a race loser's OPEN and CLOSE; no phone slot). After failbackNeeded good answers in a
// row it closes the socket with the retryable redial code; the app's supervisor dials again at once and lands on the
// primary. A WebSocket's messages cannot move between Pen streams, so this costs one reconnect, which resubscribes from
// the app's cursors.

// redialCloseCode ends a socket so the app dials its machine again at once (apps/mobile penSocket.ts
// PEN_REDIAL_CLOSE_CODE): retryable, never a refusal.
const redialCloseCode = 4000

var (
	// failbackEvery is the wait between two probes; failbackJitter adds up to that much at random.
	failbackEvery  = 60 * time.Second
	failbackJitter = 10 * time.Second
	// failbackProbe asks a relay whether it carries the node (tests replace it).
	failbackProbe = mobile.ProbeRelay
)

const (
	// failbackNeeded good probes in a row move the socket.
	failbackNeeded = 2
	// failbackProbeTimeoutMs bounds one probe.
	failbackProbeTimeoutMs = 5000
	// failbackForget is how long a node's last fail-back counts: a socket of that node that lands on another relay
	// again within it waits twice as long as the last one before its first probe, up to failbackMaxWait.
	failbackForget  = 10 * time.Minute
	failbackMaxWait = 30 * time.Minute
)

// failbacks remembers each node's last fail-back and the wait it set, for the doubling above.
var failbacks = struct {
	sync.Mutex
	m map[string]failbackRecord
}{m: map[string]failbackRecord{}}

type failbackRecord struct {
	at   time.Time
	wait time.Duration
}

// failbackWait is how long a new socket of nodeID on another relay waits before it probes the primary.
func failbackWait(nodeID string, now time.Time) time.Duration {
	failbacks.Lock()
	defer failbacks.Unlock()
	r, ok := failbacks.m[nodeID]
	if !ok || now.Sub(r.at) > failbackForget {
		return failbackEvery
	}
	return min(2*r.wait, failbackMaxWait)
}

// noteFailback records that a socket of nodeID moved back at now.
func noteFailback(nodeID string, now time.Time) {
	wait := failbackWait(nodeID, now)
	failbacks.Lock()
	defer failbacks.Unlock()
	failbacks.m[nodeID] = failbackRecord{at: now, wait: wait}
	if len(failbacks.m) > 256 {
		for k, r := range failbacks.m {
			if now.Sub(r.at) > failbackForget {
				delete(failbacks.m, k)
			}
		}
	}
}

// forgetFailbacks drops every record (tests).
func forgetFailbacks() {
	failbacks.Lock()
	defer failbacks.Unlock()
	clear(failbacks.m)
}

// sameRelay reports whether two relay URLs name the same origin (scheme and host, case and a trailing slash ignored).
func sameRelay(a, b string) bool {
	ua, errA := url.Parse(strings.TrimSpace(a))
	ub, errB := url.Parse(strings.TrimSpace(b))
	if errA != nil || errB != nil {
		return strings.TrimRight(a, "/") == strings.TrimRight(b, "/")
	}
	return strings.EqualFold(ua.Scheme, ub.Scheme) && strings.EqualFold(ua.Host, ub.Host)
}

// watchPrimary starts the fail-back monitor for a socket whose session won used, when used is a relay other than the
// node's primary, and returns a channel that closes when the monitor ends (nil when none started). The monitor ends
// with the socket: any terminal read or write error, Close or closeNow aborts the socket's writes (writeCtx), which
// also covers a socket the app drops after a receive error without closing it.
func (s *Socket) watchPrimary(node *mobile.Node, used string) <-chan struct{} {
	if node == nil || pathKind(used) != "relay" {
		return nil
	}
	primary := node.PrimaryRelay()
	if primary == "" || sameRelay(primary, used) {
		return nil
	}
	first := failbackWait(node.NodeID(), time.Now())
	ended := make(chan struct{})
	go func() {
		defer close(ended)
		s.failbackLoop(node, primary, first, failbackEvery, failbackJitter, failbackProbe)
	}()
	return ended
}

func (s *Socket) failbackLoop(node *mobile.Node, primary string, wait, every, jitter time.Duration, probe func(*mobile.Node, string, int) error) {
	good := 0
	for {
		d := wait
		if jitter > 0 {
			d += time.Duration(rand.Int64N(int64(jitter)))
		}
		t := time.NewTimer(d)
		select {
		case <-s.writeCtx.Done():
			t.Stop()
			return
		case <-t.C:
		}
		wait = every
		if err := probe(node, primary, failbackProbeTimeoutMs); err != nil {
			good = 0
			continue
		}
		if good++; good < failbackNeeded {
			continue
		}
		select {
		case <-s.writeCtx.Done():
			return
		default:
		}
		noteFailback(node.NodeID(), time.Now())
		_ = s.Close(redialCloseCode, "moving to the primary relay")
		return
	}
}
