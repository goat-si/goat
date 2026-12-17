package mobile

import (
	"encoding/json"
	"path/filepath"
	"testing"
	"time"
)

func sharedHintsOf(t *testing.T, c *DirectAddrCache, nodeID, pub string) sharedHints {
	t.Helper()
	var h sharedHints
	raw := c.SharedHints(c.DialToken(nodeID), nodeID, pub)
	if err := json.Unmarshal([]byte(raw), &h); err != nil || h.Direct == nil || h.Relays == nil {
		t.Fatalf("SharedHints = %s (%v): want both arrays, never null", raw, err)
	}
	return h
}

// learnShared runs one shared dial that a relay won and answers its ask with direct.
func learnShared(t *testing.T, c *DirectAddrCache, nodeID, pub, direct string) {
	t.Helper()
	tok := c.DialToken(nodeID)
	res := c.ObserveShared(tok, nodeID, pub, "", SharedWinnerRelay, "", false)
	if res == "" {
		t.Fatalf("a relay win for %s reserved no ask", nodeID)
	}
	c.CompleteShared(res, tok, nodeID, pub, "", true, direct, "")
}

// Refusals and unpairs are fenced per node: a refusal from before an unpair + re-pair leaves the new pairing's hints,
// a refusal for one node still forgets it after another node was forgotten, and Clear fences every outstanding token.
func TestSharedDialTokensFenceRefusalsAndUnpairPerNode(t *testing.T) {
	now := time.Now()
	c := NewDirectAddrCache("")
	c.now = func() time.Time { return now }
	a, aPub := cacheNode(t)
	b, bPub := cacheNode(t)
	learnShared(t, c, a.nodeID, aPub, "10.0.0.7:47021")
	learnShared(t, c, b.nodeID, bPub, "10.0.0.8:47021")
	if got := sharedHintsOf(t, c, a.nodeID, aPub).Direct; len(got) != 1 || got[0] != "10.0.0.7:47021" {
		t.Fatalf("A's shared hints = %v", got)
	}

	// Two dials start; A refuses first, then B: forgetting A must not make B's refusal stale.
	tokA, tokB := c.DialToken(a.nodeID), c.DialToken(b.nodeID)
	c.ObserveShared(tokA, a.nodeID, aPub, "", "", "", true)
	c.ObserveShared(tokB, b.nodeID, bPub, "", "", "", true)
	if len(sharedHintsOf(t, c, b.nodeID, bPub).Direct) != 0 {
		t.Fatal("B's refusal was lost because A was forgotten first")
	}

	// A dial starts, the phone unpairs and pairs A again, the new pairing learns; the old dial's refusal arrives late.
	now = now.Add(directRefreshGap)
	old := c.DialToken(a.nodeID)
	c.Forget(a.nodeID)
	learnShared(t, c, a.nodeID, aPub, "10.0.0.9:47021")
	c.ObserveShared(old, a.nodeID, aPub, "", "", "", true)
	if got := sharedHintsOf(t, c, a.nodeID, aPub).Direct; len(got) != 1 || got[0] != "10.0.0.9:47021" {
		t.Fatalf("a refusal from before the re-pair forgot the new pairing's hints: %v", got)
	}

	// Clear between a reservation and its answer: the answer is not stored and the reservation is released.
	now = now.Add(directRefreshGap)
	tok := c.DialToken(b.nodeID)
	res := c.ObserveShared(tok, b.nodeID, bPub, "", SharedWinnerRelay, "", false)
	c.Clear()
	c.CompleteShared(res, tok, b.nodeID, bPub, "", true, "10.0.0.10:47021", "")
	if c.Len() != 0 {
		t.Fatal("an answer from before Clear was stored")
	}
	if _, held := c.inflight[b.nodeID]; held {
		t.Fatal("the reservation outlived its completion")
	}
	// A malformed token changes nothing and gets nothing.
	if c.ObserveShared("v2.0.0.0.0", b.nodeID, bPub, "", SharedWinnerRelay, "", false) != "" {
		t.Fatal("a malformed token reserved an ask")
	}
}

