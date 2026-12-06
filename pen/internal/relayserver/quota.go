package relayserver

import (
	"sync"
	"time"
)

// Quota configures post-auth per-account / per-node rate and byte token buckets.
// The zero value disables quota enforcement; individual dimensions with rate <= 0 are disabled.
// Set it on Server before serving.
type Quota struct {
	// BytesPerSec and BurstBytes cap sustained and burst post-auth payload bytes per account.
	BytesPerSec float64
	BurstBytes  float64
	// FramesPerSec and BurstFrames cap sustained and burst post-auth frames per account.
	FramesPerSec float64
	BurstFrames  float64
	// SessionsPerSec and BurstSessions cap sustained and burst post-auth session admissions per account.
	SessionsPerSec float64
	BurstSessions  float64
	// AccountOf maps a nodeID to its quota account key. When nil, the room's bound billing account
	// (entitlement accountId when authenticated with an entitlement, else nodeID) is used.
	AccountOf func(nodeID string) string
}

// DefaultQuota returns opt-in post-auth quotas sized for multi-tenant relays.
func DefaultQuota() Quota {
	return Quota{
		BytesPerSec:    16 << 20, // 16 MiB/s sustained
		BurstBytes:     64 << 20, // 64 MiB burst
		FramesPerSec:   4096,     // 4,096 frames/s sustained
		BurstFrames:    8192,     // 8,192 frames burst
		SessionsPerSec: 32,       // 32 sessions/s sustained
		BurstSessions:  128,      // 128 sessions burst
	}
}

// QuotaStats reports read-only post-auth quota rejection counters for one account.
type QuotaStats struct {
	ByteRejects    uint64
	FrameRejects   uint64
	SessionRejects uint64
}

// Total returns the sum of all rejection counters.
func (q QuotaStats) Total() uint64 {
	return q.ByteRejects + q.FrameRejects + q.SessionRejects
}

type tokenBucket struct {
	tokens   float64
	refilled time.Time
}

func (b *tokenBucket) refill(now time.Time, rate, burst float64) {
	if b.refilled.IsZero() {
		b.tokens, b.refilled = burst, now
		return
	}
	if d := now.Sub(b.refilled); d > 0 {
		b.tokens = min(burst, b.tokens+d.Seconds()*rate)
		b.refilled = now
	}
}

func (b *tokenBucket) full(now time.Time, rate, burst float64) bool {
	if rate <= 0 {
		return true
	}
	b.refill(now, rate, burst)
	return b.tokens >= burst
}

// quotaAccount holds monotonic post-auth token buckets for one account key.
// refs is guarded by Server.quotaMu; bucket state and stats are guarded by mu (a leaf lock).
type quotaAccount struct {
	key  string
	refs int

	mu          sync.Mutex
	bytes       tokenBucket
	frames      tokenBucket
	sessions    tokenBucket
	stats       QuotaStats
	bytesPerSec float64
	burstBytes  float64
}

func (a *quotaAccount) effectiveQuotaLocked(base Quota) Quota {
	q := base
	if a.bytesPerSec > 0 {
		if q.BytesPerSec <= 0 || a.bytesPerSec < q.BytesPerSec {
			q.BytesPerSec = a.bytesPerSec
			q.BurstBytes = a.burstBytes
		}
	}
	return q
}

func (a *quotaAccount) applyEntitlement(ent *Entitlement, now time.Time, base Quota) {
	a.mu.Lock()
	defer a.mu.Unlock()
	if ent == nil {
		a.bytesPerSec = 0
		a.burstBytes = 0
		return
	}
	rate := ent.EffectiveRateBytesPerSec()
	if rate <= 0 {
		a.bytesPerSec = 0
		a.burstBytes = 0
		return
	}
	a.bytesPerSec = rate
	a.burstBytes = max(2*rate, 1)
	if !a.bytes.refilled.IsZero() {
		q := a.effectiveQuotaLocked(base)
		burst := effectiveBurst(q.BytesPerSec, q.BurstBytes, 1)
		a.bytes.refill(now, q.BytesPerSec, burst)
		if a.bytes.tokens > burst {
			a.bytes.tokens = burst
		}
	}
}

func (s *Server) quotaEnabled() bool {
	q := s.Quota
	return q.BytesPerSec > 0 || q.FramesPerSec > 0 || q.SessionsPerSec > 0
}

