package pathrace

import (
	"context"
	"sync"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

const (
	// OfflineFirstWait is how long a relay's second 4404 in a row for a member is remembered; each further one doubles
	// the wait, up to OfflineMaxWait.
	OfflineFirstWait = 5 * time.Second
	OfflineMaxWait   = 30 * time.Second
	// offlineAfter is how many 4404 in a row it takes to remember one. A single 4404 also comes from a relay that is
	// just replacing a live member's uplink.
	offlineAfter = 2
	// offlineMaxEntries bounds the memory: a full mesh on several relays fits, and past it the entry whose last 4404 is
	// the oldest goes first.
	offlineMaxEntries = 4096
)

// OfflineMemory remembers which relays just answered 4404 (no uplink) for a member, so that a program that keeps asking
// for an offline member does not open a new relay connection each time. It only ever saves a dial that would most
// likely end 4404 again: it grants nothing and holds no session, and a member it does not know is dialed as always.
//
// Only a dial that carries an OfflineDial (WithOfflineDial) reads or writes it. All methods accept a nil receiver.
type OfflineMemory struct {
	now   func() time.Time
	awake func() time.Duration

	mu      sync.Mutex
	entries map[offlineKey]*offlineEntry
	// dials are the dials under way: a reset marks them stale, so what they learned before it is never written.
	dials map[*OfflineDial]struct{}
	// counted numbers the 4404s counted so far. It orders dials and answers without a clock.
	counted uint64
	basis   string
}

type offlineKey struct{ relay, nodeID, noisePub string }

type offlineEntry struct {
	// streak is the number of 4404 in a row and last the number (OfflineMemory.counted) of the latest one.
	streak int
	last   uint64
	// at and awake are the wall clock and the awake clock at the latest 4404, and wait is how long it holds (0 while
	// the streak is too short).
	at    time.Time
	awake time.Duration
	wait  time.Duration
}

// NewOfflineMemory returns an empty memory that reads the wall clock from now and, from awake, a clock that nobody sets
// and that may stand still while the machine sleeps.
func NewOfflineMemory(now func() time.Time, awake func() time.Duration) *OfflineMemory {
	return &OfflineMemory{now: now, awake: awake, entries: map[offlineKey]*offlineEntry{}, dials: map[*OfflineDial]struct{}{}}
}

// wall is the time without its monotonic reading, which can stop while the machine sleeps.
func (m *OfflineMemory) wall() time.Time { return m.now().Round(0) }

// OfflineDial is one dial's use of an OfflineMemory. A nil one remembers and learns nothing.
type OfflineDial struct {
	mem              *OfflineMemory
	nodeID, noisePub string
	maxWait          time.Duration
	// since is OfflineMemory.counted when the dial started; stale is set by a reset and by End. Both under mem.mu.
	since uint64
	stale bool
	// relays are the relays of the dial's race, true for each one that two 4404 in a row count as offline (Offline).
	relays map[offlineKey]bool
}

// Dial starts a dial to the member nodeID with the Noise key noisePub. No 4404 holds it back for longer than maxWait.
// basis names everything a relay's answer depends on besides the member (the network, the relay list, the token): when
// it differs from the last dial's, everything remembered is forgotten first. End the dial when its race is over.
func (m *OfflineMemory) Dial(nodeID, noisePub string, maxWait time.Duration, basis string) *OfflineDial {
	if m == nil {
		return nil
	}
	m.mu.Lock()
	defer m.mu.Unlock()
	if basis != m.basis {
		m.resetLocked()
		m.basis = basis
	}
	d := &OfflineDial{mem: m, nodeID: nodeID, noisePub: noisePub, maxWait: maxWait, since: m.counted, relays: map[offlineKey]bool{}}
	m.dials[d] = struct{}{}
	return d
}

// Reset forgets everything, also what the dials under way are about to learn.
func (m *OfflineMemory) Reset() {
	if m == nil {
		return
	}
	m.mu.Lock()
	defer m.mu.Unlock()
	m.resetLocked()
}

func (m *OfflineMemory) resetLocked() {
	clear(m.entries)
	for d := range m.dials {
		d.stale = true
	}
}

// ForgetPeer is Reset for the member with the Noise key noisePub alone.
func (m *OfflineMemory) ForgetPeer(noisePub string) {
	if m == nil {
		return
	}
	m.mu.Lock()
	defer m.mu.Unlock()
	for k := range m.entries {
		if k.noisePub == noisePub {
			delete(m.entries, k)
		}
	}
	for d := range m.dials {
		if d.noisePub == noisePub {
			d.stale = true
		}
	}
}

// End takes the dial out of the memory; it changes nothing afterwards.
func (d *OfflineDial) End() {
	if d == nil {
		return
	}
	d.mem.mu.Lock()
	defer d.mem.mu.Unlock()
	d.stale = true
	delete(d.mem.dials, d)
}

func (d *OfflineDial) key(relayURL string) offlineKey {
	return offlineKey{relay: wire.RelayKey(relayURL), nodeID: d.nodeID, noisePub: d.noisePub}
}

// Offline reports whether every relay of the dial's race said twice in a row that the member is offline, this time or
// when it was last asked. Together with a race that ended 4404 it means that the member is gone. False once anything
// was reset since the dial started, and after End.
func (d *OfflineDial) Offline() bool {
	if d == nil {
		return false
	}
	d.mem.mu.Lock()
	defer d.mem.mu.Unlock()
	if d.stale || len(d.relays) == 0 {
		return false
	}
	for _, offline := range d.relays {
		if !offline {
			return false
		}
	}
	return true
}

// offline reports whether relayURL's last 4404 for the member still holds for this dial. The race asks it once for
// each of its relays.
func (d *OfflineDial) offline(relayURL string) bool {
	if d == nil {
		return false
	}
	d.mem.mu.Lock()
	defer d.mem.mu.Unlock()
	k := d.key(relayURL)
	d.relays[k] = false
	e := d.mem.entries[k]
	if e == nil {
		return false
	}
	// Whichever clock shows the wait as over ends it: the wall clock counts time asleep, the awake clock runs on when
	// the wall clock is set back. A 4404 in the future of the wall clock has no known age and no longer holds either.
	wait := min(e.wait, d.maxWait)
	age := d.mem.wall().Sub(e.at)
	d.relays[k] = age >= 0 && age < wait && d.mem.awake()-e.awake < wait
	return d.relays[k]
}

// ended tells the memory how relayURL ended the dial's socket before the member's message 2 (err).
func (d *OfflineDial) ended(relayURL string, err error) {
	if d == nil {
		return
	}
	d.mem.mu.Lock()
	defer d.mem.mu.Unlock()
	k := d.key(relayURL)
	e := d.mem.entries[k]
	// "In a row" means one dial after the other: dials that ran side by side saw the same moment, which may be a relay
	// replacing the member's uplink, and an older dial that ends late says nothing about what was learned since.
	if d.stale || e != nil && e.last > d.since {
		return
	}
	if relay.CodeOf(err) != wire.CodeOffline {
		delete(d.mem.entries, k)
		return
	}
	if e == nil {
		d.mem.makeRoomLocked()
		e = &offlineEntry{}
		d.mem.entries[k] = e
	}
	d.mem.counted++
	e.last, e.at, e.awake = d.mem.counted, d.mem.wall(), d.mem.awake()
	if e.streak++; e.streak >= offlineAfter {
		e.wait = min(max(2*e.wait, OfflineFirstWait), OfflineMaxWait)
		d.relays[k] = true
	}
}

// answered tells the memory that the member's message 2 verified on relayURL: it is online there.
func (d *OfflineDial) answered(relayURL string) {
	if d == nil {
		return
	}
	d.mem.mu.Lock()
	defer d.mem.mu.Unlock()
	delete(d.mem.entries, d.key(relayURL))
}

func (m *OfflineMemory) makeRoomLocked() {
	if len(m.entries) < offlineMaxEntries {
		return
	}
	var oldest offlineKey
	first := true
	for k, e := range m.entries {
		if first || e.last < m.entries[oldest].last {
			oldest, first = k, false
		}
	}
	delete(m.entries, oldest)
}

type offlineDialKey struct{}

// WithOfflineDial returns ctx under which OpenPathsFallback asks d before it dials a relay, and tells it how each relay
// answered. A relay d still holds offline is not dialed and counts as failed with 4404 at once; direct candidates are
// dialed whatever d says.
func WithOfflineDial(ctx context.Context, d *OfflineDial) context.Context {
	return context.WithValue(ctx, offlineDialKey{}, d)
}

func offlineDialOf(ctx context.Context) *OfflineDial {
	d, _ := ctx.Value(offlineDialKey{}).(*OfflineDial)
	return d
}