// One refresh reservation per node serves both transports, and only the active reservation may publish: an answer
// whose reservation expired and was replaced is dropped (Go's own asks too), and Go's own ask waits for a shared one.
func TestOnlyTheActiveRefreshReservationPublishes(t *testing.T) {
	now := time.Now()
	c := NewDirectAddrCache("")
	c.now = func() time.Time { return now }
	asks := 0
	c.fetch = func(*Identity, *Node, int) ([]string, error) { asks++; return []string{"ws://10.0.0.5:47021"}, nil }
	phone, _ := NewIdentity()
	n, pub := cacheNode(t)

	tok := c.DialToken(n.nodeID)
	first := c.ObserveShared(tok, n.nodeID, pub, "", SharedWinnerRelay, "", false)
	if first == "" {
		t.Fatal("no reservation")
	}
	// Go's own dial within the reservation does not ask a second time.
	c.Observe(phone, n, "https://relay.example", 0)
	c.wait()
	if asks != 0 {
		t.Fatalf("Go asked %d times while the shared reservation held the node", asks)
	}
	// The first holder stalls past its hold and the gap; a second reservation is taken and answered.
	now = now.Add(directRefreshGap + askHoldFor)
	tok2 := c.DialToken(n.nodeID)
	second := c.ObserveShared(tok2, n.nodeID, pub, "", SharedWinnerRelay, "", false)
	if second == "" || second == first {
		t.Fatalf("second reservation %q (first %q)", second, first)
	}
	c.CompleteShared(second, tok2, n.nodeID, pub, "", true, "10.0.0.8:47021", "")
	c.CompleteShared(first, tok, n.nodeID, pub, "", true, "10.0.0.7:47021", "")
	if got := sharedHintsOf(t, c, n.nodeID, pub).Direct; len(got) != 1 || got[0] != "10.0.0.8:47021" {
		t.Fatalf("the expired reservation overwrote the newer answer: %v", got)
	}
	// Go's own answer under a reservation that is no longer active is dropped as well.
	if change := c.storeAnswer(c.Epoch(), 999, 0, n, pub, "", []string{"ws://10.0.0.6:47021"}, nil, nil); change != 0 {
		t.Fatal("Go stored an answer without the active reservation")
	}
}

// The snapshot carries bare ws candidates only, for the stored key only; a direct win with a fresh entry reserves
// nothing; a relay win drops raced candidates only from an entry stored before the dial began.
func TestSharedHintsAndRaceResultsFollowTheCacheRules(t *testing.T) {
	now := time.Now()
	c := NewDirectAddrCache("")
	c.now = func() time.Time { return now }
	n, pub := cacheNode(t)
	other, otherPub := cacheNode(t)
	c.mu.Lock()
	c.entries[n.nodeID] = directEntry{Node: n.nodeID, Key: pub, Addrs: []string{"ws://10.0.0.7:47021", "wss://10.0.0.8:47021", "ws://[fd7a:115c:a1e0::1]:47021"},
		Relays: []string{"https://relay.example"}, At: now.UnixMilli(), RelaysAt: now.UnixMilli()}
	c.mu.Unlock()
	h := sharedHintsOf(t, c, n.nodeID, pub)
	if len(h.Direct) != 2 || h.Direct[0] != "10.0.0.7:47021" || h.Direct[1] != "[fd7a:115c:a1e0::1]:47021" {
		t.Fatalf("Direct = %v, want the two ws candidates bare", h.Direct)
	}
	if len(sharedHintsOf(t, c, n.nodeID, otherPub).Direct) != 0 || len(sharedHintsOf(t, c, other.nodeID, pub).Direct) != 0 {
		t.Fatal("hints crossed to another key or node")
	}

	if c.ObserveShared(c.DialToken(n.nodeID), n.nodeID, pub, "", SharedWinnerDirect, "", false) != "" {
		t.Fatal("a direct win with a fresh entry reserved an ask")
	}
	// A dial that began before the entry was stored lost to a relay: the newer entry stays.
	early := c.DialToken(n.nodeID)
	now = now.Add(time.Second)
	c.mu.Lock()
	e := c.entries[n.nodeID]
	e.At = now.UnixMilli()
	c.entries[n.nodeID] = e
	c.mu.Unlock()
	c.ObserveShared(early, n.nodeID, pub, "", SharedWinnerRelay, "10.0.0.7:47021", false)
	if len(sharedHintsOf(t, c, n.nodeID, pub).Direct) != 2 {
		t.Fatal("a race older than the entry dropped it")
	}
	// A dial that began after it, raced in bare form, drops the candidates and keeps the relays.
	now = now.Add(directRefreshGap)
	c.ObserveShared(c.DialToken(n.nodeID), n.nodeID, pub, "", SharedWinnerRelay, "10.0.0.7:47021", false)
	h = sharedHintsOf(t, c, n.nodeID, pub)
	if len(h.Direct) != 0 || len(h.Relays) != 1 {
		t.Fatalf("after the lost race: %+v, want no candidates and the relay kept", h)
	}
	// After 24 h a direct win asks again.
	now = now.Add(directRefreshAge)
	c.mu.Lock()
	e = c.entries[n.nodeID]
	e.Addrs = []string{"ws://10.0.0.7:47021"}
	c.entries[n.nodeID] = e
	c.mu.Unlock()
	if c.ObserveShared(c.DialToken(n.nodeID), n.nodeID, pub, "", SharedWinnerDirect, "", false) == "" {
		t.Fatal("a direct win with a day-old entry did not ask")
	}
}

