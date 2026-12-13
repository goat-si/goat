package daemon

import (
	"bufio"
	"container/heap"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/url"
	"strconv"
	"strings"
	"sync"
	"time"
	"unicode"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// Daemon revocation cache defaults and bounds.
const (
	// RevocationAuthorizationHeader is the dedicated HTTP header carrying bearer tokens
	// for revocation stream authentication, distinct from relay entitlement Authorization headers.
	RevocationAuthorizationHeader      = "X-GOAT-Revocation-Authorization"
	DefaultMaxRevocationEntries        = 65536
	DefaultRevocationTTL               = 24 * time.Hour
	MaxRevocationTTL                   = 7 * 24 * time.Hour
	MaxRevocationReasonLen             = 128
	DefaultRevocationSubBuf            = 64
	DefaultRevocationStreamIdleTimeout = 45 * time.Second
	revocationStreamLineCap            = 32 << 10
)

var (
	// ErrTokenRevoked is returned when a JWT, subject, or node has been revoked.
	ErrTokenRevoked = errors.New("daemon: token revoked")
	// ErrEmptyRevocationTarget is returned when a revocation event names neither jti, sub, nor nodeId.
	ErrEmptyRevocationTarget = errors.New("daemon: revocation event requires at least one of jti, sub, or nodeId")
	// ErrRevocationExpired is returned when a revocation event's expiresAt is already in the past.
	ErrRevocationExpired = errors.New("daemon: revocation event is already expired")
	// ErrRevocationStoreFull is returned when the bounded revocation cache is at capacity with unexpired entries.
	ErrRevocationStoreFull = errors.New("daemon: revocation cache is full")
	// ErrRevocationStreamUnavailable is returned fail-closed when the watched relay revocation stream is disconnected or unsynced.
	ErrRevocationStreamUnavailable = errors.New("daemon: revocation stream unavailable")
	// ErrInsecureRevocationStreamURL is returned when a revocation stream URL uses plaintext HTTP for a non-loopback host or an unsupported scheme.
	ErrInsecureRevocationStreamURL = errors.New("daemon: revocation stream URL must use https (http allowed only for loopback)")
)

// RevocationEvent mirrors the relay push payload for instant JWT/subject/node revocations.
type RevocationEvent struct {
	Epoch     string    `json:"epoch,omitempty"`
	EventID   uint64    `json:"eventId,omitempty"`
	JTI       string    `json:"jti,omitempty"`
	Subject   string    `json:"sub,omitempty"`
	NodeID    string    `json:"nodeId,omitempty"`
	Reason    string    `json:"reason,omitempty"`
	RevokedAt time.Time `json:"revokedAt"`
	ExpiresAt time.Time `json:"expiresAt"`
}

// RevocationStats reports bounded cache usage and enforcement totals.
type RevocationStats struct {
	Entries           int    `json:"entries"`
	MaxEntries        int    `json:"maxEntries"`
	TotalRecorded     uint64 `json:"totalRecorded"`
	TotalEvicted      uint64 `json:"totalEvicted"`
	TotalRejectedFull uint64 `json:"totalRejectedFull,omitempty"`
	TotalKicked       uint64 `json:"totalKicked"`
}

// TokenSession represents an active daemon client/service session associated with JWT claims
// and/or an owner lineage so instant revocations or lineage transfers can close it immediately.
type TokenSession struct {
	ID             string
	JTI            string
	Subject        string
	NodeID         string
	IssuedAt       time.Time
	AccountID      string
	OwnerLineageID string
	// Close is invoked outside any daemon lock when this session is kicked.
	Close func(code uint16, reason string)
}

func sanitizeRevocationReason(s string) string {
	s = strings.TrimSpace(s)
	if s == "" {
		return ""
	}
	var b strings.Builder
	b.Grow(min(len(s), MaxRevocationReasonLen))
	count := 0
	for _, r := range s {
		if unicode.IsControl(r) || r == '\r' || r == '\n' {
			continue
		}
		if count >= MaxRevocationReasonLen {
			break
		}
		b.WriteRune(r)
		count++
	}
	return strings.TrimSpace(b.String())
}

func normalizeRevocationEvent(ev RevocationEvent, now time.Time, defaultTTL, maxTTL time.Duration) (RevocationEvent, error) {
	ev.JTI = strings.TrimSpace(ev.JTI)
	ev.Subject = strings.TrimSpace(ev.Subject)
	ev.NodeID = strings.TrimSpace(ev.NodeID)
	ev.Reason = sanitizeRevocationReason(ev.Reason)
	if ev.JTI == "" && ev.Subject == "" && ev.NodeID == "" {
		return RevocationEvent{}, ErrEmptyRevocationTarget
	}
	now = now.UTC()
	if defaultTTL <= 0 {
		defaultTTL = DefaultRevocationTTL
	}
	if maxTTL <= 0 {
		maxTTL = MaxRevocationTTL
	}
	if defaultTTL > maxTTL {
		defaultTTL = maxTTL
	}
	if ev.RevokedAt.IsZero() {
		ev.RevokedAt = now
	} else {
		ev.RevokedAt = ev.RevokedAt.UTC()
		if ev.RevokedAt.After(now) {
			ev.RevokedAt = now
		}
	}
	if ev.ExpiresAt.IsZero() {
		ev.ExpiresAt = now.Add(defaultTTL)
	} else {
		ev.ExpiresAt = ev.ExpiresAt.UTC()
	}
	if maxExp := now.Add(maxTTL); ev.ExpiresAt.After(maxExp) {
		ev.ExpiresAt = maxExp
	}
	if !ev.ExpiresAt.After(now) {
		return RevocationEvent{}, ErrRevocationExpired
	}
	return ev, nil
}

type daemonRevKind uint8

const (
	daemonRevKindJTI daemonRevKind = iota + 1
	daemonRevKindSub
	daemonRevKindNode
)

type daemonRevKey struct {
	kind daemonRevKind
	val  string
}

type daemonRevEntry struct {
	key       daemonRevKey
	revokedAt time.Time
	expiresAt time.Time
	seq       uint64
	heapIdx   int
}

type daemonRevHeap []*daemonRevEntry

func (h daemonRevHeap) Len() int { return len(h) }
func (h daemonRevHeap) Less(i, j int) bool {
	if !h[i].expiresAt.Equal(h[j].expiresAt) {
		return h[i].expiresAt.Before(h[j].expiresAt)
	}
	return h[i].seq < h[j].seq
}
func (h daemonRevHeap) Swap(i, j int) {
	h[i], h[j] = h[j], h[i]
	h[i].heapIdx = i
	h[j].heapIdx = j
}
func (h *daemonRevHeap) Push(x any) {
	e := x.(*daemonRevEntry)
	e.heapIdx = len(*h)
	*h = append(*h, e)
}
func (h *daemonRevHeap) Pop() any {
	old := *h
	n := len(old)
	e := old[n-1]
	old[n-1] = nil
	e.heapIdx = -1
	*h = old[:n-1]
	return e
}

// RevocationCache is a thread-safe bounded-memory TTL revocation cache for the daemon.
// Unexpired revocations are never evicted; when full of unexpired entries, new keys fail closed
// with ErrRevocationStoreFull.
type RevocationCache struct {
	maxEntries int
	defaultTTL time.Duration
	maxTTL     time.Duration
	nowFn      func() time.Time

	mu           sync.Mutex
	entries      map[daemonRevKey]*daemonRevEntry
	order        daemonRevHeap
	nextSeq      uint64
	recorded     uint64
	evicted      uint64
	rejectedFull uint64
	kicked       uint64
}

// NewRevocationCache builds a bounded-memory TTL revocation cache.
func NewRevocationCache(maxEntries int, defaultTTL time.Duration, now func() time.Time) *RevocationCache {
	if maxEntries <= 0 {
		maxEntries = DefaultMaxRevocationEntries
	}
	if defaultTTL <= 0 {
		defaultTTL = DefaultRevocationTTL
	}
	if defaultTTL > MaxRevocationTTL {
		defaultTTL = MaxRevocationTTL
	}
	if now == nil {
		now = time.Now
	}
	return &RevocationCache{
		maxEntries: maxEntries,
		defaultTTL: defaultTTL,
		maxTTL:     MaxRevocationTTL,
		nowFn:      now,
		entries:    make(map[daemonRevKey]*daemonRevEntry),
	}
}

func (c *RevocationCache) now() time.Time { return c.nowFn().UTC() }

// Add records a revocation event into the bounded cache.
func (c *RevocationCache) Add(ev RevocationEvent) (RevocationEvent, error) {
	return c.AddAt(ev, c.now())
}

// AddAt records a revocation event using now as the current time.
func (c *RevocationCache) AddAt(ev RevocationEvent, now time.Time) (RevocationEvent, error) {
	norm, err := normalizeRevocationEvent(ev, now, c.defaultTTL, c.maxTTL)
	if err != nil {
		return RevocationEvent{}, err
	}
	keys := make([]daemonRevKey, 0, 3)
	if norm.JTI != "" {
		keys = append(keys, daemonRevKey{kind: daemonRevKindJTI, val: norm.JTI})
	}
	if norm.Subject != "" {
		keys = append(keys, daemonRevKey{kind: daemonRevKindSub, val: norm.Subject})
	}
	if norm.NodeID != "" {
		keys = append(keys, daemonRevKey{kind: daemonRevKindNode, val: norm.NodeID})
	}

	c.mu.Lock()
	defer c.mu.Unlock()
	now = now.UTC()
	c.pruneLocked(now)
	newKeys := 0
	for _, k := range keys {
		if _, exists := c.entries[k]; !exists {
			newKeys++
		}
	}
	if newKeys > 0 && len(c.entries)+newKeys > c.maxEntries {
		c.rejectedFull++
		return RevocationEvent{}, ErrRevocationStoreFull
	}
	for _, k := range keys {
		c.upsertLocked(k, norm.RevokedAt, norm.ExpiresAt)
	}
	c.recorded++
	return norm, nil
}

func (c *RevocationCache) upsertLocked(k daemonRevKey, revokedAt, expiresAt time.Time) {
	if existing, ok := c.entries[k]; ok {
		if revokedAt.After(existing.revokedAt) {
			existing.revokedAt = revokedAt
		}
		if expiresAt.After(existing.expiresAt) {
			existing.expiresAt = expiresAt
		}
		c.nextSeq++
		existing.seq = c.nextSeq
		heap.Fix(&c.order, existing.heapIdx)
		return
	}
	c.nextSeq++
	e := &daemonRevEntry{
		key:       k,
		revokedAt: revokedAt,
		expiresAt: expiresAt,
		seq:       c.nextSeq,
	}
	c.entries[k] = e
	heap.Push(&c.order, e)
}

func (c *RevocationCache) pruneLocked(now time.Time) int {
	pruned := 0
	for len(c.order) > 0 && !now.Before(c.order[0].expiresAt) {
		e := heap.Pop(&c.order).(*daemonRevEntry)
		delete(c.entries, e.key)
		pruned++
	}
	return pruned
}

// Prune removes expired entries as of now and returns how many were removed.
func (c *RevocationCache) Prune(now time.Time) int {
	c.mu.Lock()
	defer c.mu.Unlock()
	return c.pruneLocked(now.UTC())
}

// IsRevoked reports whether (jti, sub, nodeID) with issued-at iat is revoked now.
func (c *RevocationCache) IsRevoked(jti, sub, nodeID string, iat time.Time) bool {
	return c.IsRevokedAt(jti, sub, nodeID, iat, c.now())
}

// IsRevokedAt reports whether (jti, sub, nodeID) with issued-at iat is revoked at now.
// For subject-wide revocations, tokens issued at or before RevokedAt (or with unknown zero iat)
// fail closed; tokens issued strictly after RevokedAt are allowed unless matched by jti or nodeID.
func (c *RevocationCache) IsRevokedAt(jti, sub, nodeID string, iat, now time.Time) bool {
	c.mu.Lock()
	defer c.mu.Unlock()
	now = now.UTC()
	if jti != "" {
		if e := c.lookupLiveLocked(daemonRevKey{kind: daemonRevKindJTI, val: jti}, now); e != nil {
			return true
		}
	}
	if sub != "" {
		if e := c.lookupLiveLocked(daemonRevKey{kind: daemonRevKindSub, val: sub}, now); e != nil {
			if iat.IsZero() || !iat.UTC().After(e.revokedAt) {
				return true
			}
		}
	}
	if nodeID != "" {
		if e := c.lookupLiveLocked(daemonRevKey{kind: daemonRevKindNode, val: nodeID}, now); e != nil {
			return true
		}
	}
	return false
}

func (c *RevocationCache) lookupLiveLocked(k daemonRevKey, now time.Time) *daemonRevEntry {
	e, ok := c.entries[k]
	if !ok {
		return nil
	}
	if !now.Before(e.expiresAt) {
		heap.Remove(&c.order, e.heapIdx)
		delete(c.entries, k)
		return nil
	}
	return e
}

// Len returns the number of entries currently stored in the cache.
func (c *RevocationCache) Len() int {
	c.mu.Lock()
	defer c.mu.Unlock()
	return len(c.entries)
}

func (c *RevocationCache) addKicked(n int) {
	if n <= 0 {
		return
	}
	c.mu.Lock()
	c.kicked += uint64(n)
	c.mu.Unlock()
}

// RejectedFull returns the total number of revocations rejected because the cache was full.
func (c *RevocationCache) RejectedFull() uint64 {
	c.mu.Lock()
	defer c.mu.Unlock()
	return c.rejectedFull
}

// Stats returns a snapshot of cache size and counters after pruning expired entries.
func (c *RevocationCache) Stats() RevocationStats {
	c.mu.Lock()
	defer c.mu.Unlock()
	c.pruneLocked(c.now())
	return RevocationStats{
		Entries:           len(c.entries),
		MaxEntries:        c.maxEntries,
		TotalRecorded:     c.recorded,
		TotalEvicted:      c.evicted,
		TotalRejectedFull: c.rejectedFull,
		TotalKicked:       c.kicked,
	}
}

// RevocationCache returns the daemon's bounded revocation cache.
func (d *Daemon) RevocationCache() *RevocationCache { return d.revocations }

// RevocationStats returns the daemon's revocation cache metrics.
func (d *Daemon) RevocationStats() RevocationStats { return d.revocations.Stats() }

// RevocationStreamSynced reports whether the watched relay revocation stream is currently synced.
func (d *Daemon) RevocationStreamSynced() bool { return d.revStreamSynced.Load() }

// RevocationStreamLastEventID returns the highest revocation eventId applied from the current stream epoch.
func (d *Daemon) RevocationStreamLastEventID() uint64 {
	d.revStreamCurMu.Lock()
	defer d.revStreamCurMu.Unlock()
	return d.revStreamLastID
}

// RevocationStreamEpoch returns the relay stream epoch currently tracked by the watcher.
func (d *Daemon) RevocationStreamEpoch() string {
	d.revStreamCurMu.Lock()
	defer d.revStreamCurMu.Unlock()
	return d.revStreamEpoch
}

// RevocationStreamResyncs returns how many resync markers were received from the relay stream.
func (d *Daemon) RevocationStreamResyncs() uint64 { return d.revStreamResyncs.Load() }

// CheckTokenRevoked fails closed with ErrRevocationStreamUnavailable when a watched stream is
// down/unsynced, or ErrTokenRevoked if (jti, sub, nodeID, iat) is revoked.
func (d *Daemon) CheckTokenRevoked(jti, sub, nodeID string, iat time.Time) error {
	if d.revStreamWatched.Load() && !d.revStreamSynced.Load() {
		return ErrRevocationStreamUnavailable
	}
	if d.revocations.IsRevoked(jti, sub, nodeID, iat) {
		return ErrTokenRevoked
	}
	return nil
}

// TrackTokenSession validates that the watched revocation stream is synced and sess is neither
// revoked nor conflicting with the canonical 1-slot owner lineage, then registers it so instant
// revocations or lineage transfers kick it immediately.
func (d *Daemon) TrackTokenSession(sess TokenSession) (uint64, error) {
	d.tokenMu.Lock()
	defer d.tokenMu.Unlock()
	if d.revStreamWatched.Load() && !d.revStreamSynced.Load() {
		return 0, ErrRevocationStreamUnavailable
	}
	if d.revocations.IsRevoked(sess.JTI, sess.Subject, sess.NodeID, sess.IssuedAt) {
		return 0, ErrTokenRevoked
	}
	acct := strings.TrimSpace(sess.AccountID)
	if acct == "" {
		acct = strings.TrimSpace(sess.Subject)
	}
	lin := strings.TrimSpace(sess.OwnerLineageID)
	if acct != "" && lin != "" {
		if err := d.ownerGuard.verifyIfPresent(acct, lin); err != nil {
			return 0, err
		}
		for _, existing := range d.tokenSessions {
			exAcct := existing.AccountID
			if exAcct == "" {
				exAcct = existing.Subject
			}
			if exAcct == acct && existing.OwnerLineageID != "" && existing.OwnerLineageID != lin {
				return 0, ErrSplitBrainOwnerLineage
			}
		}
	}
	sess.AccountID = acct
	sess.OwnerLineageID = lin
	d.nextTokenSess++
	id := d.nextTokenSess
	d.tokenSessions[id] = sess
	return id, nil
}

// UntrackTokenSession removes a tracked token session once it closes normally.
func (d *Daemon) UntrackTokenSession(handle uint64) {
	d.tokenMu.Lock()
	delete(d.tokenSessions, handle)
	d.tokenMu.Unlock()
}

// SubscribeRevocations subscribes to revocation events applied by the daemon.
func (d *Daemon) SubscribeRevocations(buf int) (<-chan RevocationEvent, func()) {
	if buf <= 0 {
		buf = DefaultRevocationSubBuf
	}
	ch := make(chan RevocationEvent, buf)
	d.tokenMu.Lock()
	d.revSubs[ch] = struct{}{}
	d.tokenMu.Unlock()
	var once sync.Once
	return ch, func() {
		once.Do(func() {
			d.tokenMu.Lock()
			delete(d.revSubs, ch)
			d.tokenMu.Unlock()
		})
	}
}

// ApplyRevocation records ev in the daemon's bounded RevocationCache, immediately kicks all matching
// active tracked sessions and live node sessions, and notifies revocation subscribers.
// Returns the number of active sessions kicked (0 if ev is invalid).
func (d *Daemon) ApplyRevocation(ev RevocationEvent) int {
	_, kicked, _ := d.ApplyRevocationWithErr(ev)
	return kicked
}

// ApplyRevocationWithErr records ev, kicks matching active sessions, notifies subscribers,
// and returns the normalized event, kicked count, and any validation or capacity error.
func (d *Daemon) ApplyRevocationWithErr(ev RevocationEvent) (RevocationEvent, int, error) {
	return d.applyRevocationWithErr(ev, nil)
}

func (d *Daemon) applyRevocationWithErr(ev RevocationEvent, onStored func()) (RevocationEvent, int, error) {
	now := d.revocations.now()
	norm, err := normalizeRevocationEvent(ev, now, d.revocations.defaultTTL, d.revocations.maxTTL)
	if err != nil {
		return RevocationEvent{}, 0, err
	}
	recorded, storeErr := d.revocations.AddAt(norm, now)
	if storeErr != nil && !errors.Is(storeErr, ErrRevocationStoreFull) {
		return RevocationEvent{}, 0, storeErr
	}
	if storeErr == nil {
		norm = recorded
		if onStored != nil {
			onStored()
		}
	}

	// Snapshot and detach matching token sessions + notify subscribers under tokenMu.
	// Active sessions are always kicked even if the cache is full.
	var doomedTokens []TokenSession
	d.tokenMu.Lock()
	for id, sess := range d.tokenSessions {
		if tokenSessionMatchesRevocation(sess, norm) {
			doomedTokens = append(doomedTokens, sess)
			delete(d.tokenSessions, id)
		}
	}
	if storeErr == nil {
		for ch := range d.revSubs {
			select {
			case ch <- norm:
			default:
			}
		}
	}
	d.tokenMu.Unlock()

	kicked := 0
	for _, sess := range doomedTokens {
		kicked++
		if sess.Close != nil {
			sess.Close(wire.CodeNotAdmitted, norm.Reason)
		}
	}

	// If revoking by NodeID, also kick matching live mesh/service sessions in d.sessions.
	if norm.NodeID != "" {
		kicked += d.kickLiveSessionsByNodeID(norm.NodeID)
	}
	d.revocations.addKicked(kicked)
	if storeErr != nil {
		if errors.Is(storeErr, ErrRevocationStoreFull) && d.opt.OnRevocationStoreFull != nil {
			d.opt.OnRevocationStoreFull(norm)
		}
		return norm, kicked, storeErr
	}
	return norm, kicked, nil
}

func tokenSessionMatchesRevocation(sess TokenSession, ev RevocationEvent) bool {
	if ev.JTI != "" && sess.JTI == ev.JTI {
		return true
	}
	if ev.Subject != "" && sess.Subject == ev.Subject {
		if sess.IssuedAt.IsZero() || !sess.IssuedAt.UTC().After(ev.RevokedAt) {
			return true
		}
	}
	if ev.NodeID != "" && sess.NodeID == ev.NodeID {
		return true
	}
	return false
}

func (d *Daemon) kickLiveSessionsByNodeID(nodeID string) int {
	v := d.view()
	var doomed []*live
	d.mu.Lock()
	for k, l := range d.sessions {
		if l.deferred || l.client {
			continue
		}
		pub, err := ident.DecodeKey(l.remote)
		if err != nil {
			continue
		}
		if m, ok := v.MemberByNoise(pub); ok && m.NodeID == nodeID {
			doomed = append(doomed, l)
			delete(d.sessions, k)
		}
	}
	d.mu.Unlock()
	for _, l := range doomed {
		if l.sec != nil {
			l.sec.Close(wire.CodeNotAdmitted)
		}
		if l.abort != nil {
			l.abort()
		}
	}
	return len(doomed)
}

func validateRevocationStreamURL(rawURL string) error {
	u, err := url.Parse(strings.TrimSpace(rawURL))
	if err != nil || u.Scheme == "" || u.Host == "" {
		return fmt.Errorf("%w: invalid url", ErrInsecureRevocationStreamURL)
	}
	host := u.Hostname()
	if host == "" {
		return fmt.Errorf("%w: missing host", ErrInsecureRevocationStreamURL)
	}
	switch strings.ToLower(u.Scheme) {
	case "https":
		return nil
	case "http":
		if isLoopbackHost(host) {
			return nil
		}
		return fmt.Errorf("%w: non-loopback http host %q", ErrInsecureRevocationStreamURL, host)
	default:
		return fmt.Errorf("%w: unsupported scheme %q", ErrInsecureRevocationStreamURL, u.Scheme)
	}
}

func isLoopbackHost(host string) bool {
	if strings.EqualFold(host, "localhost") {
		return true
	}
	if ip := net.ParseIP(host); ip != nil {
		return ip.IsLoopback()
	}
	return false
}

func parseDaemonStreamCursor(raw string) (epoch string, id uint64) {
	raw = strings.TrimSpace(raw)
	if raw == "" {
		return "", 0
	}
	if ep, idPart, ok := strings.Cut(raw, ":"); ok {
		if parsed, err := strconv.ParseUint(strings.TrimSpace(idPart), 10, 64); err == nil {
			return strings.TrimSpace(ep), parsed
		}
		return "", 0
	}
	if parsed, err := strconv.ParseUint(raw, 10, 64); err == nil {
		return "", parsed
	}
	return "", 0
}

func (d *Daemon) revStreamCursorHeader() string {
	d.revStreamCurMu.Lock()
	ep, id := d.revStreamEpoch, d.revStreamLastID
	d.revStreamCurMu.Unlock()
	if id == 0 && ep == "" {
		return ""
	}
	if ep != "" {
		return ep + ":" + strconv.FormatUint(id, 10)
	}
	return strconv.FormatUint(id, 10)
}

func (d *Daemon) updateRevStreamCursor(epoch string, id uint64, allowReset bool) {
	d.revStreamCurMu.Lock()
	defer d.revStreamCurMu.Unlock()
	if epoch != "" && epoch != d.revStreamEpoch {
		// Relay restarted with a new stream epoch: reset cursor cleanly to the new epoch.
		d.revStreamEpoch = epoch
		d.revStreamLastID = id
		return
	}
	if allowReset && id < d.revStreamLastID {
		// Authoritative synced/resync frame reported a lower ID (relay restarted without epoch):
		// reset cursor instead of staying stuck at a stale higher ID.
		d.revStreamLastID = id
		return
	}
	if id > d.revStreamLastID {
		d.revStreamLastID = id
	}
}

// WatchRevocationStream connects to a relay's instant revocation push stream (NDJSON or SSE)
// and calls ApplyRevocation immediately as each revocation event arrives.
// It rejects non-loopback plaintext HTTP URLs fail-closed with ErrInsecureRevocationStreamURL,
// fails closed on CheckTokenRevoked/TrackTokenSession while disconnected/unsynced, sends
// Last-Event-ID on reconnect, and enforces RevocationStreamIdleTimeout against half-open streams.
// It returns nil when ctx is cancelled, or an error on permanent HTTP auth/endpoint failures (401/403/404/405).
func (d *Daemon) WatchRevocationStream(ctx context.Context, streamURL, bearerToken string) error {
	return d.watchRevocationStream(ctx, streamURL, bearerToken, nil)
}

func (d *Daemon) watchRevocationStream(ctx context.Context, streamURL, bearerToken string, ready chan<- struct{}) error {
	if err := validateRevocationStreamURL(streamURL); err != nil {
		return err
	}

	d.revStreamWatched.Store(true)
	d.revStreamSynced.Store(false)
	defer d.revStreamSynced.Store(false)

	idleTimeout := d.opt.RevocationStreamIdleTimeout
	if idleTimeout <= 0 {
		idleTimeout = DefaultRevocationStreamIdleTimeout
	}

	client := &http.Client{
		CheckRedirect: func(req *http.Request, via []*http.Request) error {
			if len(via) > 0 && (req.URL.Scheme != via[0].URL.Scheme || req.URL.Host != via[0].URL.Host) {
				return errors.New("daemon: cross-origin revocation redirect refused")
			}
			if err := validateRevocationStreamURL(req.URL.String()); err != nil {
				return err
			}
			if len(via) >= 10 {
				return errors.New("daemon: stopped after 10 redirects")
			}
			return nil
		},
	}
	backoff := 100 * time.Millisecond
	const maxBackoff = 5 * time.Second
	var readyOnce sync.Once

	for {
		if ctx.Err() != nil {
			return nil
		}
		attemptCtx, attemptCancel := context.WithCancel(ctx)
		req, err := http.NewRequestWithContext(attemptCtx, http.MethodGet, streamURL, nil)
		if err != nil {
			attemptCancel()
			return err
		}
		if bearerToken != "" {
			req.Header.Set(RevocationAuthorizationHeader, "Bearer "+bearerToken)
		}
		if cursor := d.revStreamCursorHeader(); cursor != "" {
			req.Header.Set("Last-Event-ID", cursor)
		}

		idleTimer := time.AfterFunc(idleTimeout, attemptCancel)
		resp, err := client.Do(req)
		if err != nil {
			idleTimer.Stop()
			attemptCancel()
			d.revStreamSynced.Store(false)
			if errors.Is(err, ErrInsecureRevocationStreamURL) {
				return err
			}
			if ctx.Err() != nil {
				return nil
			}
			select {
			case <-ctx.Done():
				return nil
			case <-time.After(backoff):
				backoff = min(backoff*2, maxBackoff)
				continue
			}
		}

		if resp.StatusCode != http.StatusOK {
			idleTimer.Stop()
			resp.Body.Close()
			attemptCancel()
			d.revStreamSynced.Store(false)
			switch resp.StatusCode {
			case http.StatusUnauthorized, http.StatusForbidden, http.StatusNotFound, http.StatusMethodNotAllowed:
				return fmt.Errorf("daemon: revocation stream %s returned HTTP %d", streamURL, resp.StatusCode)
			}
			select {
			case <-ctx.Done():
				return nil
			case <-time.After(backoff):
				backoff = min(backoff*2, maxBackoff)
				continue
			}
		}

		backoff = 100 * time.Millisecond
		idleTimer.Reset(idleTimeout)
		d.consumeRevocationStreamBody(resp.Body, func() {
			idleTimer.Reset(idleTimeout)
		}, func() {
			if ready != nil {
				readyOnce.Do(func() { close(ready) })
			}
			if d.opt.OnRevocationStreamConnected != nil {
				d.opt.OnRevocationStreamConnected()
			}
		})

		// Mark unsynced immediately when the stream drops or times out so new token sessions fail closed.
		d.revStreamSynced.Store(false)
		idleTimer.Stop()
		resp.Body.Close()
		attemptCancel()

		if ctx.Err() != nil {
			return nil
		}
		select {
		case <-ctx.Done():
			return nil
		case <-time.After(backoff):
			backoff = min(backoff*2, maxBackoff)
		}
	}
}

type revocationStreamFrame struct {
	Type          string    `json:"type,omitempty"`
	Epoch         string    `json:"epoch,omitempty"`
	LatestEventID uint64    `json:"latestEventId,omitempty"`
	EventID       uint64    `json:"eventId,omitempty"`
	JTI           string    `json:"jti,omitempty"`
	Subject       string    `json:"sub,omitempty"`
	NodeID        string    `json:"nodeId,omitempty"`
	Reason        string    `json:"reason,omitempty"`
	RevokedAt     time.Time `json:"revokedAt"`
	ExpiresAt     time.Time `json:"expiresAt"`
}

func (d *Daemon) consumeRevocationStreamBody(r io.Reader, onActivity func(), onSynced func()) {
	scanner := bufio.NewScanner(r)
	scanner.Buffer(make([]byte, 4096), revocationStreamLineCap)
	var pendingSSEEpoch string
	var pendingSSEID uint64
	connSynced := false

	for scanner.Scan() {
		if onActivity != nil {
			onActivity()
		}
		line := strings.TrimSpace(scanner.Text())
		if line == "" {
			pendingSSEEpoch = ""
			pendingSSEID = 0
			continue
		}
		if strings.HasPrefix(line, ":") || strings.HasPrefix(line, "event:") {
			continue
		}
		if idStr, ok := strings.CutPrefix(line, "id:"); ok {
			pendingSSEEpoch, pendingSSEID = parseDaemonStreamCursor(idStr)
			continue
		}
		if payload, ok := strings.CutPrefix(line, "data:"); ok {
			line = strings.TrimSpace(payload)
		}
		if line == "" || line[0] != '{' {
			continue
		}
		var frame revocationStreamFrame
		if err := json.Unmarshal([]byte(line), &frame); err != nil {
			continue
		}
		frameEpoch := strings.TrimSpace(frame.Epoch)
		if frameEpoch == "" {
			frameEpoch = pendingSSEEpoch
		}
		switch frame.Type {
		case "keepalive":
			pendingSSEEpoch = ""
			pendingSSEID = 0
			continue
		case "resync":
			d.revStreamResyncs.Add(1)
			d.revStreamSynced.Store(false)
			if frameEpoch != "" {
				d.updateRevStreamCursor(frameEpoch, 0, true)
			}
			pendingSSEEpoch = ""
			pendingSSEID = 0
			continue
		case "synced":
			latest := frame.LatestEventID
			if latest == 0 {
				latest = pendingSSEID
			}
			pendingSSEEpoch = ""
			pendingSSEID = 0
			d.updateRevStreamCursor(frameEpoch, latest, true)
			d.revStreamSynced.Store(true)
			if !connSynced {
				connSynced = true
				if onSynced != nil {
					onSynced()
				}
			}
			continue
		}
		if frame.JTI == "" && frame.Subject == "" && frame.NodeID == "" {
			pendingSSEEpoch = ""
			pendingSSEID = 0
			continue
		}
		evID := frame.EventID
		if evID == 0 {
			evID = pendingSSEID
		}
		pendingSSEEpoch = ""
		pendingSSEID = 0
		ev := RevocationEvent{
			Epoch:     frameEpoch,
			EventID:   evID,
			JTI:       frame.JTI,
			Subject:   frame.Subject,
			NodeID:    frame.NodeID,
			Reason:    frame.Reason,
			RevokedAt: frame.RevokedAt,
			ExpiresAt: frame.ExpiresAt,
		}
		if _, _, err := d.applyRevocationWithErr(ev, func() {
			d.updateRevStreamCursor(frameEpoch, evID, false)
		}); err != nil {
			// If the revocation could not be stored (e.g. cache full with unexpired entries),
			// do NOT advance the stream cursor and fail closed immediately until space frees up
			// and the stream resyncs.
			if errors.Is(err, ErrRevocationStoreFull) {
				d.revStreamSynced.Store(false)
				return
			}
			continue
		}
	}
}