func (s *Server) quotaAccountKey(nodeID string) string {
	if s.Quota.AccountOf != nil {
		if key := s.Quota.AccountOf(nodeID); key != "" {
			return key
		}
	}
	return nodeBillingKey(nodeID)
}

// quotaKeyForRoomLocked returns rm's quota bucket key. s.mu held.
func (s *Server) quotaKeyForRoomLocked(rm *room) string {
	if s.Quota.AccountOf != nil {
		if key := s.Quota.AccountOf(rm.nodeID); key != "" {
			return key
		}
	}
	if rm.accountID != "" {
		return rm.accountID
	}
	return nodeBillingKey(rm.nodeID)
}

func effectiveBurst(rate, burst, floor float64) float64 {
	if burst > 0 {
		return burst
	}
	return max(rate, floor)
}

func (a *quotaAccount) idle(now time.Time, base Quota) bool {
	a.mu.Lock()
	defer a.mu.Unlock()
	q := a.effectiveQuotaLocked(base)
	if !a.bytes.full(now, q.BytesPerSec, effectiveBurst(q.BytesPerSec, q.BurstBytes, 1)) {
		return false
	}
	if !a.frames.full(now, q.FramesPerSec, effectiveBurst(q.FramesPerSec, q.BurstFrames, 1)) {
		return false
	}
	if !a.sessions.full(now, q.SessionsPerSec, effectiveBurst(q.SessionsPerSec, q.BurstSessions, 1)) {
		return false
	}
	return true
}

func (a *quotaAccount) totalRejects() uint64 {
	a.mu.Lock()
	defer a.mu.Unlock()
	return a.stats.Total()
}

func (a *quotaAccount) allowSession(now time.Time, base Quota) bool {
	a.mu.Lock()
	defer a.mu.Unlock()
	q := a.effectiveQuotaLocked(base)
	if q.SessionsPerSec <= 0 {
		return true
	}
	burst := effectiveBurst(q.SessionsPerSec, q.BurstSessions, 1)
	a.sessions.refill(now, q.SessionsPerSec, burst)
	if a.sessions.tokens < 1 {
		a.stats.SessionRejects++
		return false
	}
	a.sessions.tokens--
	return true
}

func (a *quotaAccount) allowFrame(now time.Time, payloadBytes int, base Quota) bool {
	a.mu.Lock()
	defer a.mu.Unlock()
	q := a.effectiveQuotaLocked(base)
	checkFrames := q.FramesPerSec > 0
	checkBytes := q.BytesPerSec > 0 && payloadBytes > 0
	if !checkFrames && !checkBytes {
		return true
	}
	if checkFrames {
		fBurst := effectiveBurst(q.FramesPerSec, q.BurstFrames, 1)
		a.frames.refill(now, q.FramesPerSec, fBurst)
		if a.frames.tokens < 1 {
			a.stats.FrameRejects++
			return false
		}
	}
	if checkBytes {
		bBurst := effectiveBurst(q.BytesPerSec, q.BurstBytes, 1)
		a.bytes.refill(now, q.BytesPerSec, bBurst)
		if a.bytes.tokens < float64(payloadBytes) {
			a.stats.ByteRejects++
			return false
		}
	}
	if checkFrames {
		a.frames.tokens--
	}
	if checkBytes {
		a.bytes.tokens -= float64(payloadBytes)
	}
	return true
}

// acquireQuotaLocked returns nodeID's quotaAccount with refs incremented. s.mu held.
func (s *Server) acquireQuotaLocked(nodeID string) *quotaAccount {
	return s.acquireQuotaKeyLocked(s.quotaAccountKey(nodeID))
}

// acquireQuotaKeyLocked returns key's quotaAccount with refs incremented. s.mu held.
func (s *Server) acquireQuotaKeyLocked(key string) *quotaAccount {
	s.quotaMu.Lock()
	defer s.quotaMu.Unlock()
	if a := s.quotaBuckets[key]; a != nil {
		a.refs++
		return a
	}
	maxAccts := MaxAccounts
	if s.maxAccounts > 0 {
		maxAccts = s.maxAccounts
	}
	now := s.traffic.clock()
	if len(s.quotaBuckets) >= maxAccts && (s.quotaPruned.IsZero() || now.Sub(s.quotaPruned) >= PruneEvery) {
		s.quotaPruned = now
		s.pruneQuotasLocked(now)
	}
	if s.quotaBuckets == nil {
		s.quotaBuckets = map[string]*quotaAccount{}
	}
	a := &quotaAccount{key: key, refs: 1}
	s.quotaBuckets[key] = a
	return a
}

