package relay

import (
	"errors"
	"net"
	"time"

	"github.com/coder/websocket"
)

// LivenessClock tracks direct-link liveness anchored on the first unanswered probe with
// local-stall exemption. Any tick interval whose monotonic jump or forward wall-clock jump
// is at least stallThreshold (default 1 s) is treated as a local pause (sleep, VM pause, GC
// stall) and does not advance the unanswered-probe elapsed counter.
type LivenessClock struct {
	timeout        time.Duration
	stallThreshold time.Duration

	anchored   bool
	lastMono   time.Duration
	lastWall   time.Time
	unanswered time.Duration
}

// NewLivenessClock builds a LivenessClock. Non-positive timeout or stallThreshold values fall
// back to DirectPongTimeout and DirectLivenessStallThreshold so a zero stall threshold can
// never exempt every tick.
func NewLivenessClock(timeout, stallThreshold time.Duration) *LivenessClock {
	if timeout <= 0 {
		timeout = DirectPongTimeout
	}
	if stallThreshold <= 0 {
		stallThreshold = DirectLivenessStallThreshold
	}
	return &LivenessClock{
		timeout:        timeout,
		stallThreshold: stallThreshold,
	}
}

// OnProbeSent anchors the clock on the first unanswered probe. Subsequent calls while a probe
// is already unanswered preserve the original anchor and accumulated elapsed time.
func (c *LivenessClock) OnProbeSent(mono time.Duration, wall time.Time) {
	if c.anchored {
		return
	}
	c.anchored = true
	c.unanswered = 0
	c.lastMono = mono
	c.lastWall = wall.Round(0)
}

// OnPong clears the unanswered-probe anchor after a matching pong arrives.
func (c *LivenessClock) OnPong(mono time.Duration, wall time.Time) {
	c.anchored = false
	c.unanswered = 0
	c.lastMono = mono
	c.lastWall = wall.Round(0)
}

// Tick advances the liveness clock to (mono, wall) and reports whether the link is confirmed
// dead (dead == true) and whether this tick was exempted as a local stall (stalled == true).
func (c *LivenessClock) Tick(mono time.Duration, wall time.Time) (dead, stalled bool) {
	w := wall.Round(0)
	if !c.anchored {
		c.lastMono = mono
		c.lastWall = w
		return false, false
	}
	monoDelta := mono - c.lastMono
	if monoDelta < 0 {
		monoDelta = 0
	}
	wallDelta := w.Sub(c.lastWall)
	c.lastMono = mono
	c.lastWall = w

	if monoDelta >= c.stallThreshold || wallDelta >= c.stallThreshold {
		return false, true
	}
	c.unanswered += monoDelta
	return c.unanswered >= c.timeout, false
}

// Anchored reports whether an unanswered probe is currently being timed.
func (c *LivenessClock) Anchored() bool { return c.anchored }

// Unanswered returns the accumulated non-stalled elapsed time since the first unanswered probe.
func (c *LivenessClock) Unanswered() time.Duration { return c.unanswered }

// Timeout returns the configured dead-link cutoff duration.
func (c *LivenessClock) Timeout() time.Duration { return c.timeout }

// StallThreshold returns the configured local-stall exemption threshold.
func (c *LivenessClock) StallThreshold() time.Duration { return c.stallThreshold }

// livenessTickInterval picks the tick period for LivenessClock: DirectLivenessTick by default,
// clamped down when a caller overrides PongTimeout to a smaller value (tests).
func livenessTickInterval(wait time.Duration) time.Duration {
	tick := DirectLivenessTick
	if wait > 0 && wait < tick {
		tick = wait
	}
	if tick <= 0 {
		tick = time.Millisecond
	}
	return tick
}

// livenessTimeSource abstracts monotonic/wall readings and timers so direct-link liveness can
// be tested deterministically with a virtual clock and zero wall-clock sleeps.
type livenessTimeSource interface {
	Now() (mono time.Duration, wall time.Time)
	After(d time.Duration) (ch <-chan struct{}, stop func())
}

type systemLivenessTime struct {
	start time.Time
}

func newSystemLivenessTime() livenessTimeSource {
	return &systemLivenessTime{start: time.Now()}
}

func (s *systemLivenessTime) Now() (time.Duration, time.Time) {
	return time.Since(s.start), time.Now().Round(0)
}

func (s *systemLivenessTime) After(d time.Duration) (<-chan struct{}, func()) {
	ch := make(chan struct{}, 1)
	t := time.AfterFunc(d, func() {
		select {
		case ch <- struct{}{}:
		default:
		}
	})
	return ch, func() { t.Stop() }
}

// isPingConnClosed reports whether a Ping error came from a connection coder/websocket already closed
// (for example, a peer's graceful Close frame arriving concurrently with an in-flight Ping).
func isPingConnClosed(err error) bool {
	return errors.Is(err, net.ErrClosed) || websocket.CloseStatus(err) != -1
}

type lingerSetter interface {
	SetLinger(sec int) error
}

// abortConnRST aborts a TCP connection immediately with TCP RST (SO_LINGER on=1, linger=0)
// instead of a graceful FIN handshake so peer and proxy sockets tear down without lingering
// half-open state.
func abortConnRST(c net.Conn) error {
	if c == nil {
		return nil
	}
	setZeroLinger(c)
	return c.Close()
}

func setZeroLinger(c net.Conn) {
	cur := c
	for cur != nil {
		if lc, ok := cur.(lingerSetter); ok {
			_ = lc.SetLinger(0)
			return
		}
		if u, ok := cur.(interface{ NetConn() net.Conn }); ok {
			next := u.NetConn()
			if next == cur {
				return
			}
			cur = next
			continue
		}
		if u, ok := cur.(interface{ Unwrap() net.Conn }); ok {
			next := u.Unwrap()
			if next == cur {
				return
			}
			cur = next
			continue
		}
		return
	}
}
