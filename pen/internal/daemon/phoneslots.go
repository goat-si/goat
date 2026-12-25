package daemon

import (
	"time"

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
	// over marks a slot taken past a cap because the key roamed (reservePhoneOrRoamLocked); its handshake's
	// confirmation closes one other session of the key before the session is served (roamPhone).
	over bool
	// heir is the over-cap slot that takes this one's place when it is released (set when roamPhone claims the session).
	heir *phoneSlot
	// replaces is the slot this over-cap one is the heir of.
	replaces *phoneSlot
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

// reservePhoneOrRoamLocked is reservePhoneLocked for a listed client's handshake, which may also take one slot past the
// caps when a registered service session of the same key can make way for it (roamVictimLocked). Old sockets can remain
// open even when the phone returns on the same relay or direct path. A key has at most one such slot at a time, and
// nothing is closed here: message 1 proves nothing fresh (it can be replayed), so only the confirmed handshake closes
// the other session (roamPhone). serviceBook.mu is held.
func (b *serviceBook) reservePhoneOrRoamLocked(conn relay.Conn, key string, now time.Time) (*phoneSlot, bool) {
	if s, ok := b.reservePhoneLocked(conn, key); ok {
		return s, true
	}
	relayURL, peer := pathOf(conn)
	s := &phoneSlot{relay: relayURL, peer: peer, key: key, over: true}
	if b.phones.overKey[key] || b.roamVictimLocked(s, false, now) == nil {
		return nil, false
	}
	b.phones.overKey[key] = true
	return b.takePhoneLocked(s), true
}

// phoneRoomLocked reports which caps have room for s beside the held slots other than itself; without extra, slots past
// the caps do not count (each of them still replaces another or goes), except on a path they come to from another. serviceBook.mu is held.
func (b *serviceBook) phoneRoomLocked(s *phoneSlot, extra bool) (key, path, node bool) {
	var ofKey, onPath, total int
	for _, slots := range b.phones.held {
		for o := range slots {
			if o == s {
				continue
			}
			if o.over && !extra {
				if v := o.replaces; v != nil && v.relay != o.relay && o.relay == s.relay {
					onPath++ // the slot it replaces counts for the key and the node, on another path
				}
				continue
			}
			total++
			if o.key == s.key {
				ofKey++
			}
			if o.relay == s.relay {
				onPath++
			}
		}
	}
	return ofKey < phoneSlotsPerKey, onPath < phoneSlotsPerRelay, total < phoneSlotsPerNode
}

// roamVictimLocked is the registered service session of s's key that makes way for s, or nil: the one that has been
// silent longest (clientActivity.silence), else, when only the key's own slots are full, the oldest. A full path needs a
// silent session on that path. With claiming set, d.mu is held too, a session already closing does not count, and
// neither do other keys' slots past the caps. serviceBook.mu is held.
func (b *serviceBook) roamVictimLocked(s *phoneSlot, claiming bool, now time.Time) *live {
	_, path, node := b.phoneRoomLocked(s, !claiming)
	var silent, oldest *live
	var longest time.Duration
	for o := range b.phones.held[s.key] {
		l := o.owner
		if o == s || l == nil || l.inv != nil || claiming && l.closing || !path && o.relay != s.relay {
			continue
		}
		if quiet, ok := l.activity.silence(now); ok && (silent == nil || quiet > longest) {
			silent, longest = l, quiet
		}
		if oldest == nil || l.k < oldest.k {
			oldest = l
		}
	}
	if silent != nil || !path || !node {
		return silent
	}
	return oldest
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

// settleOverLocked makes an over-cap slot an ordinary one when the ordinary slots leave room for it under every cap,
// and reports whether s is an ordinary slot; serviceBook.mu is held.
func (b *serviceBook) settleOverLocked(s *phoneSlot) bool {
	if s.released {
		return false
	}
	if s.over {
		if key, path, node := b.phoneRoomLocked(s, false); !key || !path || !node {
			return false
		}
		b.ordinaryLocked(s)
	}
	return true
}

// replacesLocked makes s the heir of old, whose session is claimed; serviceBook.mu is held.
func (b *serviceBook) replacesLocked(s, old *phoneSlot) { old.heir, s.replaces = s, old }

// ordinaryLocked ends s's time past the caps; serviceBook.mu is held.
func (b *serviceBook) ordinaryLocked(s *phoneSlot) {
	if s.over {
		s.over = false
		delete(b.phones.overKey, s.key)
	}
}

// releasePhone returns s once, whatever ended its session. A slot past the caps that waits for it takes its place in the
// same step, so no other key can.
func (b *serviceBook) releasePhone(s *phoneSlot) {
	b.mu.Lock()
	defer b.mu.Unlock()
	if s.released {
		return
	}
	s.released = true
	c := &b.phones
	b.ordinaryLocked(s)
	if h := s.heir; h != nil && !h.released {
		b.ordinaryLocked(h)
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
