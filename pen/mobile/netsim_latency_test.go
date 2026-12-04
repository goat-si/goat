package mobile

import (
	"fmt"
	"slices"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/netsim"
)

// Budgets (backlog P1 "Network-profile CI gates for mobile latency"). Each is what the profile itself costs plus a
// fixed slack for a loaded CI machine, so a failure means the phone's stack added round trips or queueing, not that
// the network was slow.
const (
	coldSlack    = time.Second
	warmSlack    = 300 * time.Millisecond
	controlSlack = 500 * time.Millisecond
	// relayHeadStart is the relays' wait for direct candidates the mobile PRD sets (pathrace defaultDirectHeadStart);
	// a budget names the target, so a longer head start fails the relay-only profile instead of moving its budget.
	relayHeadStart = 100 * time.Millisecond
)

// stalls is the time losses may add to one exchange: two retransmission stalls on a lossy profile.
func stalls(p netsim.Profile) time.Duration {
	if p.Loss == 0 {
		return 0
	}
	if p.Stall != 0 {
		return 2 * p.Stall
	}
	return 2 * max(200*time.Millisecond, 2*p.RTT)
}

// coldBudget: a dial and its first answered request take about four round trips (TCP connect, WebSocket upgrade,
// Noise message 1 and 2, the request and its answer); six are allowed, plus the relays' head start when the direct
// candidates are silent.
func coldBudget(p netsim.Profile) time.Duration {
	b := 6*(p.RTT+p.Jitter) + stalls(p) + coldSlack
	if !p.Direct {
		b += relayHeadStart
	}
	return b
}

// warmBudget: a request on an open session is one round trip.
func warmBudget(p netsim.Profile) time.Duration { return p.RTT + p.Jitter + stalls(p) + warmSlack }

// controlBudget: a control round trip while a bulk download fills the link waits at most the bottleneck's queue in
// each direction and one 16 KiB chunk in transmission each way.
func controlBudget(p netsim.Profile) time.Duration {
	tx := time.Duration(0)
	if slow := min(p.UpBytesPerSec, p.DownBytesPerSec); slow > 0 {
		tx = time.Duration(int64(2*16<<10) * int64(time.Second) / int64(slow))
	}
	return p.RTT + p.Jitter + 2*p.QueueDelay() + tx + stalls(p) + controlSlack
}

// answer sends one request on c and waits for its ok.
func answer(t *testing.T, c *phoneConn, id string, limit time.Duration) {
	t.Helper()
	if err := c.s.Send([]byte("req " + id + "\n")); err != nil {
		t.Fatalf("%s: send: %v", id, err)
	}
	if l, err := c.line(limit); err != nil || l != "ok "+id {
		t.Fatalf("%s: answer %q, %v", id, l, err)
	}
}

func timed(f func()) time.Duration {
	start := time.Now()
	f()
	return time.Since(start)
}

func TestLatencyBudgetsUnderEachNetworkProfile(t *testing.T) {
	for _, p := range netsim.Profiles() {
		t.Run(p.Name, func(t *testing.T) {
			r := newSimRig(t, p, simSeed(t))
			var c *phoneConn
			cold := timed(func() {
				var err error
				if c, err = r.dial(15 * time.Second); err != nil {
					t.Fatalf("cold dial: %v", err)
				}
				answer(t, c, "cold", 15*time.Second)
			})
			wantPath := "direct"
			if !p.Direct {
				wantPath = "relay"
			}
			if got := pathKind(c.s.Path()); got != wantPath {
				t.Errorf("the cold dial won on %s (%s), want %s", got, c.s.Path(), wantPath)
			}
			var warm time.Duration
			for i := range 5 {
				warm = max(warm, timed(func() { answer(t, c, fmt.Sprintf("warm%d", i), 15*time.Second) }))
			}
			c.close()

			control := time.Duration(0)
			if p.DownBytesPerSec > 0 {
				control = controlDuringBulk(t, r, p)
			}

			handoff := time.Duration(0)
			if p.Handoff > 0 {
				handoff = afterHandoff(t, r, p)
			}

			t.Logf("%s: cold %v (budget %v), warm max %v (%v), control p95 under bulk %v (%v), re-dial after handoff %v (%v)",
				p.Name, cold.Round(time.Millisecond), coldBudget(p), warm.Round(time.Millisecond), warmBudget(p),
				control.Round(time.Millisecond), controlBudget(p), handoff.Round(time.Millisecond), coldBudget(p))
			if cold > coldBudget(p) {
				t.Errorf("cold dial and first request took %v, budget %v", cold, coldBudget(p))
			}
			if warm > warmBudget(p) {
				t.Errorf("a warm request took %v, budget %v", warm, warmBudget(p))
			}
			if control > controlBudget(p) {
				t.Errorf("control p95 under bulk was %v, budget %v", control, controlBudget(p))
			}
			if handoff > coldBudget(p) {
				t.Errorf("the first answered request after the handoff took %v, budget %v", handoff, coldBudget(p))
			}
			if err := r.settle(20 * time.Second); err != nil {
				t.Fatalf("orphans: %v", err)
			}
		})
	}
}

