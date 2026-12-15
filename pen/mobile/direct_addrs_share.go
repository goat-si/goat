package mobile

import (
	"encoding/json"
	"errors"
	"fmt"
	"slices"
	"strconv"
	"strings"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
)

// The cache shared with another transport in this process (the phone's Rust Pen transport, through the native
// GoatPenDirectHints bridge). Go stays the only owner: the other transport holds no hints, takes a DialToken and a
// SharedHints snapshot per dial, reports the dial with ObserveShared, asks the node only under the reservation that
// returns, and hands the answer back with CompleteShared. Every result is fenced by the token's per-node generation,
// so an unpair, a reset or a refusal in between makes it change nothing.

const (
	// askHoldFor is how long a refresh reservation keeps the node: one ask's bound plus slack. A holder that vanished
	// (its process task ended) frees the node after it; its late answer no longer owns the node and is dropped.
	askHoldFor = time.Duration(directFetchTimeoutMs)*time.Millisecond + 5*time.Second
	// maxNodeGens bounds nodeGen; past it clearGen is raised (every outstanding token goes stale) and the map restarts.
	maxNodeGens = 4 * directCacheMaxNodes
	// SharedWinnerDirect and SharedWinnerRelay name the path that won a shared dial (ObserveShared).
	SharedWinnerDirect = "direct"
	SharedWinnerRelay  = "relay"
)

// askHold is a node's refresh reservation: when it was taken and its number.
type askHold struct {
	at  time.Time
	seq uint64
}

// dialToken is a parsed DialToken.
type dialToken struct {
	clearGen, nodeGen, issuedMs int64
}

// reserveAskLocked takes the node's refresh reservation when no live one holds it and the node was not asked within
// directRefreshGap; Go's own asks and shared ones take the same reservation.
func (c *DirectAddrCache) reserveAskLocked(nodeID string, now time.Time) (uint64, bool) {
	if h, ok := c.inflight[nodeID]; ok && now.Sub(h.at) < askHoldFor {
		return 0, false
	}
	if now.Sub(c.lastAsk[nodeID]) < directRefreshGap {
		return 0, false
	}
	c.pruneAsksLocked(now)
	if len(c.inflight) >= maxAskTimes {
		for k, h := range c.inflight {
			if now.Sub(h.at) >= askHoldFor {
				delete(c.inflight, k)
			}
		}
	}
	c.askSeq++
	c.inflight[nodeID] = askHold{at: now, seq: c.askSeq}
	c.lastAsk[nodeID] = now
	return c.askSeq, true
}

// releaseAskLocked ends reservation seq and reports whether it was still the node's active one.
func (c *DirectAddrCache) releaseAskLocked(nodeID string, seq uint64) bool {
	if h, ok := c.inflight[nodeID]; ok && h.seq == seq {
		delete(c.inflight, nodeID)
		return true
	}
	return false
}

// bumpNodeLocked raises nodeID's generation (its outstanding tokens go stale).
func (c *DirectAddrCache) bumpNodeLocked(nodeID string) {
	if _, ok := c.nodeGen[nodeID]; !ok && len(c.nodeGen) >= maxNodeGens {
		c.clearGen++
		c.nodeGen = map[string]int64{}
	}
	c.nodeGen[nodeID]++
}

// DialToken is the node's generation as a dial starts (it never waits for the cache file). Pass it to SharedHints,
// ObserveShared, CompleteShared or ObserveDialResultFenced: a forget of this node or a Clear in between makes them
// change nothing.
func (c *DirectAddrCache) DialToken(nodeID string) string {
	c.mu.Lock()
	defer c.mu.Unlock()
	return fmt.Sprintf("v1.%d.%d.%d", c.clearGen, c.nodeGen[nodeID], c.now().UnixMilli())
}

func parseDialToken(token string) (dialToken, bool) {
	parts := strings.Split(token, ".")
	if len(parts) != 4 || parts[0] != "v1" {
		return dialToken{}, false
	}
	var t dialToken
	for i, p := range []*int64{&t.clearGen, &t.nodeGen, &t.issuedMs} {
		v, err := strconv.ParseInt(parts[i+1], 10, 64)
		if err != nil || v < 0 {
			return dialToken{}, false
		}
		*p = v
	}
	return t, true
}

// tokenCurrentLocked reports a well-formed token whose generations are still the node's.
func (c *DirectAddrCache) tokenCurrentLocked(token, nodeID string) (dialToken, bool) {
	t, ok := parseDialToken(token)
	if !ok || t.clearGen != c.clearGen || t.nodeGen != c.nodeGen[nodeID] {
		return dialToken{}, false
	}
	return t, true
}

// canonicalKey is noisePub as the cache stores keys (ident.B64), or false when it is not a key.
func canonicalKey(noisePub string) (string, bool) {
	k, err := ident.DecodeKey(noisePub)
	if err != nil {
		return "", false
	}
	return ident.B64.EncodeToString(k), true
}

// sharedHints is SharedHints' answer: never null arrays.
type sharedHints struct {
	Direct []string `json:"direct"`
	Relays []string `json:"relays"`
}