// bindRoomQuotaLocked rebinds rm's quota bucket after rm.accountID changes (e.g. on entitlement
// authentication or anonymous fallback reconnect) and applies per-account JWT/tier rate shaping.
// Caller holds rm.mu and s.mu.
func (s *Server) bindRoomQuotaLocked(rm *room, ent *Entitlement) {
	entRate := ent.EffectiveRateBytesPerSec()
	if !s.quotaEnabled() && entRate <= 0 {
		if rm.quota != nil {
			s.releaseQuotaLocked(rm.quota)
			rm.quota = nil
		}
		return
	}
	newKey := s.quotaKeyForRoomLocked(rm)
	if rm.quota != nil && rm.quota.key == newKey {
		rm.quota.applyEntitlement(ent, s.traffic.clock(), s.Quota)
		return
	}
	if rm.quota != nil {
		s.releaseQuotaLocked(rm.quota)
	}
	rm.quota = s.acquireQuotaKeyLocked(newKey)
	rm.quota.applyEntitlement(ent, s.traffic.clock(), s.Quota)
}

func (s *Server) pruneQuotasLocked(now time.Time) {
	for k, a := range s.quotaBuckets {
		if a.refs == 0 && a.idle(now, s.Quota) {
			delete(s.quotaBuckets, k)
		}
	}
}

// releaseQuotaLocked decrements refs on a and prunes it immediately when idle with no recorded rejects.
// s.mu held.
func (s *Server) releaseQuotaLocked(a *quotaAccount) {
	if a == nil {
		return
	}
	s.quotaMu.Lock()
	defer s.quotaMu.Unlock()
	if a.refs--; a.refs > 0 {
		return
	}
	if a.totalRejects() == 0 && a.idle(s.traffic.clock(), s.Quota) && s.quotaBuckets[a.key] == a {
		delete(s.quotaBuckets, a.key)
	}
}

// PruneQuotas drops idle quota entries with no active rooms (useful for periodic maintenance and tests).
func (s *Server) PruneQuotas() {
	s.quotaMu.Lock()
	defer s.quotaMu.Unlock()
	s.pruneQuotasLocked(s.traffic.clock())
}

// QuotaAccounts returns the number of quota bucket entries currently tracked in memory.
func (s *Server) QuotaAccounts() int {
	s.quotaMu.Lock()
	defer s.quotaMu.Unlock()
	return len(s.quotaBuckets)
}

// QuotaStats returns the read-only quota rejection counters for account (accepts exact key,
// namespaced "acct:<id>"/"node:<id>", canonical accountId, or nodeId).
func (s *Server) QuotaStats(account string) QuotaStats {
	s.quotaMu.Lock()
	a := s.quotaBuckets[account]
	if a == nil {
		a = s.quotaBuckets[accountBillingKey(account)]
	}
	if a == nil {
		a = s.quotaBuckets[nodeBillingKey(account)]
	}
	s.quotaMu.Unlock()
	if a == nil {
		return QuotaStats{}
	}
	a.mu.Lock()
	defer a.mu.Unlock()
	return a.stats
}

// QuotaRejects returns the total post-auth quota rejections recorded for account.
func (s *Server) QuotaRejects(account string) uint64 {
	return s.QuotaStats(account).Total()
}

// quotaAcct returns the room's quotaAccount, attaching it lazily if Quota was enabled after room creation.
// rm.mu held.
func (rm *room) quotaAcct() *quotaAccount {
	if rm.quota != nil {
		return rm.quota
	}
	if !rm.srv.quotaEnabled() {
		return nil
	}
	rm.srv.mu.Lock()
	rm.quota = rm.srv.acquireQuotaKeyLocked(rm.srv.quotaKeyForRoomLocked(rm))
	rm.srv.mu.Unlock()
	return rm.quota
}

func (rm *room) allowQuotaSession() bool {
	qa := rm.quotaAcct()
	if qa == nil {
		return true
	}
	return qa.allowSession(rm.srv.traffic.clock(), rm.srv.Quota)
}

func (rm *room) allowQuotaFrame(payloadBytes int) bool {
	qa := rm.quotaAcct()
	if qa == nil {
		return true
	}
	return qa.allowFrame(rm.srv.traffic.clock(), payloadBytes, rm.srv.Quota)
}