func pathKind(path string) string {
	if path == "direct" {
		return "direct"
	}
	return "relay"
}

// controlDuringBulk downloads two seconds of the link's bandwidth on one session while a second session sends a
// control round trip every 50 ms, and returns the control round trips' 95th percentile.
func controlDuringBulk(t *testing.T, r *simRig, p netsim.Profile) time.Duration {
	t.Helper()
	bulk, err := r.dial(15 * time.Second)
	if err != nil {
		t.Fatalf("bulk dial: %v", err)
	}
	defer bulk.close()
	ctl, err := r.dial(15 * time.Second)
	if err != nil {
		t.Fatalf("control dial: %v", err)
	}
	defer ctl.close()
	n := 2 * p.DownBytesPerSec
	if err := bulk.s.Send([]byte(fmt.Sprintf("bulk %d\n", n))); err != nil {
		t.Fatal(err)
	}
	done := make(chan error, 1)
	go func() { done <- bulk.read(n, 60*time.Second) }()
	// Let the download fill the bottleneck first.
	time.Sleep(p.RTT + p.QueueDelay() + 200*time.Millisecond)
	var rtts []time.Duration
	for i := 0; ; i++ {
		select {
		case err := <-done:
			if err != nil {
				t.Fatalf("bulk download: %v", err)
			}
			if len(rtts) < 5 {
				t.Fatalf("only %d control round trips ran during the download", len(rtts))
			}
			slices.Sort(rtts)
			return rtts[(len(rtts)*95+99)/100-1]
		default:
		}
		id := fmt.Sprint(i)
		rtt := timed(func() {
			if err := ctl.s.Send([]byte("ping " + id + "\n")); err != nil {
				t.Fatal(err)
			}
			if l, err := ctl.line(15 * time.Second); err != nil || l != "pong "+id {
				t.Fatalf("control ping %s: %q, %v", id, l, err)
			}
		})
		rtts = append(rtts, rtt)
		time.Sleep(50 * time.Millisecond)
	}
}

// afterHandoff opens a session, blackholes the link for the profile's handoff time while a request is in flight, then
// moves the phone to the new network (every old socket reset, tunnels retired) and returns how long the first
// answered request on a fresh dial takes from that moment.
func afterHandoff(t *testing.T, r *simRig, p netsim.Profile) time.Duration {
	t.Helper()
	old, err := r.dial(15 * time.Second)
	if err != nil {
		t.Fatalf("dial before the handoff: %v", err)
	}
	defer old.close()
	answer(t, old, "before-handoff", 15*time.Second)
	r.link.Blackhole(true)
	if err := old.s.Send([]byte("req during-handoff\n")); err != nil {
		t.Fatal(err)
	}
	time.Sleep(p.Handoff)
	if l, err := old.line(10 * time.Millisecond); err == nil {
		t.Fatalf("an answer %q crossed a blackholed link", l)
	}
	r.link.Cut()
	r.link.Blackhole(false)
	RetireTunnels()
	var c *phoneConn
	d := timed(func() {
		var err error
		if c, err = r.dial(15 * time.Second); err != nil {
			t.Fatalf("dial after the handoff: %v", err)
		}
		answer(t, c, "after-handoff", 15*time.Second)
	})
	c.close()
	return d
}

// The budgets above leave slack for a loaded machine; this one counts round trips on a slow, steady link instead, so
// one more round trip in the dial fails it. A cold dial and its first answer cost four: TCP open, WebSocket upgrade,
// Noise message 1 and 2 (the key confirmation goes out with the request), and the request with its answer. A
// relay-only network adds the relays' head start (pathrace TestDirectHeadStartIs100ms pins its value).
func TestAColdDialAndItsFirstAnswerCostFourRoundTrips(t *testing.T) {
	const rtt = 300 * time.Millisecond
	for _, direct := range []bool{true, false} {
		t.Run(map[bool]string{true: "direct", false: "relay-only"}[direct], func(t *testing.T) {
			r := newSimRig(t, netsim.Profile{Name: "steady", RTT: rtt, Direct: direct}, simSeed(t))
			var c *phoneConn
			cold := timed(func() {
				var err error
				if c, err = r.dial(15 * time.Second); err != nil {
					t.Fatalf("cold dial: %v", err)
				}
				answer(t, c, "first", 15*time.Second)
			})
			c.close()
			want := 4 * rtt
			if !direct {
				want += relayHeadStart
			}
			if cold < want-rtt/2 || cold > want+rtt/2 {
				t.Fatalf("cold dial and first answer took %v (%.2f round trips), want %v within half a round trip",
					cold, float64(cold)/float64(rtt), want)
			}
			if err := r.settle(20 * time.Second); err != nil {
				t.Fatalf("orphans: %v", err)
			}
		})
	}
}