// Go's own dials get the same refusal fence: the node's 4401 from a dial that began before an unpair and re-pair
// leaves what the new pairing learned; a current one still forgets.
func TestGosOwnLateRefusalLeavesARePairedNodesHints(t *testing.T) {
	c := NewDirectAddrCache("")
	phone, _ := NewIdentity()
	n, pub := cacheNode(t)
	unlisted := &relayOpenError{code: CloseCodeNotAdmitted, sentinel: ErrNotListed, also: ErrNotAdmitted, message: "unlisted"}
	old := c.DialToken(n.nodeID)
	oldEpoch := c.Epoch()
	c.Forget(n.nodeID)
	learnShared(t, c, n.nodeID, pub, "10.0.0.7:47021")
	c.ObserveDialResultFenced(oldEpoch, old, phone, n, "", unlisted)
	if c.Hints(n.nodeID, pub) == "" {
		t.Fatal("a refusal from before the re-pair forgot the new pairing's hints")
	}
	c.ObserveDialResultFenced(c.Epoch(), c.DialToken(n.nodeID), phone, n, "", unlisted)
	if c.Hints(n.nodeID, pub) != "" {
		t.Fatal("a current refusal kept the hints")
	}
}

// Tokens and reservations belong to the cache instance that issued them: when the bridge replaces its memory-only cache
// with the file-backed one, an answer reserved on the old one cannot take the new one's reservation, even with the same
// sequence number.
func TestTokensAndReservationsDoNotCrossCacheInstances(t *testing.T) {
	old, fresh := NewDirectAddrCache(""), NewDirectAddrCache("")
	n, pub := cacheNode(t)
	oldTok := old.DialToken(n.nodeID)
	oldRes := old.ObserveShared(oldTok, n.nodeID, pub, "", SharedWinnerRelay, "", false)
	tok := fresh.DialToken(n.nodeID)
	res := fresh.ObserveShared(tok, n.nodeID, pub, "", SharedWinnerRelay, "", false)
	if oldRes == "" || res == "" || oldRes == res {
		t.Fatalf("reservations %q and %q must both exist and differ", oldRes, res)
	}
	if fresh.ObserveShared(oldTok, n.nodeID, pub, "", SharedWinnerRelay, "", false) != "" {
		t.Fatal("another instance's token was current")
	}
	fresh.CompleteShared(oldRes, tok, n.nodeID, pub, "", true, "10.0.0.7:47021", "")
	if fresh.Hints(n.nodeID, pub) != "" {
		t.Fatal("another instance's reservation published")
	}
	fresh.CompleteShared(res, tok, n.nodeID, pub, "", true, "10.0.0.8:47021", "")
	if fresh.Hints(n.nodeID, pub) != "ws://10.0.0.8:47021" {
		t.Fatal("the instance's own reservation did not publish")
	}
}

