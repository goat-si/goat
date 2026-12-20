package pathrace

import (
	"container/list"
	"context"
	"sync"
	"sync/atomic"
	"time"
)

const (
	// DialMemoryTTL is how long a winning direct candidate/port is remembered for a
	// (peer_id, network_fingerprint) pair before expiring.
	DialMemoryTTL = 24 * time.Hour
	// DialMemoryMaxEntries strictly bounds the number of (peer_id, network_fingerprint)
	// entries retained by DialMemory (LRU eviction past the cap).
	DialMemoryMaxEntries = 1024
	// defaultDialMemoryHeadStart is how long non-remembered direct candidates wait for a
	// remembered direct winner before joining the race (woken at once if it fails).
	defaultDialMemoryHeadStart = 25 * time.Millisecond
)

var dialMemoryHeadStart atomic.Int64

func init() {
	dialMemoryHeadStart.Store(int64(defaultDialMemoryHeadStart))
}

// DialMemoryHeadStart is how long other direct candidates wait for a remembered direct winner.
func DialMemoryHeadStart() time.Duration { return time.Duration(dialMemoryHeadStart.Load()) }

// SetDialMemoryHeadStart changes DialMemoryHeadStart and returns the restore function (tests).
func SetDialMemoryHeadStart(d time.Duration) func() {
	old := dialMemoryHeadStart.Swap(int64(d))
	return func() { dialMemoryHeadStart.Store(old) }
}

type dialMemoryKey struct {
	peerID             string
	networkFingerprint string
}

type dialMemoryEntry struct {
	key        dialMemoryKey
	candidate  string
	recordedAt time.Time
}

// DialMemory is a bounded per-(peer_id, network_fingerprint) cache of the last known working
// direct candidate/port with a 24-hour TTL and LRU eviction.
type DialMemory struct {
	mu         sync.Mutex
	now        func() time.Time
	ttl        time.Duration
	maxEntries int
	entries    map[dialMemoryKey]*list.Element
	order      *list.List // front = LRU, back = MRU
}

// NewDialMemory constructs a DialMemory with default 24h TTL and DialMemoryMaxEntries cap.
// A nil now function defaults to time.Now.
func NewDialMemory(now func() time.Time) *DialMemory {
	return NewDialMemoryWithLimits(now, DialMemoryTTL, DialMemoryMaxEntries)
}

// NewDialMemoryWithLimits constructs a DialMemory with explicit TTL and entry cap.
func NewDialMemoryWithLimits(now func() time.Time, ttl time.Duration, maxEntries int) *DialMemory {
	if now == nil {
		now = time.Now
	}
	return &DialMemory{
		now:        now,
		ttl:        ttl,
		maxEntries: maxEntries,
		entries:    make(map[dialMemoryKey]*list.Element),
		order:      list.New(),
	}
}

func (m *DialMemory) isExpired(now, recordedAt time.Time) bool {
	if now.Before(recordedAt) {
		return true
	}
	return now.Sub(recordedAt) >= m.ttl
}

func (m *DialMemory) pruneExpiredLocked(now time.Time) {
	for el := m.order.Front(); el != nil; {
		next := el.Next()
		entry := el.Value.(*dialMemoryEntry)
		if m.isExpired(now, entry.recordedAt) {
			delete(m.entries, entry.key)
			m.order.Remove(el)
		}
		el = next
	}
}

// Record stores candidate as the winning direct endpoint for (peerID, networkFingerprint).
// Empty peerID or candidate is ignored. Existing keys update in place without evicting others.
func (m *DialMemory) Record(peerID, networkFingerprint, candidate string) {
	if m == nil || peerID == "" || candidate == "" || m.ttl <= 0 || m.maxEntries <= 0 {
		return
	}
	now := m.now()
	key := dialMemoryKey{peerID: peerID, networkFingerprint: networkFingerprint}
	m.mu.Lock()
	defer m.mu.Unlock()
	if el, ok := m.entries[key]; ok {
		entry := el.Value.(*dialMemoryEntry)
		entry.candidate = candidate
		entry.recordedAt = now
		m.order.MoveToBack(el)
		return
	}
	if len(m.entries) >= m.maxEntries {
		m.pruneExpiredLocked(now)
	}
	for len(m.entries) >= m.maxEntries {
		front := m.order.Front()
		if front == nil {
			break
		}
		evicted := front.Value.(*dialMemoryEntry)
		delete(m.entries, evicted.key)
		m.order.Remove(front)
	}
	el := m.order.PushBack(&dialMemoryEntry{
		key:        key,
		candidate:  candidate,
		recordedAt: now,
	})
	m.entries[key] = el
}

// Lookup returns the live remembered direct candidate for (peerID, networkFingerprint).
// Expired entries are lazily removed; live lookups promote LRU order without extending TTL.
func (m *DialMemory) Lookup(peerID, networkFingerprint string) (string, bool) {
	if m == nil || peerID == "" || m.ttl <= 0 {
		return "", false
	}
	now := m.now()
	key := dialMemoryKey{peerID: peerID, networkFingerprint: networkFingerprint}
	m.mu.Lock()
	defer m.mu.Unlock()
	el, ok := m.entries[key]
	if !ok {
		return "", false
	}
	entry := el.Value.(*dialMemoryEntry)
	if m.isExpired(now, entry.recordedAt) {
		delete(m.entries, key)
		m.order.Remove(el)
		return "", false
	}
	m.order.MoveToBack(el)
	return entry.candidate, true
}

