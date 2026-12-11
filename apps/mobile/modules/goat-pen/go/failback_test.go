package penbridge

import (
	"context"
	"errors"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/coder/websocket"
	"github.com/goat-si/goat/apps/pen/mobile"
)

const (
	testPrimary  = "https://primary.example"
	testFallback = "https://fallback.example"
)

// probeScript answers each fail-back probe from results (the last one repeats) and records the relays probed.
type probeScript struct {
	mu      sync.Mutex
	results []error
	probed  []string
}

func (p *probeScript) probe(_ *mobile.Node, relayURL string, _ int) error {
	p.mu.Lock()
	defer p.mu.Unlock()
	p.probed = append(p.probed, relayURL)
	r := p.results[min(len(p.probed), len(p.results))-1]
	return r
}

func (p *probeScript) count() int {
	p.mu.Lock()
	defer p.mu.Unlock()
	return len(p.probed)
}

func failbackNode(t *testing.T, nodeID string) *mobile.Node {
	t.Helper()
	key, err := mobile.NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	n, err := mobile.NewNode(nodeID, key.NoisePub(), testPrimary+"\n"+testFallback)
	if err != nil {
		t.Fatal(err)
	}
	return n
}

// readPeer reads the host side of a socket pair until it ends, so a close from the phone completes its handshake.
func readPeer(peer *websocket.Conn) {
	go func() {
		ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
		defer cancel()
		for {
			if _, _, err := peer.Read(ctx); err != nil {
				return
			}
		}
	}()
}

// fastFailback shortens the monitor's timing and replaces its probe for one test.
func fastFailback(t *testing.T, p *probeScript) {
	t.Helper()
	oldEvery, oldJitter, oldProbe := failbackEvery, failbackJitter, failbackProbe
	failbackEvery, failbackJitter, failbackProbe = 20*time.Millisecond, 0, p.probe
	t.Cleanup(func() {
		failbackEvery, failbackJitter, failbackProbe = oldEvery, oldJitter, oldProbe
		forgetFailbacks()
	})
}

// A phone socket that fell onto a fallback relay stays up while the node's primary relay is down, and moves back once
// the primary carried the node on two probes in a row: the socket closes with the retryable redial code, so the app's
// supervisor dials again at once and the race, which gives the primary its head start, lands there.
func TestASocketOnAFallbackRelayMovesToThePrimaryOnceItAnswersTwiceInARow(t *testing.T) {
	ok := error(nil)
	down := errors.New("closed 4404")
	p := &probeScript{results: []error{down, ok, down, ok, ok}}
	fastFailback(t, p)
	sock, peer, _ := pair(t)
	readPeer(peer)
	sock.setPath(testFallback)
	sock.watchPrimary(failbackNode(t, strings.Repeat("a", 26)), testFallback)

	got := make(chan error, 1)
	go func() {
		_, err := sock.RecvText()
		got <- err
	}()
	select {
	case err := <-got:
		if err == nil || !strings.HasPrefix(err.Error(), "closed:4000:") {
			t.Fatalf("socket ended with %v, want closed:4000 (redial)", err)
		}
	case <-time.After(5 * time.Second):
		t.Fatalf("the socket never moved back to the primary relay (%d probes)", p.count())
	}
	if n := p.count(); n != 5 {
		t.Fatalf("moved after %d probes, want 5 (two good probes in a row needed)", n)
	}
	for _, u := range p.probed {
		if u != testPrimary {
			t.Fatalf("probed %q, want only the primary relay", u)
		}
	}
}

// A socket on the primary relay, or on a direct path, never probes.
func TestASocketOnThePrimaryOrDirectNeverProbes(t *testing.T) {
	p := &probeScript{results: []error{nil}}
	fastFailback(t, p)
	for _, used := range []string{testPrimary, testPrimary + "/", "direct"} {
		sock, peer, _ := pair(t)
		readPeer(peer)
		if ended := sock.watchPrimary(failbackNode(t, strings.Repeat("b", 26)), used); ended != nil {
			t.Fatalf("a socket on %q started a fail-back monitor", used)
		}
		sock.Close(1000, "")
	}
	if n := p.count(); n != 0 {
		t.Fatalf("%d probes from sockets that need no fail-back", n)
	}
}

// After a fail-back that did not stick (the next socket again landed on the fallback), the node waits twice as long
// before it probes again, so a primary that answers probes but loses every race never makes the phone redial in a loop.
func TestAFailBackThatDidNotStickDoublesTheNextWait(t *testing.T) {
	p := &probeScript{results: []error{nil}}
	fastFailback(t, p)
	node := failbackNode(t, strings.Repeat("c", 26))
	if w := failbackWait(node.NodeID(), time.Now()); w != failbackEvery {
		t.Fatalf("first wait %v, want %v", w, failbackEvery)
	}
	noteFailback(node.NodeID(), time.Now())
	if w := failbackWait(node.NodeID(), time.Now()); w != 2*failbackEvery {
		t.Fatalf("wait after one fail-back %v, want %v", w, 2*failbackEvery)
	}
	noteFailback(node.NodeID(), time.Now())
	if w := failbackWait(node.NodeID(), time.Now()); w != 4*failbackEvery {
		t.Fatalf("wait after two fail-backs %v, want %v", w, 4*failbackEvery)
	}
	if w := failbackWait(node.NodeID(), time.Now().Add(failbackForget+time.Second)); w != failbackEvery {
		t.Fatalf("wait long after the last fail-back %v, want %v", w, failbackEvery)
	}
}

// The monitor ends with its socket, also when the host or the network ended the socket and the app dropped it after
// the receive error without calling Close (what the iOS and Android modules do).
func TestTheFailBackMonitorEndsWithItsSocket(t *testing.T) {
	p := &probeScript{results: []error{errors.New("closed 4404")}}
	fastFailback(t, p)

	closed, peer, _ := pair(t)
	readPeer(peer)
	ended := closed.watchPrimary(failbackNode(t, strings.Repeat("d", 26)), testFallback)
	closed.Close(1000, "")
	waitEnded(t, ended, "after Close")

	dropped, peer, _ := pair(t)
	ended = dropped.watchPrimary(failbackNode(t, strings.Repeat("e", 26)), testFallback)
	go peer.Close(websocket.StatusGoingAway, "host restarting")
	if _, err := dropped.RecvText(); err == nil {
		t.Fatal("RecvText read a message from a closed peer")
	}
	waitEnded(t, ended, "after the peer closed and RecvText failed")
}

func waitEnded(t *testing.T, ended <-chan struct{}, when string) {
	t.Helper()
	if ended == nil {
		t.Fatalf("%s: no monitor was started", when)
	}
	select {
	case <-ended:
	case <-time.After(5 * time.Second):
		t.Fatalf("%s: the fail-back monitor kept running", when)
	}
}

// A socket on the node's primary relay spelled the other way (the phone's wss:// against the node's https://) is on
// the primary: no monitor starts.
func TestASocketOnThePrimaryUnderTheOtherSpellingNeverProbes(t *testing.T) {
	p := &probeScript{results: []error{nil}}
	fastFailback(t, p)
	sock, peer, _ := pair(t)
	readPeer(peer)
	defer sock.Close(1000, "")
	if ended := sock.watchPrimary(failbackNode(t, strings.Repeat("f", 26)), "wss://primary.example"); ended != nil {
		t.Fatal("a socket on the primary relay, spelled wss://, started a fail-back monitor")
	}
}