// A refusal forgets only what the refusing phone key learned: a retired account key's late refusal leaves what the
// machine's own key learned; the same key's refusal, or one for an entry that does not say (older files), forgets.
func TestARefusalForgetsOnlyWhatThatPhoneKeyLearned(t *testing.T) {
	now := time.Now()
	c := NewDirectAddrCache(filepath.Join(t.TempDir(), "direct.json"))
	c.now = func() time.Time { return now }
	n, pub := cacheNode(t)
	own, _ := NewIdentity()
	retired, _ := NewIdentity()
	tok := c.DialToken(n.nodeID)
	res := c.ObserveShared(tok, n.nodeID, pub, own.NoisePub(), SharedWinnerRelay, "", false)
	c.CompleteShared(res, tok, n.nodeID, pub, own.NoisePub(), true, "10.0.0.7:47021", "")
	c.wait()
	if reloaded := NewDirectAddrCache(c.path); reloaded.entries[n.nodeID].Phone != own.NoisePub() {
		t.Fatal("the learning phone key was not kept in the file")
	}
	c.ObserveShared(c.DialToken(n.nodeID), n.nodeID, pub, retired.NoisePub(), "", "", true)
	if c.Hints(n.nodeID, pub) == "" {
		t.Fatal("a retired key's refusal forgot what the own key learned")
	}
	unlisted := &relayOpenError{code: CloseCodeNotAdmitted, sentinel: ErrNotListed, also: ErrNotAdmitted, message: "unlisted"}
	c.ObserveDialResultFenced(c.Epoch(), c.DialToken(n.nodeID), retired, n, "", unlisted)
	if c.Hints(n.nodeID, pub) == "" {
		t.Fatal("Go's own dial with a retired key forgot what the own key learned")
	}
	c.ObserveShared(c.DialToken(n.nodeID), n.nodeID, pub, own.NoisePub(), "", "", true)
	if c.Hints(n.nodeID, pub) != "" {
		t.Fatal("the own key's refusal kept the entry")
	}
}

// The sign-out forget run late, after the node was paired again and learned anew, leaves what was learned after it was
// asked for; on time it forgets, and either way dials begun before it change nothing.
func TestForgetStoredBeforeLeavesWhatALaterPairingLearned(t *testing.T) {
	now := time.Now()
	c := NewDirectAddrCache("")
	c.now = func() time.Time { return now }
	n, pub := cacheNode(t)
	learnShared(t, c, n.nodeID, pub, "10.0.0.7:47021")
	asked := now.UnixMilli()
	before := c.DialToken(n.nodeID)
	now = now.Add(time.Second + directRefreshGap)
	learnShared(t, c, n.nodeID, pub, "10.0.0.8:47021") // the new pairing learns
	c.ForgetStoredBefore(n.nodeID, asked)              // the forget arrives late
	if c.Hints(n.nodeID, pub) != "ws://10.0.0.8:47021" {
		t.Fatal("a late sign-out forget erased the new pairing's hints")
	}
	if c.ObserveShared(before, n.nodeID, pub, "", SharedWinnerRelay, "", false) != "" {
		t.Fatal("a dial from before the forget was still current")
	}
	c.ForgetStoredBefore(n.nodeID, now.UnixMilli())
	if c.Hints(n.nodeID, pub) != "" {
		t.Fatal("an on-time forget kept the entry")
	}
}

