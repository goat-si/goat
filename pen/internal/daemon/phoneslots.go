package daemon

import (
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// Phone slots (contract "Phone slots"): every kind 0x01 handshake from a key admitted by a list, and every
// service-pair handshake, holds one slot from before message 2 until its session ends, so phones and pairings take at
// most 8 of a relay's 32 active sessions.
const (
	phoneSlotsPerRelay = 8
	phoneSlotsPerNode  = 12
	phoneSlotsPerKey   = 4
)

// errNoPhoneSlot refuses a handshake that finds every slot it could take held (contract "Phone slots", v1.6): 4429,
// busy and retryable. It is never 4401, which says the key is not admitted: a phone takes that for "no longer paired"
// and a path race ends on it, while slot pressure ends when another session of the same phone or relay closes.
var errNoPhoneSlot = &relay.CloseError{Code: wire.CodeCaps}

// phoneSlot is one held slot; released makes release idempotent. Every field is guarded by serviceBook.mu.
type phoneSlot struct {
	relay, key string
	released   bool
	// peer is the client's address key on a direct session (relay.directConn.PeerKey), "" on a relay: with relay it
	// names the path the session came on.
	peer string
	// owner is the registered client session holding the slot (set by registerClient), nil until then.
	owner *live
	// over marks a slot taken past phoneSlotsPerKey because the key roamed (reservePhoneOrRoamLocked); its handshake's
	// confirmation closes one older session of the key on another path before the session is served (roamPhone).
	over bool
}

// phoneCounts are the slots held, by configured relay, by initiator key and in total.
type phoneCounts struct {
	byRelay map[string]int
	byKey   map[string]int
	total   int
	// held is every held slot by key; overKey marks a key with an over-cap slot in flight (at most one per key).
	held    map[string]map[*phoneSlot]struct{}
	overKey map[string]bool
}

// pathOf names the path conn came on: its relay, or relay.DirectLabel and the client's address key.
func pathOf(conn relay.Conn) (relayURL, peer string) {
	relayURL = relayOf(conn)
	if p, ok := conn.(interface{ PeerKey() string }); ok && relayURL == relay.DirectLabel {
		peer = p.PeerKey()
	}
	return relayURL, peer
}

// reservePhoneLocked takes a slot for key on conn's path if all three caps have room; serviceBook.mu is held.
func (b *serviceBook) reservePhoneLocked(conn relay.Conn, key string) (*phoneSlot, bool) {
	c := &b.phones
	relayURL, peer := pathOf(conn)
	if c.byRelay[relayURL] >= phoneSlotsPerRelay || c.total >= phoneSlotsPerNode || c.byKey[key] >= phoneSlotsPerKey {
		return nil, false
	}
	return b.takePhoneLocked(&phoneSlot{relay: relayURL, peer: peer, key: key}), true
}

// reservePhoneOrRoamLocked is reservePhoneLocked for a listed client's handshake, which may also take one slot past
// phoneSlotsPerKey when the key's own slots are all that is full and one of them is held by a registered session on
// another path (the phone moved, say from Wi-Fi direct to a relay on cellular, and its old sockets have not ended yet).
// The relay and node caps still hold, a key has at most one such slot at a time, and nothing is closed here: message
// 1 proves nothing fresh (it can be replayed), so only the confirmed handshake closes the older session (roamPhone).
// serviceBook.mu is held.
func (b *serviceBook) reservePhoneOrRoamLocked(conn relay.Conn, key string) (*phoneSlot, bool) {
	if s, ok := b.reservePhoneLocked(conn, key); ok {
		return s, true
	}
	c := &b.phones
	relayURL, peer := pathOf(conn)
	s := &phoneSlot{relay: relayURL, peer: peer, key: key, over: true}
	if c.byRelay[relayURL] >= phoneSlotsPerRelay || c.total >= phoneSlotsPerNode || c.overKey[key] || b.roamVictimLocked(s, false) == nil {
		return nil, false
	}
	c.overKey[key] = true
	return b.takePhoneLocked(s), true
}

// roamVictimLocked is the oldest registered listed-client session of s's key on a path other than s's, or nil;
// serviceBook.mu is held. With claiming set, d.mu is held too and a session already closing does not count.
func (b *serviceBook) roamVictimLocked(s *phoneSlot, claiming bool) *live {
	var victim *live
	for o := range b.phones.held[s.key] {
		l := o.owner
		if o == s || l == nil || l.inv != nil || (o.relay == s.relay && o.peer == s.peer) || claiming && l.closing {
			continue
		}
		if victim == nil || l.k < victim.k {
			victim = l
		}
	}
	return victim
}

// takePhoneLocked counts s as held; serviceBook.mu is held.
func (b *serviceBook) takePhoneLocked(s *phoneSlot) *phoneSlot {
	c := &b.phones
	if c.byRelay == nil {
		c.byRelay, c.byKey = map[string]int{}, map[string]int{}
		c.held, c.overKey = map[string]map[*phoneSlot]struct{}{}, map[string]bool{}
	}
	c.byRelay[s.relay]++
	c.byKey[s.key]++
	if c.held[s.key] == nil {
		c.held[s.key] = map[*phoneSlot]struct{}{}
	}
	c.held[s.key][s] = struct{}{}
	c.total++
	b.notePhonesLocked()
	return s
}

// ownPhoneLocked records the registered session that holds s; serviceBook.mu is held.
func (b *serviceBook) ownPhoneLocked(s *phoneSlot, l *live) {
	if s != nil && !s.released {
		s.owner = l
	}
}

// settleOverLocked makes an over-cap slot an ordinary one once its key is back within phoneSlotsPerKey, and reports
// whether s is within the cap; serviceBook.mu is held.
func (b *serviceBook) settleOverLocked(s *phoneSlot) bool {
	if !s.over {
		return true
	}
	if s.released || b.phones.byKey[s.key] > phoneSlotsPerKey {
		return false
	}
	s.over = false
	delete(b.phones.overKey, s.key)
	return true
}

// releasePhone returns s once, whatever ended its session.
func (b *serviceBook) releasePhone(s *phoneSlot) {
	b.mu.Lock()
	defer b.mu.Unlock()
	if s.released {
		return
	}
	s.released = true
	c := &b.phones
	if s.over {
		s.over = false
		delete(c.overKey, s.key)
	}
	if delete(c.held[s.key], s); len(c.held[s.key]) == 0 {
		delete(c.held, s.key)
	}
	s.owner = nil
	for _, m := range []struct {
		counts map[string]int
		k      string
	}{{c.byRelay, s.relay}, {c.byKey, s.key}} {
		if m.counts[m.k]--; m.counts[m.k] == 0 {
			delete(m.counts, m.k)
		}
	}
	c.total--
	b.notePhonesLocked()
}

// notePhonesLocked tells a test hook the node-wide count, in the order the changes happen.
func (b *serviceBook) notePhonesLocked() {
	if b.onPhones != nil {
		b.onPhones(b.phones.total)
	}
}
