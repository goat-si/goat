package relayserver

import (
	"fmt"
	"strings"
	"sync"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/wire"
)

const (
	acctKeyPrefix = "acct:"
	nodeKeyPrefix = "node:"
)

func accountBillingKey(accountID string) string { return acctKeyPrefix + accountID }
func nodeBillingKey(nodeID string) string       { return nodeKeyPrefix + nodeID }

func stripBillingPrefix(key string) string {
	if s, ok := strings.CutPrefix(key, acctKeyPrefix); ok {
		return s
	}
	if s, ok := strings.CutPrefix(key, nodeKeyPrefix); ok {
		return s
	}
	return key
}

// Relay metering (contract "Relay metering", v1.4). A client declares its session's channel when
// it dials (wire.ChannelParam): control sessions (mesh sync, joins, account sessions, the goat2 service
// stream) are never metered and draw on a free allowance per account; every other session
// (terminal, files, tcp) is metered. An account may move Meter.Cap metered bytes per UTC calendar
// month; past it the relay ends the account's metered sessions with wire.CodeOverCap and refuses
// new ones, and its control sessions keep working. Until account rooms exist, a session is charged
// to the node it reaches: each node id is its own account.
const (
	// DefaultControlRate (bytes per second) and DefaultControlBurst are an account's free control
	// allowance: a bucket of DefaultControlBurst bytes that refills at DefaultControlRate.
	DefaultControlRate  = 8 << 10
	DefaultControlBurst = 32 << 20
	// MaxAccounts bounds the accounts the relay keeps; one past it gets no metered session (4429).
	MaxAccounts = 1 << 20
	// PruneEvery is how often a full account map is scanned for idle accounts: a full map then
	// costs each new room one map lookup, never a scan under the relay's lock.
	PruneEvery = time.Minute
)

// Meter turns metering on; the zero value meters nothing. Set it before the relay serves.
type Meter struct {
	// Cap is the metered payload bytes one account may move in a UTC calendar month, both ways
	// together; 0 turns metering off.
	Cap uint64
	// ControlRate (bytes per second) and ControlBurst size each account's free control allowance
	// (0 means the default). Control bytes past it count as metered.
	ControlRate  float64
	ControlBurst float64
}

// Usage is what an account moved in the current month and day.
type Usage struct {
	// Month is the UTC month counted ("2026-11"); Used the metered bytes in it.
	Month string
	Used  uint64
	// ToNode and FromNode are today's (UTC) metered bytes toward and from the node; ControlFree
	// today's control bytes the allowance covered and ControlOver today's control bytes past it
	// (counted as metered, in Used, ToNode and FromNode too).
	ToNode, FromNode, ControlFree, ControlOver uint64
}

// account is one account's counts. rooms and roomSet are guarded by Server.meterMu, the rest by mu (a leaf).
type account struct {
	rooms   int
	roomSet map[*room]struct{}

	mu    sync.Mutex
	month int // UTC year*12 + month - 1
	day   int64
	usage Usage
	// tokens is the control allowance left, as of refilled.
	tokens   float64
	refilled time.Time
	// Optional per-account entitlement overrides (0 falls back to Server.Meter; unmetered bypasses Cap).
	cap          uint64
	unmetered    bool
	controlRate  float64
	controlBurst float64
}

func (a *account) effectiveMeterLocked(base Meter) Meter {
	m := base
	if a.unmetered {
		m.Cap = 0
		if a.controlRate > 0 {
			m.ControlRate = a.controlRate
		}
		if a.controlBurst > 0 {
			m.ControlBurst = a.controlBurst
		}
		return m
	}
	if a.cap > 0 {
		m.Cap = a.cap
	}
	if a.controlRate > 0 {
		m.ControlRate = a.controlRate
	}
	if a.controlBurst > 0 {
		m.ControlBurst = a.controlBurst
	}
	return m
}

func (a *account) hasCap(base Meter) bool {
	a.mu.Lock()
	defer a.mu.Unlock()
	return a.effectiveMeterLocked(base).Cap > 0
}

func (a *account) applyEntitlement(ent *Entitlement, now time.Time, base Meter) {
	if ent == nil {
		return
	}
	a.mu.Lock()
	defer a.mu.Unlock()
	a.cap = ent.CapBytes
	a.unmetered = ent.IsUnmetered()
	a.controlRate = ent.ControlRate
	a.controlBurst = ent.ControlBurst
	if !a.refilled.IsZero() {
		_, burst := a.refillLocked(now, a.effectiveMeterLocked(base))
		if a.tokens > burst {
			a.tokens = burst
		}
	}
}