// SharedHints is the node's cached hints for a shared dial, as JSON {"direct":[...],"relays":[...]}: the direct
// candidates as bare ip:port (ws:// is the only direct scheme the other transport dials; wss:// ones are left out) and
// the relays the node told this phone, both only when the token is current and they were told with noisePub. It waits
// for the cache file only while the file is still being read (directLoadWait); afterwards it answers from memory.
func (c *DirectAddrCache) SharedHints(token, nodeID, noisePub string) string {
	out := sharedHints{Direct: []string{}, Relays: []string{}}
	if key, ok := canonicalKey(noisePub); ok && ident.ValidNodeID(nodeID) {
		c.waitLoaded(directLoadWait)
		c.mu.Lock()
		change := c.evictAndMarkLocked()
		_, current := c.tokenCurrentLocked(token, nodeID)
		e, has := c.entries[nodeID]
		c.mu.Unlock()
		c.persistLater(change)
		if current && has && e.Key == key {
			for _, a := range e.Addrs {
				if bare, ok := strings.CutPrefix(a, "ws://"); ok {
					out.Direct = append(out.Direct, bare)
				}
			}
			out.Relays = append(out.Relays, e.Relays...)
		}
	}
	b, _ := json.Marshal(out)
	return string(b)
}

// ObserveShared records how a shared dial ended and returns a refresh reservation ("" for none). winner is
// SharedWinnerDirect, SharedWinnerRelay or "" (no session); raced the direct candidates the race tried (bare ip:port or
// ws://, newline-separated); refused that the node itself refused this phone (4401 other than "unregistered"). With a
// stale token it changes nothing. A refusal forgets the node when its entry is for noisePub or absent. A relay win
// drops the entry's candidates that lost the race (only an entry stored no later than the token was issued) and asks
// again; a direct win asks only when the entry is missing, for another key or older than directRefreshAge. The
// caller asks the node itself under the reservation and must call CompleteShared with it.
func (c *DirectAddrCache) ObserveShared(token, nodeID, noisePub, winner, raced string, refused bool) string {
	key, ok := canonicalKey(noisePub)
	if !ok || !ident.ValidNodeID(nodeID) {
		return ""
	}
	c.mu.Lock()
	t, current := c.tokenCurrentLocked(token, nodeID)
	if !current {
		c.mu.Unlock()
		return ""
	}
	var change uint64
	e, has := c.entries[nodeID]
	now := c.now()
	switch {
	case refused:
		if !has || e.Key == key {
			change = c.forgetLocked(nodeID)
		}
		c.mu.Unlock()
		c.persistLater(change)
		return ""
	case winner == SharedWinnerRelay:
		if has && e.Key == key && e.At <= t.issuedMs && rangeContainsAny(e.Addrs, canonicalLines(raced)) {
			e.Addrs = nil
			if len(e.Relays) == 0 {
				delete(c.entries, nodeID)
			} else {
				c.entries[nodeID] = e
			}
			c.touchLocked(nodeID)
			change = c.markLocked()
		}
	case winner == SharedWinnerDirect:
		if has && e.Key == key && now.Sub(time.UnixMilli(e.At)) < directRefreshAge {
			c.mu.Unlock()
			return ""
		}
	default:
		c.mu.Unlock()
		return ""
	}
	seq, reserved := c.reserveAskLocked(nodeID, now)
	c.mu.Unlock()
	c.persistLater(change)
	if !reserved {
		return ""
	}
	return strconv.FormatUint(seq, 10)
}

// CompleteShared ends reservation (from ObserveShared). When answered, the reservation is still the node's active
// one and the token current, it stores the node's authenticated answer (direct candidates and relays,
// newline-separated) under noisePub with the rules of the cache's own asks: canonical dialable candidates, at most
// maxDirectCandidates, allowlisted relays, earlier relays kept with their age when the answer has none, an empty
// answer drops the entry. Anything else only releases the reservation it still owns.
func (c *DirectAddrCache) CompleteShared(reservation, token, nodeID, noisePub string, answered bool, direct, relayLines string) {
	seq, err := strconv.ParseUint(reservation, 10, 64)
	if err != nil {
		return
	}
	key, keyOK := canonicalKey(noisePub)
	c.mu.Lock()
	var change uint64
	if c.releaseAskLocked(nodeID, seq) && answered && keyOK {
		if _, current := c.tokenCurrentLocked(token, nodeID); current {
			change = c.applyAnswerLocked(nodeID, key, canonicalLines(direct), parseLines(relayLines))
		}
	}
	c.mu.Unlock()
	c.persistLater(change)
}

// ObserveDialResultFenced is ObserveDialResult for a dial that took token (DialToken) as it started: the node's
// refusal forgets it only when the token is still current and the entry is for the node's key, so a refusal from
// before an unpair and re-pair cannot forget what the new pairing learned.
func (c *DirectAddrCache) ObserveDialResultFenced(epoch int64, token string, id *Identity, node *Node, path string, err error) {
	if c == nil || node == nil {
		return
	}
	code := RelayCloseCode(err)
	if errors.Is(err, ErrNotRegistered) {
		code = 0
	}
	if path == "" && code == CloseCodeNotAdmitted {
		key := ident.B64.EncodeToString(node.noisePub)
		var change uint64
		c.mu.Lock()
		if _, current := c.tokenCurrentLocked(token, node.nodeID); current {
			if e, has := c.entries[node.nodeID]; !has || e.Key == key {
				change = c.forgetLocked(node.nodeID)
			}
		}
		c.mu.Unlock()
		c.persistLater(change)
		return
	}
	c.ObserveDial(epoch, id, node, path, code)
}

// canonicalLines parses newline-separated direct candidates into the cache's canonical form, dropping undialable
// ones and duplicates and keeping at most maxDirectCandidates.
func canonicalLines(raw string) []string {
	var out []string
	for _, line := range parseLines(raw) {
		canon, err := parseDirectCandidate(line)
		if err != nil || slices.Contains(out, canon) {
			continue
		}
		if out = append(out, canon); len(out) == maxDirectCandidates {
			break
		}
	}
	return out
}

func rangeContainsAny(have, want []string) bool {
	for _, a := range have {
		if slices.Contains(want, a) {
			return true
		}
	}
	return false
}