// The sign-out forget's cutoff is taken before its native call runs; an account-era ask whose dial began before the
// cutoff but whose answer landed after it (during the record scan, or while the call waited) is forgotten too.
func TestForgetStoredBeforeAlsoDropsALateAnswerToAnEarlierDial(t *testing.T) {
	now := time.Now()
	c := NewDirectAddrCache("")
	c.now = func() time.Time { return now }
	n, pub := cacheNode(t)
	tok := c.DialToken(n.nodeID) // the account-era dial begins
	res := c.ObserveShared(tok, n.nodeID, pub, "", SharedWinnerRelay, "", false)
	now = now.Add(time.Second)
	cutoff := now.UnixMilli() // sign-out's queued step takes its cutoff
	now = now.Add(time.Second)
	c.CompleteShared(res, tok, n.nodeID, pub, "", true, "10.0.0.7:47021", "") // the answer lands after it
	c.ForgetStoredBefore(n.nodeID, cutoff)
	if c.Hints(n.nodeID, pub) != "" {
		t.Fatal("an answer to a dial begun before the cutoff survived the sign-out forget")
	}
}

// A refusal of a retired phone key when the node has no entry changes nothing: it must not fence the refresh a new
// pairing (another phone key) has under way.
func TestARefusalWithNoEntryLeavesAnotherKeysRefresh(t *testing.T) {
	c := NewDirectAddrCache("")
	n, pub := cacheNode(t)
	own, _ := NewIdentity()
	retired, _ := NewIdentity()
	tok := c.DialToken(n.nodeID)
	res := c.ObserveShared(tok, n.nodeID, pub, own.NoisePub(), SharedWinnerRelay, "", false)
	c.ObserveShared(c.DialToken(n.nodeID), n.nodeID, pub, retired.NoisePub(), "", "", true)
	c.CompleteShared(res, tok, n.nodeID, pub, own.NoisePub(), true, "10.0.0.7:47021", "")
	if c.Hints(n.nodeID, pub) != "ws://10.0.0.7:47021" {
		t.Fatal("a retired key's refusal with no entry cancelled the new pairing's refresh")
	}
}

func TestRelayEmptyAnswerCooldown(t *testing.T) {
	now := time.Now()
	c := NewDirectAddrCache("")
	c.now = func() time.Time { return now }
	n, pub := cacheNode(t)
	phone, err := NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	asks := 0
	c.fetch = func(*Identity, *Node, int) ([]string, error) { asks++; return nil, nil }
	observe := func() {
		c.Observe(phone, n, "https://relay.example", 0)
		c.wait()
	}
	shared := func() string {
		return c.ObserveShared(c.DialToken(n.nodeID), n.nodeID, pub, phone.NoisePub(), SharedWinnerRelay, "", false)
	}
	observe()
	now = now.Add(directRefreshGap)
	observe()
	if asks != 1 || shared() != "" {
		t.Fatal("empty answer did not suppress relay refreshes")
	}
	now = now.Add(directEmptyCooldown - directRefreshGap)
	res := shared()
	if res == "" {
		t.Fatal("cooldown did not expire")
	}
	c.CompleteShared(res, c.DialToken(n.nodeID), n.nodeID, pub, phone.NoisePub(), true, "", "")
	now = now.Add(directRefreshGap)
	observe()
	if asks != 1 {
		t.Fatal("Go repeated the shared empty answer")
	}
	c.Clear()
	observe()
	if asks != 2 {
		t.Fatal("clear retained the negative hint")
	}
	now = now.Add(directRefreshGap)
	c.Forget(n.nodeID)
	if shared() == "" {
		t.Fatal("forget retained the negative hint")
	}
}

func TestRelayEmptyAnswerBoundToPairing(t *testing.T) {
	now := time.Now()
	c := NewDirectAddrCache("")
	c.now = func() time.Time { return now }
	n, pub := cacheNode(t)
	learnShared(t, c, n.nodeID, pub, "")
	now = now.Add(directRefreshGap)
	phone, err := NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	tok := c.DialToken(n.nodeID)
	res := c.ObserveShared(tok, n.nodeID, pub, phone.NoisePub(), SharedWinnerRelay, "", false)
	if res == "" {
		t.Fatal("old phone suppressed new pairing")
	}
	c.CompleteShared(res, tok, n.nodeID, pub, phone.NoisePub(), false, "", "")
	now = now.Add(directRefreshGap)
	if c.ObserveShared(tok, n.nodeID, pub, phone.NoisePub(), SharedWinnerRelay, "", false) == "" {
		t.Fatal("failed refresh started empty cooldown")
	}
}