func (s *Server) metering() bool { return s.Meter.Cap > 0 }

// accountLocked is accountID's account, held once more by rm, or nil when the relay keeps
// MaxAccounts already and none of them is idle from an earlier month. s.mu held.
func (s *Server) accountLocked(accountID string, rm *room) *account {
	s.meterMu.Lock()
	defer s.meterMu.Unlock()
	a := s.accounts[accountID]
	if a == nil {
		max := MaxAccounts
		if s.maxAccounts > 0 {
			max = s.maxAccounts
		}
		if now := s.traffic.clock(); len(s.accounts) >= max && (s.pruned.IsZero() || now.Sub(s.pruned) >= PruneEvery) {
			s.pruned = now
			s.prunes++
			s.pruneAccountsLocked()
		}
		if len(s.accounts) >= max {
			return nil
		}
		if s.accounts == nil {
			s.accounts = map[string]*account{}
		}
		a = &account{month: -1}
		s.accounts[accountID] = a
	}
	a.rooms++
	if rm != nil {
		if a.roomSet == nil {
			a.roomSet = map[*room]struct{}{}
		}
		a.roomSet[rm] = struct{}{}
	}
	return a
}

// bindRoomAccountLocked rebinds rm to the authenticated entitlement's canonical accountId
// ("acct:<accountId>"), or back to the node's fallback key ("node:<nodeId>") on anonymous reconnect.
// Caller holds rm.mu and s.mu.
func (s *Server) bindRoomAccountLocked(rm *room, ent *Entitlement) {
	oldID, oldAcct := rm.accountID, rm.acct
	if ent == nil {
		newID := nodeBillingKey(rm.nodeID)
		rm.accountID = newID
		if oldAcct != nil && oldID != newID {
			s.dropAccountLocked(oldID, rm, oldAcct)
			if s.metering() {
				rm.acct = s.accountLocked(newID, rm)
			} else {
				rm.acct = nil
			}
		} else if oldAcct != nil && !s.metering() {
			s.dropAccountLocked(oldID, rm, oldAcct)
			rm.acct = nil
		} else if oldAcct == nil && s.metering() {
			rm.acct = s.accountLocked(newID, rm)
		}
		return
	}
	newID := accountBillingKey(ent.AccountID)
	rm.accountID = newID
	if !s.metering() && ent.CapBytes == 0 {
		if oldAcct != nil {
			s.dropAccountLocked(oldID, rm, oldAcct)
			rm.acct = nil
		}
		return
	}
	if oldAcct != nil && oldID == newID {
		oldAcct.applyEntitlement(ent, s.traffic.clock(), s.Meter)
		return
	}
	if oldAcct != nil {
		s.dropAccountLocked(oldID, rm, oldAcct)
	}
	newAcct := s.accountLocked(newID, rm)
	if newAcct != nil {
		newAcct.applyEntitlement(ent, s.traffic.clock(), s.Meter)
	}
	rm.acct = newAcct
}

// pruneAccountsLocked forgets accounts no room holds whose counts are from an earlier month, or
// that metered nothing this month and whose control allowance has refilled.
func (s *Server) pruneAccountsLocked() {
	now := s.traffic.clock()
	for id, a := range s.accounts {
		if a.rooms == 0 && a.idle(now, s.Meter) {
			delete(s.accounts, id)
		}
	}
}

// dropAccountLocked lets go of a room's account; an idle one is forgotten once no room holds it,
// so a reconnect never resets metered bytes or the control allowance. s.mu held.
func (s *Server) dropAccountLocked(accountID string, rm *room, a *account) {
	if a == nil {
		return
	}
	s.meterMu.Lock()
	defer s.meterMu.Unlock()
	if rm != nil && a.roomSet != nil {
		delete(a.roomSet, rm)
	}
	if a.rooms--; a.rooms > 0 {
		return
	}
	if a.idle(s.traffic.clock(), s.Meter) && s.accounts[accountID] == a {
		delete(s.accounts, accountID)
	}
}

// overCapSiblings ends metered sessions on all other rooms sharing acct inline without spawning a
// goroutine per event. Caller MUST NOT hold any room.mu.
func (s *Server) overCapSiblings(a *account, exclude *room) {
	if a == nil {
		return
	}
	s.meterMu.Lock()
	var others []*room
	for o := range a.roomSet {
		if o != exclude {
			others = append(others, o)
		}
	}
	s.meterMu.Unlock()
	for _, o := range others {
		o.mu.Lock()
		o.overCap()
		o.mu.Unlock()
	}
}

