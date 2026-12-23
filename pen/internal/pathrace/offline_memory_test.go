package pathrace

import (
	"context"
	"errors"
	"fmt"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
	"github.com/goat-si/goat/apps/pen/internal/session"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// offlineRig races relays for one node with a scripted end of every relay socket and a clock the test moves.
type offlineRig struct {
	mem    *OfflineMemory
	now    time.Time
	relays []string
	// basis is what the next dial names as the state of the network, the relays and the token.
	basis string
}

const offlineNode = "aaaaaaaaaaaaaaaaaaaaaaaaaa"

func newOfflineRig(t *testing.T, relays int) *offlineRig {
	t.Helper()
	r := &offlineRig{now: time.UnixMilli(1_800_000_000_000)}
	r.mem = NewOfflineMemory(func() time.Time { return r.now }, func() time.Duration { return time.Duration(r.now.UnixNano()) })
	for range relays {
		// The scripted end never uses the socket, so a relay that holds clients of any node is enough.
		rs := relaytest.New()
		t.Cleanup(rs.Close)
		r.relays = append(r.relays, rs.URL)
	}
	return r
}

// race runs one dial whose sockets all end as end says, and returns how many relays it dialed.
func (r *offlineRig) race(t *testing.T, relays, fallback []string, end func() error) (dialed int, err error) {
	t.Helper()
	d := r.mem.Dial(offlineNode, "noise", OfflineMaxWait, r.basis)
	defer d.End()
	ends := make(chan struct{}, 16)
	_, _, _, err = OpenPathsFallback(WithOfflineDial(context.Background(), d), nil, relays, fallback, offlineNode, func(context.Context, relay.Conn) (*session.Pending, error) {
		ends <- struct{}{}
		return nil, end()
	})
	return len(ends), err
}

func offlineEnd() error { return &relay.CloseError{Code: wire.CodeOffline} }

// Only a 4404 before message 2 says "offline": no other end of a socket is ever remembered, however often it comes,
// and one of them between two 4404s starts the count again.
func TestOnlyTwoOfflineAnswersInARowAreRemembered(t *testing.T) {
	for _, tc := range []struct {
		name string
		err  error
	}{
		{"4401 not admitted", &relay.CloseError{Code: wire.CodeNotAdmitted}},
		{"4403 the relay refuses the token", &relay.CloseError{Code: wire.CodeRelayAuth, Reason: "expired"}},
		{"4429 busy", &relay.CloseError{Code: wire.CodeCaps}},
		{"4400 crypto", &relay.CloseError{Code: wire.CodeCrypto}},
		{"a message 2 that does not verify", fmt.Errorf("%w: forged", session.ErrBadMessage2)},
		{"4408 timeout", &relay.CloseError{Code: wire.CodeTimeout}},
		{"a deadline", context.DeadlineExceeded},
		{"a lost connection", &relay.CloseError{Code: 1006}},
	} {
		t.Run(tc.name, func(t *testing.T) {
			r := newOfflineRig(t, 1)
			other := func() error { return tc.err }
			for i := range 4 {
				if n, err := r.race(t, r.relays, nil, other); n != 1 || err == nil {
					t.Fatalf("dial %d: %d sockets (%v), want 1", i+1, n, err)
				}
			}
			for _, end := range []func() error{offlineEnd, other, offlineEnd} {
				if n, _ := r.race(t, r.relays, nil, end); n != 1 {
					t.Fatal("a dial was held back before two 4404 in a row")
				}
			}
			if n, _ := r.race(t, r.relays, nil, offlineEnd); n != 1 {
				t.Fatal("the 4404 before the other end still counted")
			}
			n, err := r.race(t, r.relays, nil, offlineEnd)
			if n != 0 || relay.CodeOf(err) != wire.CodeOffline {
				t.Fatalf("after two 4404 in a row: %d sockets and %v, want none and 4404", n, err)
			}
		})
	}
}

// What a dial from before a reset learns is never written, whichever reset it was.
func TestADialFromBeforeAResetCannotWrite(t *testing.T) {
	for name, reset := range map[string]func(*offlineRig){
		"everything":       func(r *offlineRig) { r.mem.Reset() },
		"this member":      func(r *offlineRig) { r.mem.ForgetPeer("noise") },
		"another basis":    func(r *offlineRig) { r.basis = "another network"; r.mem.Dial("x", "x", time.Second, r.basis).End() },
		"its own dial end": nil,
	} {
		t.Run(name, func(t *testing.T) {
			r := newOfflineRig(t, 1)
			if _, err := r.race(t, r.relays, nil, offlineEnd); err == nil {
				t.Fatal("the race succeeded")
			}
			if reset == nil {
				d := r.mem.Dial(offlineNode, "noise", OfflineMaxWait, "")
				d.End()
				d.ended(r.relays[0], offlineEnd())
			} else if _, err := r.race(t, r.relays, nil, func() error { reset(r); return offlineEnd() }); err == nil {
				t.Fatal("the race succeeded")
			}
			// The late 4404 counts for nothing: a reset leaves two dials to make before the member is remembered, the
			// dial's own end the one after the first race's.
			want := []int{1, 1, 0}
			if reset == nil {
				want = want[1:]
			}
			for i, w := range want {
				if n, _ := r.race(t, r.relays, nil, offlineEnd); n != w {
					t.Fatalf("dial %d after the late 4404 opened %d sockets, want %d", i+1, n, w)
				}
			}
		})
	}
}

// A reset for one member leaves the dials to another alone.
func TestForgettingOneMemberLeavesAnothersDialAlone(t *testing.T) {
	r := newOfflineRig(t, 1)
	for range 2 {
		if _, err := r.race(t, r.relays, nil, func() error { r.mem.ForgetPeer("somebody else"); return offlineEnd() }); err == nil {
			t.Fatal("the race succeeded")
		}
	}
	if n, _ := r.race(t, r.relays, nil, offlineEnd); n != 0 {
		t.Fatal("the member is not remembered")
	}
}

// Dials that ran side by side saw the same moment: together they count as one 4404, and a slow one that ends after
// the member was remembered changes nothing.
func TestDialsSideBySideCountOnce(t *testing.T) {
	r := newOfflineRig(t, 1)
	u := r.relays[0]
	var side []*OfflineDial
	for range 5 {
		side = append(side, r.mem.Dial(offlineNode, "noise", OfflineMaxWait, ""))
	}
	for _, d := range side[:4] {
		d.ended(u, offlineEnd())
		d.End()
	}
	if n, _ := r.race(t, r.relays, nil, offlineEnd); n != 1 {
		t.Fatal("four 4404 of one moment were remembered")
	}
	side[4].ended(u, errors.New("timed out"))
	side[4].End()
	if n, _ := r.race(t, r.relays, nil, offlineEnd); n != 0 {
		t.Fatal("an older dial's late end undid the memory")
	}
}

// A message 2 that verified ends the memory for that relay, even from a dial that started earlier.
func TestAnAnswerEndsTheMemoryForItsRelay(t *testing.T) {
	r := newOfflineRig(t, 2)
	early := r.mem.Dial(offlineNode, "noise", OfflineMaxWait, "")
	defer early.End()
	for range 2 {
		r.race(t, r.relays, nil, offlineEnd)
	}
	early.answered(r.relays[0])
	if n, _ := r.race(t, r.relays, nil, offlineEnd); n != 1 {
		t.Fatalf("%d relays dialed, want only the one that answered", n)
	}
}

// Remembered relays count as failed at once, so the fallback relays start without their head start, and a relay named
// in another spelling is the same relay.
func TestFallbackRelaysStartAtOnceWhenTheOthersAreRemembered(t *testing.T) {
	defer SetFallbackHeadStart(time.Hour)()
	defer SetPrimaryHeadStart(time.Hour)()
	r := newOfflineRig(t, 3)
	for range 2 {
		r.race(t, r.relays[:2], nil, offlineEnd)
	}
	spelled := []string{r.relays[0] + "/", r.relays[1] + "/"}
	start := time.Now()
	n, err := r.race(t, spelled, r.relays[2:], offlineEnd)
	if n != 1 || relay.CodeOf(err) != wire.CodeOffline {
		t.Fatalf("%d relays dialed (%v), want the fallback alone", n, err)
	}
	if took := time.Since(start); took > 10*time.Second {
		t.Fatalf("the fallback waited %v", took)
	}
	r.race(t, spelled, r.relays[2:], offlineEnd)
	if n, err := r.race(t, spelled, r.relays[2:], offlineEnd); n != 0 || relay.CodeOf(err) != wire.CodeOffline {
		t.Fatalf("every relay remembered: %d dialed (%v), want none and 4404", n, err)
	}
}

// The memory holds a bounded number of entries and drops the one whose 4404 is the oldest.
func TestTheOfflineMemoryIsBounded(t *testing.T) {
	r := newOfflineRig(t, 0)
	learn := func(node string) {
		d := r.mem.Dial(node, node, OfflineMaxWait, "")
		d.ended("https://relay.example", offlineEnd())
		d.End()
	}
	held := func(node string) bool {
		d := r.mem.Dial(node, node, OfflineMaxWait, "")
		defer d.End()
		return d.offline("https://relay.example")
	}
	for i := range offlineMaxEntries {
		learn(fmt.Sprint(i))
	}
	learn("0") // the second in a row: now the latest
	learn("one more")
	if n := len(r.mem.entries); n != offlineMaxEntries {
		t.Fatalf("%d entries, want %d", n, offlineMaxEntries)
	}
	if !held("0") {
		t.Fatal("the entry that was just renewed was dropped")
	}
	learn("1") // dropped as the oldest: this 4404 is its first again
	if held("1") {
		t.Fatal("the oldest entry was kept")
	}
	if n := len(r.mem.dials); n != 0 {
		t.Fatalf("%d dials still listed", n)
	}
}

// A node without a memory, and a dial without one, race as before.
func TestNoMemoryRemembersNothing(t *testing.T) {
	var m *OfflineMemory
	m.Reset()
	m.ForgetPeer("noise")
	d := m.Dial(offlineNode, "noise", OfflineMaxWait, "")
	d.ended("https://relay.example", offlineEnd())
	d.answered("https://relay.example")
	if d.offline("https://relay.example") {
		t.Fatal("no memory remembered a relay")
	}
	d.End()
}

// Only a dial whose every relay said 4404 twice in a row found the member offline.
func TestADialFindsTheMemberOfflineOnlyWhenEveryRelaySaidSoTwice(t *testing.T) {
	r := newOfflineRig(t, 2)
	a, b := r.relays[0], r.relays[1]
	// dial asks for both relays, ends each socket that opens with its error, and returns what the dial found.
	dial := func(ends ...error) (found bool, d *OfflineDial) {
		d = r.mem.Dial(offlineNode, "noise", OfflineMaxWait, "")
		for i, u := range []string{a, b} {
			if !d.offline(u) && ends[i] != nil {
				d.ended(u, ends[i])
			}
		}
		return d.Offline(), d
	}
	expect := func(want bool, what string, ends ...error) {
		t.Helper()
		found, d := dial(ends...)
		if found != want {
			t.Fatalf("%s: offline=%v, want %v", what, found, want)
		}
		if d.End(); d.Offline() {
			t.Fatalf("%s: a dial that ended still finds the member offline", what)
		}
	}
	gone := offlineEnd()
	expect(false, "one 4404 on each relay", gone, gone)
	expect(true, "two in a row on each relay", gone, gone)
	expect(true, "both relays remembered", nil, nil)
	r.mem.Reset()
	expect(false, "after a reset", gone, gone)
	for _, other := range []error{
		&relay.CloseError{Code: wire.CodeNotAdmitted}, &relay.CloseError{Code: wire.CodeRelayAuth}, &relay.CloseError{Code: wire.CodeCaps},
		&relay.CloseError{Code: wire.CodeTimeout}, &relay.CloseError{Code: wire.CodeCrypto}, context.DeadlineExceeded,
	} {
		expect(false, fmt.Sprintf("the second relay ends with %v", other), gone, other)
		expect(false, fmt.Sprintf("the second relay ends with %v again", other), gone, other)
	}
	// A relay that never answered the race (it was still connecting when the race ended) says nothing either.
	expect(false, "no answer from the second relay", nil, nil)
	if d := r.mem.Dial(offlineNode, "noise", OfflineMaxWait, ""); d.Offline() {
		t.Fatal("a dial without a relay found the member offline")
	}
}

// Dials side by side share one moment: none of them finds the member offline. And what the relays said counts for
// nothing once the member itself was heard from.
func TestDialsSideBySideAndResetDialsFindNobodyOffline(t *testing.T) {
	r := newOfflineRig(t, 1)
	u := r.relays[0]
	var side []*OfflineDial
	for range 5 {
		d := r.mem.Dial(offlineNode, "noise", OfflineMaxWait, "")
		d.offline(u)
		side = append(side, d)
	}
	for i, d := range side {
		if d.ended(u, offlineEnd()); d.Offline() {
			t.Fatalf("dial %d of one moment found the member offline", i+1)
		}
		d.End()
	}
	d := r.mem.Dial(offlineNode, "noise", OfflineMaxWait, "")
	defer d.End()
	d.offline(u)
	if d.ended(u, offlineEnd()); !d.Offline() {
		t.Fatal("the second 4404 in a row did not count")
	}
	if r.mem.ForgetPeer("noise"); d.Offline() {
		t.Fatal("the member was heard from and still counts as offline")
	}
}
