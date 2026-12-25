package daemon

import (
	"context"
	"net"
	"sync"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
	"github.com/goat-si/goat/apps/pen/internal/session"
	"github.com/goat-si/goat/apps/pen/internal/stream"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// phoneClock is the clock of phones' silence; it moves only when a test says so.
type phoneClock struct {
	mu sync.Mutex
	at time.Time
}

func (c *phoneClock) now() time.Time {
	c.mu.Lock()
	defer c.mu.Unlock()
	return c.at
}

func (c *phoneClock) pass(d time.Duration) {
	c.mu.Lock()
	c.at = c.at.Add(d)
	c.mu.Unlock()
}

// clockedNode is newSlotNode on a phoneClock.
func clockedNode(t *testing.T) (*slotNode, *phoneClock) {
	t.Helper()
	c := &phoneClock{at: time.Unix(1_800_000_000, 0)}
	return newSlotNodeWith(t, nil, func(o *Options) { o.PhoneNow = c.now }), c
}

func (s *slotNode) on(rs *relaytest.Server) func(*testing.T, *ident.Identity) (*session.Pending, error) {
	return func(t *testing.T, id *ident.Identity) (*session.Pending, error) { return s.pending(t, rs, id) }
}

func wantBusy(t *testing.T, why string, p *session.Pending, err error) {
	t.Helper()
	if relay.CodeOf(err) != wire.CodeCaps {
		if p != nil {
			p.Abort(wire.CodeNormal)
		}
		t.Fatalf("%s: %v, want 4429", why, err)
	}
}

func wantClosed(t *testing.T, s *slotNode, why string, sec *session.Secure, code uint16) {
	t.Helper()
	ctx, cancel := context.WithTimeout(s.ctx, 30*time.Second)
	defer cancel()
	for {
		if _, err := sec.Recv(ctx); err != nil {
			if relay.CodeOf(err) != code {
				t.Fatalf("%s ended with %v, want %d", why, err, code)
			}
			return
		}
	}
}

func alive(t *testing.T, s *slotNode, why string, secs ...*session.Secure) {
	t.Helper()
	for i, sec := range secs {
		if err := echo(s.ctx, sec, why); err != nil {
			t.Fatalf("%s: session %d: %v", why, i, err)
		}
	}
}

// With only the key's own slots full, the oldest session may be the phone's live one: a silent session goes first.
func TestAPhonesSilentSessionMakesWayBeforeItsOldest(t *testing.T) {
	s, clock := clockedNode(t)
	k := phone(t)
	s.h.setList(t, 1, k)
	var held []*session.Secure
	for range 4 {
		held = append(held, openOn(t, s, "k", s.on(s.a), k))
	}
	clock.pass(phoneSilentAfter)
	alive(t, s, "answers", held[0], held[1], held[3])
	fresh := openOn(t, s, "k again", s.on(s.a), k)
	wantClosed(t, s, "the silent session", held[2], wire.CodeReplaced)
	alive(t, s, "after", held[0], held[1], held[3], fresh)
}

// A full path (8) or node (12) refuses a phone only while none of its own sessions is silent. Its silent one makes way,
// on the full path if a path is full, and nobody else's does.
func TestAFullPathOrNodeAdmitsAPhoneThatCanReplaceItsOwnSilentSession(t *testing.T) {
	s, clock := clockedNode(t)
	k1, k2, k3, k4 := phone(t), phone(t), phone(t), phone(t)
	s.h.setList(t, 1, k1, k2, k3, k4)
	mine := openOn(t, s, "k1 on a", s.on(s.a), k1)
	elsewhere := openOn(t, s, "k1 on b", s.on(s.b), k1)
	var others []*session.Secure
	for i := range 7 {
		others = append(others, openOn(t, s, "others on a", s.on(s.a), []*ident.Identity{k2, k3}[i%2]))
	}
	s.total(t, 9)
	p, err := s.pending(t, s.a, k1)
	wantBusy(t, "a full path and a phone heard just now", p, err)
	clock.pass(phoneSilentAfter)
	alive(t, s, "k1 answers on a", mine)
	p, err = s.pending(t, s.a, k1)
	wantBusy(t, "a full path and a silent session on another", p, err)
	clock.pass(phoneSilentAfter)

	// An unconfirmed handshake closes nothing.
	p, err = s.pending(t, s.a, k1)
	if err != nil {
		t.Fatalf("a full path and an own silent session on it: %v, want message 2", err)
	}
	s.total(t, 10)
	p.Abort(wire.CodeNormal)
	s.total(t, 9)
	fresh := openOn(t, s, "k1 on a again", s.on(s.a), k1)
	wantClosed(t, s, "k1's silent session on a", mine, wire.CodeReplaced)
	s.total(t, 9)

	// The node's 12: k1's silent session on b makes way for one on b.
	alive(t, s, "the others answer", append(others, fresh)...)
	for _, k := range []*ident.Identity{k3, k4, k4} {
		others = append(others, openOn(t, s, "others on b", s.on(s.b), k))
	}
	if n := s.held(); n != 12 {
		t.Fatalf("%d slots held, want 12", n)
	}
	again := openOn(t, s, "k1 on a full node", s.on(s.b), k1)
	wantClosed(t, s, "k1's silent session on b", elsewhere, wire.CodeReplaced)
	alive(t, s, "after", append(others, fresh, again)...)
	if n := s.held(); n != 12 {
		t.Fatalf("%d slots held, want 12", n)
	}
}

func (s *slotNode) held() int {
	s.n.d.svc.mu.Lock()
	defer s.n.d.svc.mu.Unlock()
	return s.n.d.svc.phones.total
}

// Two phones on a full path each replace their own silent session. Whatever the order, both are served and the path is
// back at its cap: the place a closed session leaves is its heir's, also before the heir looks.
func TestTwoPhonesReplaceTheirSilentSessionsOnAFullPathAtOnce(t *testing.T) {
	const url = "wss://r"
	b := &serviceBook{}
	now := time.Unix(1_800_000_000, 0)
	hold := func(key string, k uint64) *phoneSlot {
		s := b.takePhoneLocked(&phoneSlot{relay: url, key: key})
		at := now
		b.ownPhoneLocked(s, &live{k: k, slot: s, activity: newClientActivity(func() time.Time { return at })})
		return s
	}
	oldA, oldB := hold("a", 1), hold("b", 2)
	for i := range 6 {
		hold("c", uint64(3+i))
	}
	now = now.Add(phoneSilentAfter)
	extra := func(key string) *phoneSlot {
		s, ok := b.reservePhoneOrRoamLocked(pathConn(url), key, now)
		if !ok || !s.over {
			t.Fatalf("%s's handshake: %+v, %v, want an extra slot", key, s, ok)
		}
		return s
	}
	newA, newB := extra("a"), extra("b")
	if _, ok := b.reservePhoneOrRoamLocked(pathConn(url), "a", now); ok {
		t.Fatal("a second extra slot for one key")
	}
	claim := func(s *phoneSlot, want *phoneSlot) {
		if b.settleOverLocked(s) {
			t.Fatal("settled on a full path")
		}
		v := b.roamVictimLocked(s, true, now)
		if v == nil || v.slot != want {
			t.Fatalf("victim %+v", v)
		}
		v.closing = true
		b.replacesLocked(s, want)
	}
	claim(newA, oldA)
	b.releasePhone(oldA)
	// B looks between A's close and A's next look: the free place is A's.
	claim(newB, oldB)
	if newA.over {
		t.Fatal("the heir of a closed session is still past the cap")
	}
	b.releasePhone(oldB)
	if newB.over || b.phones.byRelay[url] != phoneSlotsPerRelay || len(b.phones.overKey) != 0 {
		t.Fatalf("b over %v, %d on the path, extra %v", newB.over, b.phones.byRelay[url], b.phones.overKey)
	}
}

// pathConn is a connection on a relay, as far as its slot goes.
type pathConn string

func (pathConn) Send([]byte) error                    { return nil }
func (pathConn) Recv(context.Context) ([]byte, error) { return nil, relay.ErrClosed }
func (pathConn) Close(uint16) error                   { return nil }
func (c pathConn) Relay() string                      { return string(c) }

// programConn opens a session whose program end the test holds.
func programConn(t *testing.T, s *slotNode, k *ident.Identity) (*session.Secure, net.Conn) {
	t.Helper()
	s.prog.taken = make(chan net.Conn, 1)
	p, err := s.pending(t, s.a, k)
	if err != nil {
		t.Fatal(err)
	}
	sec, err := p.Confirm()
	if err != nil {
		t.Fatal(err)
	}
	return sec, <-s.prog.taken
}

// A phone that is gone never answers the end of its program's stream. Its session ends 30 s after the program closed,
// and its slot returns, long before the relay's idle limit.
func TestASessionWhoseProgramClosedEndsWhenThePhoneStaysSilent(t *testing.T) {
	s, clock := clockedNode(t)
	k := phone(t)
	s.h.setList(t, 1, k)
	sec, program := programConn(t, s, k)
	s.total(t, 1)
	// The program took 10 minutes for its answer: the phone has that long after it to take it.
	clock.pass(10 * time.Minute)
	program.Write([]byte("answer"))
	program.Close()
	if rec, err := sec.Recv(s.ctx); err != nil || string(rec[1:]) != "answer" {
		t.Fatalf("the answer: %q, %v", rec, err)
	}
	if rec, err := sec.Recv(s.ctx); err != nil || rec[0] != stream.TypeFin {
		t.Fatalf("the end of the program's stream: %q, %v", rec, err)
	}
	// A record in between starts the time again: a slow phone still returns credit.
	clock.pass(phoneGoneAfter - time.Second)
	if err := sec.Send([]byte{stream.TypeCredit, 6, 0, 0, 0}); err != nil {
		t.Fatal(err)
	}
	waitForCondition(t, 30*time.Second, "the credit", func() bool { quiet, _ := s.onlyActivity(t).silence(clock.now()); return quiet == 0 })
	clock.pass(phoneGoneAfter - time.Second)
	if s.held() != 1 {
		t.Fatal("the session ended while the phone still took the answer")
	}
	clock.pass(time.Second)
	wantClosed(t, s, "the session of a phone that is gone", sec, wire.CodeTimeout)
	s.total(t, 0)
}

func (s *slotNode) onlyActivity(t *testing.T) *clientActivity {
	t.Helper()
	s.n.d.mu.Lock()
	defer s.n.d.mu.Unlock()
	for _, l := range s.n.d.sessions {
		if l.client {
			return l.activity
		}
	}
	t.Fatal("no client session")
	return nil
}

func TestWhenASessionCountsAsSilent(t *testing.T) {
	c := &phoneClock{at: time.Unix(1_800_000_000, 0)}
	silent := func(a *clientActivity) bool { _, ok := a.silence(c.now()); return ok }
	reading := newClientActivity(c.now)
	reading.away = time.Time{} // in a read from the program
	stuck, closed := newClientActivity(c.now), newClientActivity(c.now)
	closed.away, closed.closed = time.Time{}, c.now()
	c.pass(phoneStuckAfter - time.Millisecond)
	if silent(reading) || silent(stuck) || silent(closed) {
		t.Fatal("silent too soon")
	}
	c.pass(time.Millisecond)
	if silent(reading) || !silent(stuck) || !silent(closed) {
		t.Fatal("after 10 s only a session that cannot go on is silent")
	}
	stuck.record()
	if silent(stuck) {
		t.Fatal("a phone that returns credit is not silent")
	}
	c.pass(phoneSilentAfter - phoneStuckAfter)
	if !silent(reading) {
		t.Fatal("not silent after 45 s")
	}
}

// A phone whose new session replaces one on another path has its place on the new path from the moment that one is
// chosen: another phone cannot take the path's last ordinary place before the old session is closed.
func TestAReplacementFromAnotherPathKeepsItsPlaceOnTheNewOne(t *testing.T) {
	const p, q = "wss://p", "wss://q"
	b := &serviceBook{}
	now := time.Unix(1_800_000_000, 0)
	hold := func(url, key string, k uint64) *phoneSlot {
		s := b.takePhoneLocked(&phoneSlot{relay: url, key: key})
		at := now
		b.ownPhoneLocked(s, &live{k: k, slot: s, activity: newClientActivity(func() time.Time { return at })})
		return s
	}
	for i := range 4 {
		hold(q, "a", uint64(1+i))
	}
	oldB := hold(p, "b", 5)
	for i := range 6 {
		hold(p, "c", uint64(6+i))
	}
	now = now.Add(phoneSilentAfter)
	// 7 on p; a's fifth session goes there, then b's, which finds p full.
	newA, ok := b.reservePhoneOrRoamLocked(pathConn(p), "a", now)
	if !ok || !newA.over {
		t.Fatalf("a: %+v, %v", newA, ok)
	}
	victimA := b.roamVictimLocked(newA, true, now)
	if victimA == nil || victimA.slot.relay != q {
		t.Fatalf("a's victim %+v", victimA)
	}
	victimA.closing = true
	b.replacesLocked(newA, victimA.slot)
	newB, ok := b.reservePhoneOrRoamLocked(pathConn(p), "b", now)
	if !ok || !newB.over {
		t.Fatalf("b: %+v, %v", newB, ok)
	}
	if b.settleOverLocked(newB) {
		t.Fatal("b settled in the place a's session has on the path")
	}
	victimB := b.roamVictimLocked(newB, true, now)
	if victimB == nil || victimB.slot != oldB {
		t.Fatalf("b's victim %+v", victimB)
	}
	b.replacesLocked(newB, oldB)
	b.releasePhone(oldB)
	b.releasePhone(victimA.slot)
	if newA.over || newB.over || b.phones.byRelay[p] != phoneSlotsPerRelay {
		t.Fatalf("a over %v, b over %v, %d on the path", newA.over, newB.over, b.phones.byRelay[p])
	}
}

// The 30 s start at the later of the program's close and the phone's last record.
func TestWhenAPhoneCountsAsGone(t *testing.T) {
	c := &phoneClock{at: time.Unix(1_800_000_000, 0)}
	a := newClientActivity(c.now)
	c.pass(10 * time.Minute)
	a.closed = c.now()
	if left := a.goneIn(c.now()); left != phoneGoneAfter {
		t.Fatalf("%v left at the close, want all of it", left)
	}
	c.pass(phoneGoneAfter - time.Millisecond)
	if left := a.goneIn(c.now()); left != time.Millisecond {
		t.Fatalf("%v left", left)
	}
	a.record()
	if left := a.goneIn(c.now()); left != phoneGoneAfter {
		t.Fatalf("%v left after a record, want all of it", left)
	}
}