// controlOverLine is logged once per control session that runs past its account's allowance.
type controlOverLine struct {
	Event string `json:"event"`
	Node  string `json:"node"`
	At    string `json:"at"`
}

// controlOver counts a control session that ran past its account's allowance (bytes a dialer may
// have declared control wrongly) and, for a listed node, queues a line under the session-line
// limit. It may run under a room's lock: it takes only traffic.mu.
func (t *traffic) controlOver(nodeID string, listed bool, at time.Time) {
	t.mu.Lock()
	defer t.mu.Unlock()
	t.sinceLocked(at)
	t.relay.controlOver++
	t.changed = true
	if !listed {
		return
	}
	if !t.takeTokenLocked(at) {
		t.relay.linesDropped++
		return
	}
	t.emitLocked(controlOverLine{Event: "control-over", Node: prefix(nodeID), At: stamp(at)})
}

// idle reports whether forgetting the account loses nothing: it metered nothing this month and
// its control allowance is full again.
func (a *account) idle(now time.Time, m Meter) bool {
	a.mu.Lock()
	defer a.mu.Unlock()
	a.rollLocked(now)
	eff := a.effectiveMeterLocked(m)
	_, burst := a.refillLocked(now, eff)
	return a.usage.Used == 0 && a.tokens >= burst
}

// Usage is account's counts now (accepts exact namespaced key "acct:<id>"/"node:<id>",
// canonical accountId, or nodeId).
func (s *Server) Usage(account string) (Usage, bool) {
	s.meterMu.Lock()
	a := s.accounts[account]
	if a == nil {
		a = s.accounts[accountBillingKey(account)]
	}
	if a == nil {
		a = s.accounts[nodeBillingKey(account)]
	}
	s.meterMu.Unlock()
	if a == nil {
		return Usage{}, false
	}
	a.mu.Lock()
	defer a.mu.Unlock()
	a.rollLocked(s.traffic.clock())
	return a.usage, true
}

func monthOf(t time.Time) int {
	t = t.UTC()
	return t.Year()*12 + int(t.Month()) - 1
}

// rollLocked starts a new month's or day's counts when now has passed into one. It only rolls
// forward: a clock set back keeps the counts it has (it never resets the cap).
func (a *account) rollLocked(now time.Time) {
	now = now.UTC()
	if m := monthOf(now); m > a.month {
		a.month = m
		a.usage.Month = fmt.Sprintf("%04d-%02d", now.Year(), int(now.Month()))
		a.usage.Used = 0
	}
	if d := now.Unix() / 86400; d > a.day {
		a.day = d
		a.usage.ToNode, a.usage.FromNode, a.usage.ControlFree, a.usage.ControlOver = 0, 0, 0, 0
	}
}

// refillLocked brings the control allowance up to now and returns the rate and burst in force.
// Out-of-order clock readings never refill the same seconds twice.
func (a *account) refillLocked(now time.Time, m Meter) (rate, burst float64) {
	rate, burst = m.ControlRate, m.ControlBurst
	if rate <= 0 {
		rate = DefaultControlRate
	}
	if burst <= 0 {
		burst = DefaultControlBurst
	}
	if a.refilled.IsZero() {
		a.tokens, a.refilled = burst, now
	} else if d := now.Sub(a.refilled); d > 0 {
		a.tokens, a.refilled = min(burst, a.tokens+d.Seconds()*rate), now
	}
	return rate, burst
}

// splitLocked is how much of n the control allowance covers (none for a metered session) and how
// much is metered.
func (a *account) splitLocked(now time.Time, n uint64, control bool, m Meter) (free, metered uint64) {
	if control {
		a.refillLocked(now, m)
		free = min(n, uint64(a.tokens))
	}
	return free, n - free
}

// over reports whether the account has no metered bytes left this month.
func (a *account) over(now time.Time, m Meter) bool {
	a.mu.Lock()
	defer a.mu.Unlock()
	a.rollLocked(now)
	eff := a.effectiveMeterLocked(m)
	return eff.Cap > 0 && a.usage.Used >= eff.Cap
}

