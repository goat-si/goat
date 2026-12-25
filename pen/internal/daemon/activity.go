package daemon

import (
	"io"
	"sync"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// A phone that lost its network closes nothing: its sessions stay open until their path gives up, 90 s on a relay
// (contract "Phone slots"). These are the node's own signs that nobody is there.
const (
	// phoneSilentAfter is how long a session may bring no record before it counts as silent. The host pings a phone's
	// socket every 30 s, and the phone answers.
	phoneSilentAfter = 45 * time.Second
	// phoneStuckAfter replaces it once the program closed its side, or while the node could not read on from the
	// program for that long (it is sending, or the phone's window is full): a phone that is there returns credit.
	phoneStuckAfter = 10 * time.Second
	// phoneGoneAfter is how long a session outlives its program without a record.
	phoneGoneAfter = 30 * time.Second
)

// clientActivity is what a client session's two sides did last. Its lock is a leaf.
type clientActivity struct {
	now func() time.Time

	mu    sync.Mutex
	heard time.Time
	// away is since when the node has not been reading from the program (zero while it reads).
	away time.Time
	// closed is when the program closed its side (zero before).
	closed time.Time
	// ended is closed with it.
	ended chan struct{}
}

func newClientActivity(now func() time.Time) *clientActivity {
	at := now()
	return &clientActivity{now: now, heard: at, away: at, ended: make(chan struct{})}
}

// record notes a record of any type from the phone.
func (a *clientActivity) record() {
	a.mu.Lock()
	a.heard = a.now()
	a.mu.Unlock()
}

// silence is how long the phone has been silent, and whether that is long enough to give its session up for a newer one.
func (a *clientActivity) silence(now time.Time) (time.Duration, bool) {
	a.mu.Lock()
	defer a.mu.Unlock()
	quiet := now.Sub(a.heard)
	stuck := !a.closed.IsZero() || !a.away.IsZero() && now.Sub(a.away) >= phoneStuckAfter
	return quiet, quiet >= phoneSilentAfter || stuck && quiet >= phoneStuckAfter
}

// goneIn is how long until a session whose program closed is given up: phoneGoneAfter from the later of that close and
// the last record, so an answer that took minutes still reaches the phone.
func (a *clientActivity) goneIn(now time.Time) time.Duration {
	a.mu.Lock()
	defer a.mu.Unlock()
	from := a.closed
	if a.heard.After(from) {
		from = a.heard
	}
	return from.Add(phoneGoneAfter).Sub(now)
}

// programReader is the program's side of a client session, watched.
type programReader struct {
	io.Reader
	a *clientActivity
}

func (r programReader) Read(p []byte) (int, error) {
	r.a.mu.Lock()
	r.a.away = time.Time{}
	r.a.mu.Unlock()
	n, err := r.Reader.Read(p)
	r.a.mu.Lock()
	defer r.a.mu.Unlock()
	r.a.away = r.a.now()
	if err != nil && r.a.closed.IsZero() {
		r.a.closed = r.a.away
		close(r.a.ended)
	}
	return n, err
}

// watchGonePhone closes l 4408 once its program closed and the phone stayed silent, so its slot returns. It wakes at
// least once a second, so a test clock is seen promptly.
func (d *Daemon) watchGonePhone(l *live, done <-chan struct{}) {
	select {
	case <-l.activity.ended:
	case <-done:
		return
	}
	for {
		left := l.activity.goneIn(d.phoneNow())
		if left <= 0 {
			d.closeLive(l, wire.CodeTimeout)
			return
		}
		t := time.NewTimer(min(left, time.Second))
		select {
		case <-t.C:
		case <-done:
			t.Stop()
			return
		}
	}
}