// OrderCandidates deduplicates direct candidates while preserving order and moves the live
// remembered candidate for (peerID, networkFingerprint) to index 0 when present in direct.
// Fallback candidates are never removed, and unadvertised candidates are never injected.
func (m *DialMemory) OrderCandidates(peerID, networkFingerprint string, direct []string) ([]string, string) {
	seen := make(map[string]struct{}, len(direct))
	dedup := make([]string, 0, len(direct))
	for _, u := range direct {
		if _, dup := seen[u]; dup {
			continue
		}
		seen[u] = struct{}{}
		dedup = append(dedup, u)
	}
	remembered, ok := m.Lookup(peerID, networkFingerprint)
	if !ok {
		return dedup, ""
	}
	idx := -1
	for i, u := range dedup {
		if u == remembered {
			idx = i
			break
		}
	}
	if idx < 0 {
		return dedup, ""
	}
	if idx == 0 {
		return dedup, remembered
	}
	ordered := make([]string, 0, len(dedup))
	ordered = append(ordered, dedup[idx])
	ordered = append(ordered, dedup[:idx]...)
	ordered = append(ordered, dedup[idx+1:]...)
	return ordered, remembered
}

// EvictOnFailure immediately removes the remembered candidate for (peerID, networkFingerprint)
// if and only if it matches candidate. Returns true when an entry was evicted.
func (m *DialMemory) EvictOnFailure(peerID, networkFingerprint, candidate string) bool {
	if m == nil || peerID == "" || candidate == "" {
		return false
	}
	key := dialMemoryKey{peerID: peerID, networkFingerprint: networkFingerprint}
	m.mu.Lock()
	defer m.mu.Unlock()
	el, ok := m.entries[key]
	if !ok {
		return false
	}
	entry := el.Value.(*dialMemoryEntry)
	if entry.candidate != candidate {
		return false
	}
	delete(m.entries, key)
	m.order.Remove(el)
	return true
}

// ForgetPeer removes all remembered entries for peerID across every network fingerprint.
func (m *DialMemory) ForgetPeer(peerID string) {
	if m == nil || peerID == "" {
		return
	}
	m.mu.Lock()
	defer m.mu.Unlock()
	for el := m.order.Front(); el != nil; {
		next := el.Next()
		entry := el.Value.(*dialMemoryEntry)
		if entry.key.peerID == peerID {
			delete(m.entries, entry.key)
			m.order.Remove(el)
		}
		el = next
	}
}

// OnNetworkChange evicts every entry whose networkFingerprint does not match activeFingerprint.
// Returns the number of evicted entries.
func (m *DialMemory) OnNetworkChange(activeFingerprint string) int {
	if m == nil {
		return 0
	}
	m.mu.Lock()
	defer m.mu.Unlock()
	evicted := 0
	for el := m.order.Front(); el != nil; {
		next := el.Next()
		entry := el.Value.(*dialMemoryEntry)
		if entry.key.networkFingerprint != activeFingerprint {
			delete(m.entries, entry.key)
			m.order.Remove(el)
			evicted++
		}
		el = next
	}
	return evicted
}

// ForgetAll removes every entry from DialMemory.
func (m *DialMemory) ForgetAll() {
	if m == nil {
		return
	}
	m.mu.Lock()
	defer m.mu.Unlock()
	clear(m.entries)
	m.order.Init()
}

// Len returns the number of entries currently stored.
func (m *DialMemory) Len() int {
	if m == nil {
		return 0
	}
	m.mu.Lock()
	defer m.mu.Unlock()
	return len(m.entries)
}

var defaultDialMemory = NewDialMemory(nil)

type dialMemoryCtxKey struct{}
type networkFingerprintCtxKey struct{}

// WithDialMemory attaches a DialMemory instance to ctx for OpenPathsFallback.
func WithDialMemory(ctx context.Context, m *DialMemory) context.Context {
	return context.WithValue(ctx, dialMemoryCtxKey{}, m)
}

// WithNetworkFingerprint attaches the active network context fingerprint to ctx for DialMemory.
func WithNetworkFingerprint(ctx context.Context, fingerprint string) context.Context {
	return context.WithValue(ctx, networkFingerprintCtxKey{}, fingerprint)
}

func dialMemoryOf(ctx context.Context) *DialMemory {
	if m, ok := ctx.Value(dialMemoryCtxKey{}).(*DialMemory); ok && m != nil {
		return m
	}
	return defaultDialMemory
}

func networkFingerprintOf(ctx context.Context) string {
	if fp, ok := ctx.Value(networkFingerprintCtxKey{}).(string); ok {
		return fp
	}
	return ""
}

// ForgetDialMemory empties the process-wide default DialMemory.
func ForgetDialMemory() { defaultDialMemory.ForgetAll() }

// ForgetNodeDialMemory removes all remembered entries for nodeID from the default DialMemory.
func ForgetNodeDialMemory(nodeID string) { defaultDialMemory.ForgetPeer(nodeID) }

// OnNetworkChange evicts mismatched network fingerprints from the default DialMemory.
func OnNetworkChange(activeFingerprint string) int {
	return defaultDialMemory.OnNetworkChange(activeFingerprint)
}

// DialMemoryLookup queries the default DialMemory for (nodeID, networkFingerprint).
func DialMemoryLookup(nodeID, networkFingerprint string) (string, bool) {
	return defaultDialMemory.Lookup(nodeID, networkFingerprint)
}