// fits reports whether n payload bytes of a session may go: control bytes the allowance covers
// always may, metered ones only while the month's cap is not reached.
func (a *account) fits(now time.Time, n uint64, control bool, m Meter) bool {
	a.mu.Lock()
	defer a.mu.Unlock()
	a.rollLocked(now)
	eff := a.effectiveMeterLocked(m)
	if eff.Cap == 0 {
		return true
	}
	_, metered := a.splitLocked(now, n, control, eff)
	return metered == 0 || a.usage.Used < eff.Cap
}

// charge counts n payload bytes the relay queued for a session; control bytes come from the
// allowance first. reached reports that the cap is reached once they are counted (the message
// that reaches it still went, so the cap is passed by at most one message per room); over, that
// control bytes ran past the allowance.
func (a *account) charge(now time.Time, n uint64, control, toNode bool, m Meter) (reached, over bool) {
	a.mu.Lock()
	defer a.mu.Unlock()
	a.rollLocked(now)
	eff := a.effectiveMeterLocked(m)
	if eff.Cap == 0 {
		return false, false
	}
	free, metered := a.splitLocked(now, n, control, eff)
	a.tokens -= float64(free)
	a.usage.ControlFree += free
	a.usage.Used += metered
	if toNode {
		a.usage.ToNode += metered
	} else {
		a.usage.FromNode += metered
	}
	if control {
		a.usage.ControlOver += metered
	}
	return metered > 0 && a.usage.Used >= eff.Cap, control && metered > 0
}

// admit reports whether a new session may open in this room: a control one always, a metered one
// while the account is under its cap. A room that got no account (the relay kept MaxAccounts
// then) asks again. rm.mu held.
func (rm *room) admit(control bool) (bool, uint16) {
	s := rm.srv
	if !s.metering() && (rm.acct == nil || !rm.acct.hasCap(s.Meter)) {
		return true, 0
	}
	if rm.acct == nil {
		// Set under s.mu as well: release reads it there.
		s.mu.Lock()
		acctID := rm.accountID
		if acctID == "" {
			acctID = nodeBillingKey(rm.nodeID)
		}
		rm.acct = s.accountLocked(acctID, rm)
		s.mu.Unlock()
	}
	if control {
		return true, 0
	}
	if rm.acct == nil {
		return false, wire.CodeCaps
	}
	if rm.acct.over(s.traffic.clock(), s.Meter) {
		return false, wire.CodeOverCap
	}
	return true, 0
}

// mayForward reports whether c may forward n payload bytes. Past the cap c ends
// wire.CodeOverCap, and so does every other metered session in the room and on sibling rooms
// sharing the same accountId. rm.mu held.
func (rm *room) mayForward(c *sock, n int) bool {
	s := rm.srv
	if rm.acct == nil || n == 0 {
		// No account: metering is off, or the relay had no room for one and admits only control.
		return true
	}
	if rm.acct.fits(s.traffic.clock(), uint64(n), c.control, s.Meter) {
		return true
	}
	rm.endSession(c, wire.CodeOverCap)
	rm.overCap()
	rm.pendingOverCap = rm.acct
	return false
}

// chargeForwarded counts n payload bytes the relay is about to queue for c (toward the node when
// toNode) and marks the meter dirty / logs the first control-over event. It runs strictly before
// outq.push wakes the writer goroutine so any peer that observes the delivered message already has
// a happens-before edge with the updated usage, tokens, and dirty mark. When it returns true, the
// caller MUST invoke finishOverCap after outq.push so the message that reached the cap is still
// queued ahead of CLOSE 4430. rm.mu held.
func (rm *room) chargeForwarded(c *sock, n int, toNode bool) (reached bool) {
	s := rm.srv
	if rm.acct == nil || n == 0 {
		return false
	}
	now := s.traffic.clock()
	reached, over := rm.acct.charge(now, uint64(n), c.control, toNode, s.Meter)
	// Load first: a store on every message would bounce the flag's cache line between all cores.
	if !s.meterDirty.Load() {
		s.meterDirty.Store(true)
	}
	if over && !c.controlOver {
		c.controlOver = true
		s.traffic.controlOver(rm.nodeID, s.TrafficNodes[rm.nodeID], now)
	}
	return reached
}

// finishOverCap ends every metered session in the room (and schedules sibling rooms sharing the
// accountId) after the message that reached the cap has been queued. rm.mu held.
func (rm *room) finishOverCap() {
	rm.overCap()
	rm.pendingOverCap = rm.acct
}

// overCap ends every metered session in the room wire.CodeOverCap, after what they have queued.
// rm.mu held.
func (rm *room) overCap() {
	for _, o := range rm.meteredClients {
		rm.endSession(o, wire.CodeOverCap)
	}
}
