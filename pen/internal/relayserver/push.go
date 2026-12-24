package relayserver

import (
	"bytes"
	"context"
	"crypto/sha256"
	"encoding/binary"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"sync"
	"sync/atomic"
	"time"
)

// Background push (doorbell) service. Phones register an APNs/FCM token for (accountId, deviceId);
// an account's host rings the doorbell with an opaque event id and a kind, and the relay sends the
// fixed generic copy for that kind to the account's devices. The relay never sees chat text.
//
// Ownership: the first Ed25519 key that registers (accountId, deviceId) owns it; only that key
// can refresh or delete it. Replay: every register/unregister timestamp must be newer than the last
// one accepted for that pair (kept in a tombstone after a delete), and notify requests are deduped
// per (accountId, eventId, deviceId) for longer than the clock-skew window that bounds a replay.
// Unexpired dedupe entries and tombstones are never evicted: when either table is full the relay
// refuses (503) instead. The dedupe table lives in memory, so a notify signed before the service
// started is refused (startMs fence); with a store, every accepted register/unregister is fsynced
// to a journal before it is answered, so ownership and tombstones survive a crash.
//
// An account_deleted revocation erases every registration of that account, in memory and on disk (push_erase.go).

// Push defaults.
const (
	DefaultPushMaxDevicesPerAccount = 16
	DefaultPushMaxDevices           = 100_000
	DefaultPushCoalesceWindow       = 3 * time.Second
	DefaultPushNeedsYouTTL          = 300 * time.Second
	DefaultPushBotReplyTTL          = time.Hour
	MaxPushNeedsYouTTL              = time.Hour
	MaxPushBotReplyTTL              = 24 * time.Hour
	DefaultPushDeviceRate           = 1.0 / 3 // notifications per second per device, sustained
	DefaultPushDeviceBurst          = 10
	DefaultPushHostRate             = 10 // notify requests per second per signing host key
	DefaultPushHostBurst            = 50
	DefaultPushNotifySourceRate     = 30  // pre-auth notify requests per second per source address
	DefaultPushNotifySourceBurst    = 100 // pre-auth notify burst per source address (fits HostBurst + NAT)
	DefaultPushWorkers              = 8
	DefaultPushQueue                = 4096
	DefaultPushSendTimeout          = 15 * time.Second
	DefaultPushDedupeEntries        = 200_000
	// PushSkew bounds |now - tsMs| on every signed push request.
	PushSkew = 5 * time.Minute
	// pushDedupeTTL outlives the whole window in which a signed notify can be replayed
	// (ts in [now-skew, now+skew]).
	pushDedupeTTL      = 2*PushSkew + time.Minute
	pushTombstoneTTL   = 2*PushSkew + time.Minute
	maxPushHostBuckets = 16_384
	maxPushSrcBuckets  = 16_384
	pushStoreVersion   = 1
	maxPushStoreBytes  = 256 << 20
	maxPushTargets     = DefaultPushMaxDevicesPerAccount
	pushBadgeMax       = 1_000_000
	// pushCompactEvery rewrites the snapshot and empties the journal after this many entries.
	pushCompactEvery = 1024
)

// Fixed alert copy. Hosts cannot change it.
const (
	pushTitle              = "GOAT"
	pushBodyBotReply       = "New bot reply"
	pushBodyNeedsYou       = "Needs your attention"
	pushBodyTurnCompleted  = "Turn finished"
	pushBodyTurnFailed     = "Turn failed"
	pushCollapseReply      = "goat-bot-reply"
	pushCollapseTurnPrefix = "goat-turn:"
	// pushCollapseDismissPrefix keys an Android dismiss per thread so only the newest is kept.
	pushCollapseDismissPrefix = "goat-dismiss:"
)

// pushDismissCollapseID is the per-thread collapse key of a dismiss (<= 64 bytes, hashed when long).
func pushDismissCollapseID(threadID string) string {
	if len(pushCollapseDismissPrefix)+len(threadID) <= pushMaxCollapseID {
		return pushCollapseDismissPrefix + threadID
	}
	sum := sha256.Sum256([]byte(threadID))
	return pushCollapseDismissPrefix + hex.EncodeToString(sum[:16])
}

// pushTurnCollapseID builds a deterministic per-thread collapse id that always fits within the
// 64-byte APNs/FCM collapse id ceiling, hashing thread IDs longer than 54 bytes.
func pushTurnCollapseID(threadID, eventID string) string {
	if threadID != "" {
		if len(pushCollapseTurnPrefix)+len(threadID) <= pushMaxCollapseID {
			return pushCollapseTurnPrefix + threadID
		}
		sum := sha256.Sum256([]byte(threadID))
		return pushCollapseTurnPrefix + hex.EncodeToString(sum[:16])
	}
	if len(eventID) <= pushMaxCollapseID {
		return eventID
	}
	sum := sha256.Sum256([]byte(eventID))
	return pushCollapseTurnPrefix + hex.EncodeToString(sum[:16])
}

// PushConfig configures a PushService. Zero values take the defaults above.
type PushConfig struct {
	// Providers maps PushPlatformIOS / PushPlatformAndroid to a delivery adapter. A platform
	// without one keeps its registrations but delivers nothing (counted as "disabled").
	Providers map[string]PushProvider
	// StorePath, when set, keeps registrations across restarts in a 0600 JSON file written
	// atomically, plus StorePath+".journal": every accepted change is appended and fsynced there
	// before it is answered. Empty keeps them in memory only.
	StorePath            string
	MaxDevicesPerAccount int
	MaxDevices           int
	// CoalesceWindow merges bot_reply notifications to one device inside this window (the first
	// rings at once, the latest of the rest rings when the window ends). needs_you never waits.
	CoalesceWindow    time.Duration
	NeedsYouTTL       time.Duration
	BotReplyTTL       time.Duration
	DeviceRate        float64
	DeviceBurst       float64
	HostRate          float64
	HostBurst         float64
	NotifySourceRate  float64
	NotifySourceBurst float64
	Workers           int
	QueueSize         int
	SendTimeout       time.Duration
	DedupeEntries     int
	// CompactEvery is how many journal entries trigger a snapshot rewrite (default 1024).
	CompactEvery int
	// SaveEvery is how often expired tombstones are swept and counters logged (default 2s).
	SaveEvery time.Duration
	// Log gets aggregate counter lines only: never tokens, device ids, event ids or payloads.
	Log io.Writer
	// Now overrides the clock (tests).
	Now func() time.Time
}

// PushStats are aggregate counters; they never name an account, device or event.
type PushStats struct {
	Registered   int64 // live registrations
	Delivered    int64
	Failed       int64
	Pruned       int64 // registrations removed because the gateway said the token is dead
	Disabled     int64 // deliveries skipped: no provider for the platform
	Coalesced    int64
	Duplicate    int64
	RateLimited  int64
	Dropped      int64 // delivery queue full, or the registration was gone before its turn
	HostLimited  int64 // notify requests refused 429
	SaveFailures int64
}

type pushKey struct{ account, device string }

type pushDevice struct {
	key          pushKey
	platform     string
	env          string
	token        string
	owner        string // raw 32-byte Ed25519 public key
	lastTs       int64
	registeredMs int64

	// runtime only
	bucket        pushBucket
	coalesceUntil time.Time
	pending       *PushMessage
	timer         *time.Timer
}

type pushTomb struct {
	lastTs int64
	until  time.Time
}

type pushJob struct {
	key    pushKey
	dev    *pushDevice // the registration it was queued for
	target PushTarget
	msg    PushMessage
}

// pushBucket is a plain token bucket; the zero value starts full on first use.
type pushBucket struct {
	tokens float64
	last   time.Time
	init   bool
}

func (b *pushBucket) take(now time.Time, rate, burst float64) bool {
	if !b.init {
		b.tokens, b.last, b.init = burst, now, true
	}
	if dt := now.Sub(b.last).Seconds(); dt > 0 {
		b.tokens += dt * rate
		if b.tokens > burst {
			b.tokens = burst
		}
		b.last = now
	}
	if b.tokens < 1 {
		return false
	}
	b.tokens--
	return true
}

func (b *pushBucket) full(now time.Time, rate, burst float64) bool {
	return !b.init || b.tokens+now.Sub(b.last).Seconds()*rate >= burst
}

// PushService holds push registrations and delivers doorbell notifications.
type PushService struct {
	c PushConfig

	// startMs fences out requests signed before this service started (see above).
	startMs int64

	// Lock hierarchy (strict DAG, never invert):
	//   sourceMu (leaf — protects srcs, notifySrcs)
	//   journalMu -> mu (serializes journal appends & store compaction; mu held only for memory ops)
	//   seenIOMu  -> mu (serializes seen appends & seen compaction; mu held only for memory ops)
	sourceMu   sync.Mutex
	srcs       map[string]*pushBucket
	notifySrcs map[string]*pushBucket

	journalMu sync.Mutex
	journal   *os.File
	journaled int
	// journalSize is the journal's last known-good length: appends write at it and a failed append is cut back to it.
	journalSize   int64
	journalBroken bool

	seenIOMu sync.Mutex
	// seenFile keeps notify dedupe entries (fixed 24-byte records) so a replay stays a duplicate
	// across a restart; seenRecords counts the records it holds; seenSize is its good length, where the next record
	// is written.
	seenFile    *os.File
	seenRecords int
	seenSize    int64
	seenBroken  bool

	// Optional test hooks (nil in production).
	writeAtomicHook func(path string, b []byte) error
	openSeenHook    func(path string) (*os.File, error)
	syncHook        func(f *os.File) error

	mu        sync.Mutex
	closed    bool
	devices   map[pushKey]*pushDevice
	byAccount map[string]map[string]*pushDevice
	tombs     map[pushKey]pushTomb
	hosts     map[string]*pushBucket
	seen      map[[16]byte]time.Time
	seenOrder [][16]byte

	// erasures counts account erases; eraseUnsaved is set while the store's files may still hold an erased account's
	// registrations. Both change under journalMu (push_erase.go).
	erasures     atomic.Uint64
	eraseUnsaved atomic.Bool

	jobs     chan pushJob
	stop     chan struct{}
	wg       sync.WaitGroup
	ctx      context.Context
	cancel   context.CancelFunc
	stopOnce sync.Once

	delivered, failed, pruned, disabled, coalesced, duplicate atomic.Int64
	rateLimited, dropped, hostLimited, saveFailures           atomic.Int64
}

// NewPushService builds a push service, loading c.StorePath when it exists, and starts its
// delivery workers. A store file that exists but cannot be read whole is an error.
func NewPushService(c PushConfig) (*PushService, error) {
	def := func(v *int, d int) {
		if *v <= 0 {
			*v = d
		}
	}
	deff := func(v *float64, d float64) {
		if *v <= 0 {
			*v = d
		}
	}
	defd := func(v *time.Duration, d time.Duration) {
		if *v <= 0 {
			*v = d
		}
	}
	def(&c.MaxDevicesPerAccount, DefaultPushMaxDevicesPerAccount)
	def(&c.MaxDevices, DefaultPushMaxDevices)
	def(&c.Workers, DefaultPushWorkers)
	def(&c.QueueSize, DefaultPushQueue)
	def(&c.DedupeEntries, DefaultPushDedupeEntries)
	def(&c.CompactEvery, pushCompactEvery)
	deff(&c.DeviceRate, DefaultPushDeviceRate)
	deff(&c.DeviceBurst, DefaultPushDeviceBurst)
	deff(&c.HostRate, DefaultPushHostRate)
	deff(&c.HostBurst, DefaultPushHostBurst)
	if c.NotifySourceRate <= 0 {
		c.NotifySourceRate = max(DefaultPushNotifySourceRate, c.HostRate)
	}
	if c.NotifySourceBurst <= 0 {
		c.NotifySourceBurst = max(DefaultPushNotifySourceBurst, c.HostBurst)
	}
	if c.CoalesceWindow == 0 {
		c.CoalesceWindow = DefaultPushCoalesceWindow
	}
	defd(&c.NeedsYouTTL, DefaultPushNeedsYouTTL)
	defd(&c.BotReplyTTL, DefaultPushBotReplyTTL)
	defd(&c.SendTimeout, DefaultPushSendTimeout)
	defd(&c.SaveEvery, 2*time.Second)
	if c.NeedsYouTTL > MaxPushNeedsYouTTL {
		c.NeedsYouTTL = MaxPushNeedsYouTTL
	}
	if c.BotReplyTTL > MaxPushBotReplyTTL {
		c.BotReplyTTL = MaxPushBotReplyTTL
	}
	if c.MaxDevicesPerAccount > c.MaxDevices {
		c.MaxDevicesPerAccount = c.MaxDevices
	}
	for platform := range c.Providers {
		if platform != PushPlatformIOS && platform != PushPlatformAndroid {
			return nil, fmt.Errorf("relayserver: push provider for unknown platform %q", platform)
		}
	}
	p := &PushService{
		c:          c,
		devices:    map[pushKey]*pushDevice{},
		byAccount:  map[string]map[string]*pushDevice{},
		tombs:      map[pushKey]pushTomb{},
		hosts:      map[string]*pushBucket{},
		srcs:       map[string]*pushBucket{},
		notifySrcs: map[string]*pushBucket{},
		seen:       map[[16]byte]time.Time{},
		jobs:       make(chan pushJob, c.QueueSize),
		stop:       make(chan struct{}),
	}
	p.ctx, p.cancel = context.WithCancel(context.Background())
	if c.StorePath != "" {
		if err := p.removeStaleSnapshots(); err != nil {
			return nil, fmt.Errorf("relayserver: push store %s: %w", c.StorePath, err)
		}
		if err := p.load(); err != nil {
			return nil, err
		}
		// Fold the journal into a fresh snapshot now: this also proves both files are writable.
		p.journalMu.Lock()
		err := p.openJournalIOLocked()
		if err == nil {
			err = p.compactStoreIOLocked()
		}
		p.journalMu.Unlock()
		if err == nil {
			p.seenIOMu.Lock()
			err = p.loadSeen()
			if err == nil {
				err = p.compactSeenIOLocked()
			}
			p.seenIOMu.Unlock()
		}
		if err != nil {
			p.closeFiles()
			return nil, fmt.Errorf("relayserver: push store %s: %w", c.StorePath, err)
		}
	}
	p.startMs = p.now().UnixMilli()
	for i := 0; i < c.Workers; i++ {
		p.wg.Add(1)
		go p.worker()
	}
	p.wg.Add(1)
	go p.background()
	return p, nil
}

func (p *PushService) now() time.Time {
	if p.c.Now != nil {
		return p.c.Now()
	}
	return time.Now()
}

// Enabled reports whether platform has a delivery adapter.
func (p *PushService) Enabled(platform string) bool {
	return p != nil && p.c.Providers[platform] != nil
}

// Stats returns the aggregate counters.
func (p *PushService) Stats() PushStats {
	p.mu.Lock()
	n := int64(len(p.devices))
	p.mu.Unlock()
	return PushStats{
		Registered: n, Delivered: p.delivered.Load(), Failed: p.failed.Load(), Pruned: p.pruned.Load(),
		Disabled: p.disabled.Load(), Coalesced: p.coalesced.Load(), Duplicate: p.duplicate.Load(),
		RateLimited: p.rateLimited.Load(), Dropped: p.dropped.Load(), HostLimited: p.hostLimited.Load(),
		SaveFailures: p.saveFailures.Load(),
	}
}

// Close stops delivery (pending coalesced notifications are dropped), waits for the workers and
// writes the store one last time.
func (p *PushService) Close() error {
	if p == nil {
		return nil
	}
	var err error
	p.stopOnce.Do(func() {
		p.mu.Lock()
		p.closed = true
		for _, d := range p.devices {
			if d.timer != nil {
				d.timer.Stop()
				d.timer = nil
			}
			d.pending = nil
		}
		p.mu.Unlock()
		close(p.stop)
		p.cancel()
		p.wg.Wait()
		if p.c.StorePath != "" {
			p.journalMu.Lock()
			err = p.compactStoreIOLocked()
			if p.journal != nil {
				p.journal.Close()
				p.journal = nil
			}
			p.journalMu.Unlock()

			p.seenIOMu.Lock()
			if p.seenFile != nil {
				p.seenFile.Close()
				p.seenFile = nil
			}
			p.seenIOMu.Unlock()
		}
	})
	return err
}

var (
	errPushHijack      = errors.New("device registered to another key")
	errPushStale       = errors.New("stale timestamp")
	errPushAccountFull = errors.New("too many devices for this account")
	errPushFull        = errors.New("push registry full")
	errPushNotFound    = errors.New("device not registered")
	errPushClosed      = errors.New("push service closed")
	errPushStore       = errors.New("push store write failed")
	errPushErased      = errors.New("an account was erased since the entitlement check")
)

type pushRegistration struct {
	account, device, platform, env, token string
	owner                                 string
	tsMs                                  int64
	erasures                              uint64 // PushService.erasures before the entitlement was checked
}

// register adds or refreshes a registration; it returns the registration time.
func (p *PushService) register(r pushRegistration) (int64, error) {
	now := p.now()
	k := pushKey{r.account, r.device}
	p.journalMu.Lock()
	defer p.journalMu.Unlock()
	if p.erasures.Load() != r.erasures {
		return 0, errPushErased
	}

	p.mu.Lock()
	if p.closed {
		p.mu.Unlock()
		return 0, errPushClosed
	}
	existing := p.devices[k]
	if existing != nil {
		if existing.owner != r.owner {
			p.mu.Unlock()
			return 0, errPushHijack
		}
		if r.tsMs <= existing.lastTs {
			p.mu.Unlock()
			return 0, errPushStale
		}
	} else {
		if t, ok := p.tombs[k]; ok && now.Before(t.until) && r.tsMs <= t.lastTs {
			p.mu.Unlock()
			return 0, errPushStale
		}
		if len(p.byAccount[r.account]) >= p.c.MaxDevicesPerAccount {
			p.mu.Unlock()
			return 0, errPushAccountFull
		}
		if len(p.devices) >= p.c.MaxDevices {
			p.mu.Unlock()
			return 0, errPushFull
		}
	}
	p.mu.Unlock()

	at := now.UnixMilli()
	if err := p.appendJournalIOLocked(pushJournalEntry{
		Op: "put", AccountID: r.account, DeviceID: r.device, Platform: r.platform,
		Environment: r.env, PushToken: r.token, SignPub: rawURLB64.EncodeToString([]byte(r.owner)),
		LastTsMs: r.tsMs, RegisteredAtMs: at,
	}); err != nil {
		return 0, err
	}

	p.mu.Lock()
	if existing != nil {
		existing.platform, existing.env, existing.token, existing.lastTs = r.platform, r.env, r.token, r.tsMs
		existing.registeredMs = at
	} else {
		d := &pushDevice{key: k, platform: r.platform, env: r.env, token: r.token, owner: r.owner, lastTs: r.tsMs, registeredMs: at}
		p.putLocked(d)
	}
	p.mu.Unlock()

	p.maybeCompactStoreIOLocked()
	return at, nil
}

// putLocked installs d, replacing any registration or tombstone for its key.
func (p *PushService) putLocked(d *pushDevice) {
	if old := p.devices[d.key]; old != nil {
		p.dropLocked(old)
	}
	delete(p.tombs, d.key)
	p.devices[d.key] = d
	acct := p.byAccount[d.key.account]
	if acct == nil {
		acct = map[string]*pushDevice{}
		p.byAccount[d.key.account] = acct
	}
	acct[d.key.device] = d
}

// dropLocked removes d from the indexes and stops its coalescing timer.
func (p *PushService) dropLocked(d *pushDevice) {
	if d.timer != nil {
		d.timer.Stop()
		d.timer = nil
	}
	d.pending = nil
	delete(p.devices, d.key)
	if acct := p.byAccount[d.key.account]; acct != nil {
		delete(acct, d.key.device)
		if len(acct) == 0 {
			delete(p.byAccount, d.key.account)
		}
	}
}

// unregister deletes a registration owned by owner.
func (p *PushService) unregister(account, device, owner string, tsMs int64) error {
	now := p.now()
	k := pushKey{account, device}
	p.journalMu.Lock()
	defer p.journalMu.Unlock()

	p.mu.Lock()
	if p.closed {
		p.mu.Unlock()
		return errPushClosed
	}
	d := p.devices[k]
	if d == nil {
		p.mu.Unlock()
		return errPushNotFound
	}
	if d.owner != owner {
		p.mu.Unlock()
		return errPushHijack
	}
	if tsMs <= d.lastTs {
		p.mu.Unlock()
		return errPushStale
	}
	if !p.tombRoomLocked(k, now) {
		p.mu.Unlock()
		return errPushFull
	}
	p.mu.Unlock()

	until := now.Add(pushTombstoneTTL)
	if err := p.appendJournalIOLocked(pushJournalEntry{
		Op: "del", AccountID: account, DeviceID: device, LastTsMs: tsMs, UntilMs: until.UnixMilli(),
	}); err != nil {
		return err
	}

	p.mu.Lock()
	p.dropLocked(d)
	p.tombs[k] = pushTomb{lastTs: tsMs, until: until}
	p.mu.Unlock()

	p.maybeCompactStoreIOLocked()
	return nil
}

// tombRoomLocked reports whether a tombstone for k fits, sweeping expired ones when the table is
// full. Unexpired tombstones are never evicted: they are what stops a replayed register.
func (p *PushService) tombRoomLocked(k pushKey, now time.Time) bool {
	if _, ok := p.tombs[k]; ok || len(p.tombs) < p.c.MaxDevices {
		return true
	}
	for tk, t := range p.tombs {
		if !now.Before(t.until) {
			delete(p.tombs, tk)
		}
	}
	return len(p.tombs) < p.c.MaxDevices
}

// prune removes k when the gateway reported token dead and k still holds that token.
func (p *PushService) prune(k pushKey, token string) {
	p.journalMu.Lock()
	defer p.journalMu.Unlock()

	p.mu.Lock()
	if p.closed {
		p.mu.Unlock()
		return
	}
	d := p.devices[k]
	if d == nil || d.token != token {
		p.mu.Unlock()
		return
	}
	// A pruned device leaves a tombstone with its last timestamp, durably, so its older registers
	// stay refused. Without room for one, or if the journal write fails, the device is kept (its
	// next delivery fails again) rather than forgetting the timestamp.
	now := p.now()
	until := now.Add(pushTombstoneTTL)
	if !p.tombRoomLocked(k, now) {
		p.mu.Unlock()
		p.failed.Add(1)
		return
	}
	lastTs := d.lastTs
	p.mu.Unlock()

	if p.appendJournalIOLocked(pushJournalEntry{
		Op: "del", AccountID: k.account, DeviceID: k.device, LastTsMs: lastTs, UntilMs: until.UnixMilli(),
	}) != nil {
		p.failed.Add(1)
		return
	}

	p.mu.Lock()
	p.dropLocked(d)
	p.tombs[k] = pushTomb{lastTs: lastTs, until: until}
	p.mu.Unlock()

	p.pruned.Add(1)
	p.maybeCompactStoreIOLocked()
}

// allowSource rate-limits register/unregister requests per source address.
func (p *PushService) allowSource(src string) bool {
	now := p.now()
	p.sourceMu.Lock()
	defer p.sourceMu.Unlock()
	return takeKeyed(p.srcs, src, now, 1, 20, maxPushSrcBuckets)
}

// allowNotifySource rate-limits pre-auth notify requests per source address.
func (p *PushService) allowNotifySource(src string) bool {
	now := p.now()
	p.sourceMu.Lock()
	defer p.sourceMu.Unlock()
	return takeKeyed(p.notifySrcs, src, now, p.c.NotifySourceRate, p.c.NotifySourceBurst, maxPushSrcBuckets)
}

// takeKeyed takes one token from m[key], creating it; a full map first drops idle (full)
// buckets, and refuses when every bucket is busy.
func takeKeyed(m map[string]*pushBucket, key string, now time.Time, rate, burst float64, max int) bool {
	b := m[key]
	if b == nil {
		if len(m) >= max {
			for k, v := range m {
				if v.full(now, rate, burst) {
					delete(m, k)
				}
			}
			if len(m) >= max {
				return false
			}
		}
		b = &pushBucket{}
		m[key] = b
	}
	return b.take(now, rate, burst)
}

// PushNotifyResult counts what one notify request did, without naming devices.
type PushNotifyResult struct {
	Accepted    int `json:"accepted"`
	Coalesced   int `json:"coalesced"`
	Duplicate   int `json:"duplicate"`
	RateLimited int `json:"rateLimited"`
	Unavailable int `json:"unavailable"`
}

type pushNotify struct {
	account, eventID, kind         string
	targets                        []string // nil: every device of the account
	ttl                            time.Duration
	badge                          *int
	threadID, botID, environmentID string
	host                           string // raw signing key, for the per-host limit
	// A sealed notify has one envelope per device, and nothing above but account, event, ttl and a clear's badge.
	isSealed bool
	sealed   []PushSealedEnvelope
	withheld []string
}

var (
	errPushHostLimited = errors.New("host rate limited")
	errPushBusy        = errors.New("push dedupe table full")
)

func (p *PushService) dedupeKey(account, eventID, device string) [16]byte {
	h := sha256.New()
	for _, s := range []string{account, eventID, device} {
		h.Write([]byte(s))
		h.Write([]byte{0})
	}
	var k [16]byte
	copy(k[:], h.Sum(nil))
	return k
}

// seenLocked reports whether k was marked within the dedupe TTL.
func (p *PushService) seenLocked(k [16]byte, now time.Time) bool {
	exp, ok := p.seen[k]
	return ok && now.Before(exp)
}

// sweepSeenLocked drops expired dedupe entries from the front of the insertion order. Entries all
// share one TTL, so the order is also expiry order; unexpired entries are never dropped.
func (p *PushService) sweepSeenLocked(now time.Time) {
	n := 0
	for n < len(p.seenOrder) {
		if exp, ok := p.seen[p.seenOrder[n]]; ok && now.Before(exp) {
			break
		}
		delete(p.seen, p.seenOrder[n])
		n++
	}
	if n > 0 {
		p.seenOrder = append(p.seenOrder[:0:0], p.seenOrder[n:]...)
	}
}

// markLocked records k; the caller has checked there is room.
func (p *PushService) markLocked(k [16]byte, now time.Time) {
	if _, ok := p.seen[k]; !ok {
		p.seenOrder = append(p.seenOrder, k)
	}
	p.seen[k] = now.Add(pushDedupeTTL)
}

func (p *PushService) message(n pushNotify) PushMessage {
	if n.kind == PushKindDismiss {
		return PushMessage{Kind: n.kind, EventID: n.eventID, Badge: n.badge, TTL: n.ttl,
			ThreadID: n.threadID, EnvironmentID: n.environmentID}
	}
	m := PushMessage{
		Kind:          n.kind,
		EventID:       n.eventID,
		Title:         pushTitle,
		Badge:         n.badge,
		TTL:           n.ttl,
		ThreadID:      n.threadID,
		BotID:         n.botID,
		EnvironmentID: n.environmentID,
	}
	switch n.kind {
	case PushKindNeedsYou:
		m.Body = pushBodyNeedsYou
	case PushKindTurnCompleted:
		m.Body = pushBodyTurnCompleted
		m.CollapseID = pushTurnCollapseID(n.threadID, n.eventID)
	case PushKindTurnFailed:
		m.Body = pushBodyTurnFailed
		m.CollapseID = pushTurnCollapseID(n.threadID, n.eventID)
	default:
		m.Body = pushBodyBotReply
		m.CollapseID = pushCollapseReply
	}
	return m
}

// notify rings the doorbell for n.account's devices.
func (p *PushService) notify(n pushNotify) (PushNotifyResult, error) {
	res, _, err := p.notifyRoster(n)
	return res, err
}

// notifyRoster is notify, with the roster of a sealed one.
func (p *PushService) notifyRoster(n pushNotify) (PushNotifyResult, pushRoster, error) {
	var res PushNotifyResult
	var roster pushRoster
	now := p.now()
	byDevice := make(map[string]PushMessage, len(n.sealed))
	for _, e := range n.sealed {
		byDevice[e.DeviceID] = sealedMessage(n, e)
	}
	plain := PushMessage{}
	if !n.isSealed {
		plain = p.message(n)
	}
	msg := func(device string) PushMessage {
		if n.isSealed {
			return byDevice[device]
		}
		return plain
	}

	p.seenIOMu.Lock()
	defer p.seenIOMu.Unlock()

	p.mu.Lock()
	if p.closed {
		p.mu.Unlock()
		return res, roster, errPushClosed
	}
	if !takeKeyed(p.hosts, n.host, now, p.c.HostRate, p.c.HostBurst, maxPushHostBuckets) {
		p.mu.Unlock()
		p.hostLimited.Add(1)
		return res, roster, errPushHostLimited
	}
	var devs []*pushDevice
	if n.isSealed {
		roster = p.rosterLocked(n)
		for _, e := range n.sealed {
			if d := p.byAccount[n.account][e.DeviceID]; d != nil {
				devs = append(devs, d)
			}
		}
	} else if n.targets == nil {
		for _, d := range p.byAccount[n.account] {
			devs = append(devs, d)
		}
	} else {
		for _, id := range n.targets {
			if d := p.byAccount[n.account][id]; d != nil {
				devs = append(devs, d)
			} else {
				res.Unavailable++
			}
		}
	}
	// Room for every device's dedupe entry up front, so a request is refused whole or not at all.
	p.sweepSeenLocked(now)
	fresh := 0
	for _, d := range devs {
		if !p.seenLocked(p.dedupeKey(n.account, n.eventID, d.key.device), now) {
			fresh++
		}
	}
	if len(p.seen)+fresh > p.c.DedupeEntries {
		p.mu.Unlock()
		return PushNotifyResult{}, roster, errPushBusy
	}
	// Plan every device first, make the new dedupe entries durable with one write, then act: an
	// acknowledged event stays a duplicate after a crash or restart, whatever its timestamp.
	type step struct {
		d        *pushDevice
		key      [16]byte
		coalesce bool
	}
	var plan []step
	room := cap(p.jobs) - len(p.jobs)
	for _, d := range devs {
		if p.c.Providers[d.platform] == nil {
			res.Unavailable++
			p.disabled.Add(1)
			continue
		}
		dk := p.dedupeKey(n.account, n.eventID, d.key.device)
		if p.seenLocked(dk, now) {
			res.Duplicate++
			p.duplicate.Add(1)
			continue
		}
		if n.kind == PushKindBotReply && p.c.CoalesceWindow > 0 && now.Before(d.coalesceUntil) {
			plan = append(plan, step{d, dk, true})
			continue
		}
		if !d.bucket.take(now, p.c.DeviceRate, p.c.DeviceBurst) {
			res.RateLimited++
			p.rateLimited.Add(1)
			continue
		}
		// Not remembered when the queue has no room: the host may retry the event.
		if room <= 0 {
			res.Unavailable++
			p.dropped.Add(1)
			continue
		}
		room--
		plan = append(plan, step{d, dk, false})
	}
	p.mu.Unlock()

	if len(plan) > 0 {
		keys := make([][16]byte, len(plan))
		for i, st := range plan {
			keys[i] = st.key
		}
		if err := p.appendSeenIOLocked(keys, now.Add(pushDedupeTTL)); err != nil {
			return PushNotifyResult{}, roster, err
		}
	}

	p.mu.Lock()
	for _, st := range plan {
		p.markLocked(st.key, now)
		d := st.d
		if p.closed || p.devices[d.key] != d {
			res.Unavailable++
			continue
		}
		if st.coalesce {
			m := msg(d.key.device)
			d.pending = &m
			if d.timer == nil {
				d.timer = p.armFlushLocked(d, d.coalesceUntil.Sub(now))
			}
			res.Coalesced++
			p.coalesced.Add(1)
			continue
		}
		if !p.enqueueLocked(d, msg(d.key.device)) {
			res.Unavailable++
			continue
		}
		if n.kind == PushKindBotReply && p.c.CoalesceWindow > 0 {
			d.coalesceUntil = now.Add(p.c.CoalesceWindow)
		}
		res.Accepted++
	}
	needCompactSeen := p.c.StorePath != "" && p.seenRecords >= 2*len(p.seen)+p.c.CompactEvery
	p.mu.Unlock()

	if needCompactSeen {
		if err := p.compactSeenIOLocked(); err != nil {
			p.saveFailures.Add(1)
		}
	}
	return res, roster, nil
}

func (p *PushService) enqueueLocked(d *pushDevice, m PushMessage) bool {
	j := pushJob{key: d.key, dev: d, target: PushTarget{Platform: d.platform, Environment: d.env, Token: d.token}, msg: m}
	select {
	case p.jobs <- j:
		return true
	default:
		p.dropped.Add(1)
		return false
	}
}

// armFlushLocked sends d's latest coalesced bot_reply when its window ends.
func (p *PushService) armFlushLocked(d *pushDevice, after time.Duration) *time.Timer {
	k := d.key
	var t *time.Timer
	t = time.AfterFunc(after, func() {
		p.mu.Lock()
		defer p.mu.Unlock()
		cur := p.devices[k]
		if p.closed || cur == nil || cur.timer != t {
			return
		}
		cur.timer = nil
		m := cur.pending
		cur.pending = nil
		if m == nil {
			return
		}
		now := p.now()
		if !cur.bucket.take(now, p.c.DeviceRate, p.c.DeviceBurst) {
			p.rateLimited.Add(1)
			return
		}
		cur.coalesceUntil = now.Add(p.c.CoalesceWindow)
		p.enqueueLocked(cur, *m)
	})
	return t
}

func (p *PushService) worker() {
	defer p.wg.Done()
	for {
		select {
		case <-p.stop:
			return
		case j := <-p.jobs:
			p.deliver(j)
		}
	}
}

func (p *PushService) deliver(j pushJob) {
	prov := p.c.Providers[j.target.Platform]
	if prov == nil {
		p.disabled.Add(1)
		return
	}
	// Queued, then unregistered or erased: the phone no longer asked for it.
	p.mu.Lock()
	registered := p.devices[j.key] == j.dev
	p.mu.Unlock()
	if !registered {
		p.dropped.Add(1)
		return
	}
	ctx, cancel := context.WithTimeout(p.ctx, p.c.SendTimeout)
	out, _ := prov.Send(ctx, j.target, j.msg)
	cancel()
	switch out {
	case PushDelivered:
		p.delivered.Add(1)
	case PushTokenGone:
		p.prune(j.key, j.target.Token)
	default:
		p.failed.Add(1)
	}
}

// background sweeps expired tombstones and dedupe entries and logs aggregate counters.
func (p *PushService) background() {
	defer p.wg.Done()
	t := time.NewTicker(p.c.SaveEvery)
	defer t.Stop()
	var lastLog time.Time
	var last PushStats
	for {
		select {
		case <-p.stop:
			return
		case <-t.C:
		}
		now := p.now()
		p.mu.Lock()
		for k, tb := range p.tombs {
			if !now.Before(tb.until) {
				delete(p.tombs, k)
			}
		}
		p.sweepSeenLocked(now)
		p.mu.Unlock()
		p.retryErase()
		if p.c.Log != nil && now.Sub(lastLog) >= time.Minute {
			st := p.Stats()
			if st != last {
				fmt.Fprintf(p.c.Log, "goat2-pen relay: push registered=%d delivered=%d failed=%d pruned=%d disabled=%d coalesced=%d duplicate=%d rate_limited=%d dropped=%d host_limited=%d\n",
					st.Registered, st.Delivered, st.Failed, st.Pruned, st.Disabled, st.Coalesced, st.Duplicate, st.RateLimited, st.Dropped, st.HostLimited)
				last = st
			}
			lastLog = now
		}
	}
}

// Store file format.
type pushStoreFile struct {
	V          int                  `json:"v"`
	Devices    []pushStoreDevice    `json:"devices"`
	Tombstones []pushStoreTombstone `json:"tombstones"`
}

type pushStoreDevice struct {
	AccountID      string `json:"accountId"`
	DeviceID       string `json:"deviceId"`
	Platform       string `json:"platform"`
	Environment    string `json:"environment"`
	PushToken      string `json:"pushToken"`
	SignPub        string `json:"signPub"`
	LastTsMs       int64  `json:"lastTsMs"`
	RegisteredAtMs int64  `json:"registeredAtMs"`
}

type pushStoreTombstone struct {
	AccountID string `json:"accountId"`
	DeviceID  string `json:"deviceId"`
	LastTsMs  int64  `json:"lastTsMs"`
	UntilMs   int64  `json:"untilMs"`
}

// pushJournalEntry is one line of StorePath+".journal": "put" sets a registration, "del" removes
// it and leaves a tombstone. Each line states the whole new state of its key, so replaying a
// journal over a snapshot that already holds it changes nothing.
type pushJournalEntry struct {
	Op             string `json:"op"`
	AccountID      string `json:"accountId"`
	DeviceID       string `json:"deviceId"`
	Platform       string `json:"platform,omitempty"`
	Environment    string `json:"environment,omitempty"`
	PushToken      string `json:"pushToken,omitempty"`
	SignPub        string `json:"signPub,omitempty"`
	LastTsMs       int64  `json:"lastTsMs"`
	RegisteredAtMs int64  `json:"registeredAtMs,omitempty"`
	UntilMs        int64  `json:"untilMs,omitempty"`
}

func (p *PushService) journalPath() string { return p.c.StorePath + ".journal" }

func (p *PushService) writeAtomic(path string, b []byte) error {
	if p.writeAtomicHook != nil {
		return p.writeAtomicHook(path, b)
	}
	return writeFileAtomic(path, b)
}

func (p *PushService) openJournalIOLocked() error {
	f, err := openStoreFile(p.journalPath())
	if err != nil {
		return err
	}
	if err := f.Chmod(0o600); err != nil {
		f.Close()
		return err
	}
	fi, err := f.Stat()
	if err != nil {
		f.Close()
		return err
	}
	p.journal, p.journalSize = f, fi.Size()
	return nil
}

// openStoreFile opens the journal or the dedupe file for writing at explicit offsets. Not O_APPEND: on Windows an
// append-only handle has no FILE_WRITE_DATA, so the Truncate that rollback and compaction need is denied (#5557).
func openStoreFile(path string) (*os.File, error) {
	return os.OpenFile(path, os.O_WRONLY|os.O_CREATE, 0o600)
}

func (p *PushService) closeFiles() {
	p.journalMu.Lock()
	if p.journal != nil {
		p.journal.Close()
		p.journal = nil
	}
	p.journalMu.Unlock()

	p.seenIOMu.Lock()
	if p.seenFile != nil {
		p.seenFile.Close()
		p.seenFile = nil
	}
	p.seenIOMu.Unlock()
}

// appendJournalIOLocked makes entries durable with one write before the caller applies and acknowledges them. Without a
// store it does nothing; on a write failure the change must not be applied (errPushStore, 503).
func (p *PushService) appendJournalIOLocked(entries ...pushJournalEntry) error {
	if p.c.StorePath == "" {
		return nil
	}
	if p.journalBroken || p.journal == nil {
		return errPushStore
	}
	var b []byte
	for _, e := range entries {
		line, err := json.Marshal(e)
		if err != nil {
			return errPushStore
		}
		b = append(append(b, line...), '\n')
	}
	if _, err := p.journal.WriteAt(b, p.journalSize); err != nil {
		p.rollbackJournalIOLocked()
		return errPushStore
	}
	if err := p.syncIOLocked(p.journal); err != nil {
		p.rollbackJournalIOLocked()
		return errPushStore
	}
	p.journalSize += int64(len(b))
	p.journaled += len(entries)
	return nil
}

// rollbackJournalIOLocked cuts the journal back to its last known-good size after a failed append,
// so a partial record can never swallow a later one. If that fails too, the store refuses changes.
func (p *PushService) rollbackJournalIOLocked() {
	p.saveFailures.Add(1)
	if p.journal.Truncate(p.journalSize) != nil || p.syncIOLocked(p.journal) != nil {
		p.journalBroken = true
	}
}

func (p *PushService) rollbackSeenIOLocked() {
	p.saveFailures.Add(1)
	if p.seenFile.Truncate(p.seenSize) != nil || p.syncIOLocked(p.seenFile) != nil {
		p.seenBroken = true
	}
}

// syncIOLocked flushes the journal or the dedupe file to disk; the caller holds that file's mutex.
func (p *PushService) syncIOLocked(f *os.File) error {
	if p.syncHook != nil {
		return p.syncHook(f)
	}
	return f.Sync()
}

// maybeCompactStoreIOLocked rewrites the snapshot once the journal is long. It runs outside p.mu
// (holding only journalMu) after the change that grew the journal is applied, so the snapshot
// holds it before the journal is emptied without stalling concurrent notify/rate-limit calls.
func (p *PushService) maybeCompactStoreIOLocked() {
	if p.c.StorePath == "" || p.journaled < p.c.CompactEvery {
		return
	}
	if err := p.compactStoreIOLocked(); err != nil {
		// Before the journal is emptied, it still holds every change and compaction is retried at the next entry.
		// A flush that fails after the truncate has marked the journal broken instead: changes are refused until a
		// restart (compactStoreIOLocked).
		p.saveFailures.Add(1)
	}
}

// compactStoreIOLocked snapshots in-memory state briefly under p.mu, then marshals, writes the
// snapshot atomically, and empties the journal completely outside p.mu.
func (p *PushService) compactStoreIOLocked() error {
	p.mu.Lock()
	f := pushStoreFile{
		V:          pushStoreVersion,
		Devices:    make([]pushStoreDevice, 0, len(p.devices)),
		Tombstones: make([]pushStoreTombstone, 0, len(p.tombs)),
	}
	for _, d := range p.devices {
		f.Devices = append(f.Devices, pushStoreDevice{
			AccountID: d.key.account, DeviceID: d.key.device, Platform: d.platform,
			Environment: d.env, PushToken: d.token, SignPub: rawURLB64.EncodeToString([]byte(d.owner)),
			LastTsMs: d.lastTs, RegisteredAtMs: d.registeredMs,
		})
	}
	for k, t := range p.tombs {
		f.Tombstones = append(f.Tombstones, pushStoreTombstone{
			AccountID: k.account, DeviceID: k.device, LastTsMs: t.lastTs,
			UntilMs: t.until.UnixMilli(),
		})
	}
	p.mu.Unlock()

	b, err := json.Marshal(f)
	if err != nil {
		return err
	}
	if err := p.writeAtomic(p.c.StorePath, b); err != nil {
		return err
	}
	if p.journal != nil {
		if err := p.journal.Truncate(0); err != nil {
			return err
		}
		// The journal is empty now, flushed or not: appends write at journalSize.
		p.journalSize = 0
		if err := p.syncIOLocked(p.journal); err != nil {
			// Its length on disk is unknown (empty, or entries the snapshot already holds): refuse changes until a
			// restart replays the snapshot and whatever the journal kept.
			p.journalBroken = true
			return err
		}
	}
	p.journaled = 0
	p.eraseUnsaved.Store(false)
	return nil
}

const pushSeenRecord = 24 // 16-byte dedupe key + 8-byte big-endian expiry (unix ms)

func (p *PushService) seenPath() string { return p.c.StorePath + ".seen" }

func (p *PushService) openSeenIOLocked() error {
	var (
		f   *os.File
		err error
	)
	if p.openSeenHook != nil {
		f, err = p.openSeenHook(p.seenPath())
	} else {
		f, err = openStoreFile(p.seenPath())
	}
	if err != nil {
		return err
	}
	if err := f.Chmod(0o600); err != nil {
		f.Close()
		return err
	}
	fi, err := f.Stat()
	if err != nil {
		f.Close()
		return err
	}
	p.seenFile = f
	p.seenSize = fi.Size()
	p.seenRecords = int(fi.Size() / pushSeenRecord)
	return nil
}

// appendSeenIOLocked makes dedupe entries durable before the notify that adds them is answered.
// If seenFile is nil after a transient reopen failure, it lazily reopens seenPath so the service
// recovers automatically instead of remaining wedged at HTTP 503.
func (p *PushService) appendSeenIOLocked(keys [][16]byte, exp time.Time) error {
	if p.c.StorePath == "" {
		return nil
	}
	if p.seenBroken {
		return errPushStore
	}
	if p.seenFile == nil {
		if err := p.openSeenIOLocked(); err != nil {
			p.saveFailures.Add(1)
			return errPushStore
		}
	}
	b := make([]byte, 0, len(keys)*pushSeenRecord)
	for _, k := range keys {
		b = append(b, k[:]...)
		b = binary.BigEndian.AppendUint64(b, uint64(exp.UnixMilli()))
	}
	if _, err := p.seenFile.WriteAt(b, p.seenSize); err != nil {
		p.rollbackSeenIOLocked()
		return errPushStore
	}
	if err := p.syncIOLocked(p.seenFile); err != nil {
		p.rollbackSeenIOLocked()
		return errPushStore
	}
	p.seenSize += int64(len(b))
	p.seenRecords += len(keys)
	return nil
}

// compactSeenIOLocked snapshots live dedupe entries briefly under p.mu, rewrites the dedupe file
// atomically outside p.mu, and reopens it.
func (p *PushService) compactSeenIOLocked() error {
	p.mu.Lock()
	b := make([]byte, 0, len(p.seenOrder)*pushSeenRecord)
	n := 0
	for _, k := range p.seenOrder {
		exp, ok := p.seen[k]
		if !ok {
			continue
		}
		b = append(b, k[:]...)
		b = binary.BigEndian.AppendUint64(b, uint64(exp.UnixMilli()))
		n++
	}
	p.mu.Unlock()

	// Closed before the replace: Windows refuses to rename over a file a handle still holds open (os.Rename is
	// MoveFileEx, and Go opens files without FILE_SHARE_DELETE). If the write fails, the old file stays on disk and the
	// next append reopens it, as after a failed reopen below.
	if p.seenFile != nil {
		p.seenFile.Close()
		p.seenFile = nil
	}
	if err := p.writeAtomic(p.seenPath(), b); err != nil {
		return err
	}
	if err := p.openSeenIOLocked(); err != nil {
		// Transient reopen failure leaves seenFile == nil (not seenBroken), so subsequent notify
		// calls lazily reopen seenPath once the condition clears.
		return err
	}
	p.seenSize, p.seenRecords = int64(len(b)), n
	return nil
}

// loadSeen restores unexpired dedupe entries; a torn last record (crash mid-append, never
// acknowledged) is dropped.
func (p *PushService) loadSeen() error {
	b, err := readBounded(p.seenPath())
	if errors.Is(err, os.ErrNotExist) {
		return nil
	}
	if err != nil {
		return fmt.Errorf("relayserver: push dedupe file: %w", err)
	}
	now := p.now()
	type ent struct {
		k   [16]byte
		exp time.Time
	}
	var live []ent
	for i := 0; i+pushSeenRecord <= len(b); i += pushSeenRecord {
		var k [16]byte
		copy(k[:], b[i:i+16])
		exp := time.UnixMilli(int64(binary.BigEndian.Uint64(b[i+16 : i+24])))
		if now.Before(exp) {
			live = append(live, ent{k, exp})
		}
	}
	sort.SliceStable(live, func(i, j int) bool { return live[i].exp.Before(live[j].exp) })
	for _, e := range live {
		if _, ok := p.seen[e.k]; !ok {
			p.seenOrder = append(p.seenOrder, e.k)
		}
		if old, ok := p.seen[e.k]; !ok || old.Before(e.exp) {
			p.seen[e.k] = e.exp
		}
	}
	return nil
}

func writeFileAtomic(path string, b []byte) error {
	dir := filepath.Dir(path)
	tmp, err := os.CreateTemp(dir, "."+filepath.Base(path)+".tmp-*")
	if err != nil {
		return err
	}
	name := tmp.Name()
	ok := false
	defer func() {
		if !ok {
			tmp.Close()
			os.Remove(name)
		}
	}()
	if err := tmp.Chmod(0o600); err != nil {
		return err
	}
	if _, err := tmp.Write(b); err != nil {
		return err
	}
	if err := tmp.Sync(); err != nil {
		return err
	}
	if err := tmp.Close(); err != nil {
		return err
	}
	if err := os.Rename(name, path); err != nil {
		return err
	}
	ok = true
	if d, err := os.Open(dir); err == nil {
		d.Sync()
		d.Close()
	}
	return nil
}

func readBounded(path string) ([]byte, error) {
	fh, err := os.Open(path)
	if err != nil {
		return nil, err
	}
	defer fh.Close()
	b, err := io.ReadAll(io.LimitReader(fh, maxPushStoreBytes+1))
	if err != nil {
		return nil, err
	}
	if len(b) > maxPushStoreBytes {
		return nil, errors.New("file too large")
	}
	return b, nil
}

// load reads the snapshot, then replays the journal. A missing file is empty; entries that fail
// validation are skipped, as is a torn last journal line; a snapshot that cannot be parsed is an
// error.
func (p *PushService) load() error {
	now := p.now()
	b, err := readBounded(p.c.StorePath)
	switch {
	case errors.Is(err, os.ErrNotExist):
	case err != nil:
		return fmt.Errorf("relayserver: push store: %w", err)
	default:
		var f pushStoreFile
		if err := json.Unmarshal(b, &f); err != nil {
			return fmt.Errorf("relayserver: push store %s is not valid JSON", p.c.StorePath)
		}
		if f.V != pushStoreVersion {
			return fmt.Errorf("relayserver: push store version %d not supported", f.V)
		}
		for _, d := range f.Devices {
			p.loadPutLocked(pushJournalEntry{Op: "put", AccountID: d.AccountID, DeviceID: d.DeviceID, Platform: d.Platform,
				Environment: d.Environment, PushToken: d.PushToken, SignPub: d.SignPub, LastTsMs: d.LastTsMs,
				RegisteredAtMs: d.RegisteredAtMs})
		}
		for _, t := range f.Tombstones {
			p.loadDelLocked(pushJournalEntry{Op: "del", AccountID: t.AccountID, DeviceID: t.DeviceID, LastTsMs: t.LastTsMs,
				UntilMs: t.UntilMs}, now)
		}
	}
	j, err := readBounded(p.journalPath())
	switch {
	case errors.Is(err, os.ErrNotExist):
		return nil
	case err != nil:
		return fmt.Errorf("relayserver: push journal: %w", err)
	}
	lines := bytes.Split(j, []byte{'\n'})
	for i, line := range lines {
		var e pushJournalEntry
		if len(bytes.TrimSpace(line)) == 0 {
			continue
		}
		if json.Unmarshal(line, &e) != nil {
			// Only the last line may be torn (a crash mid-append, never acknowledged); anything
			// earlier means acknowledged changes may be lost, so refuse to start.
			if i == len(lines)-1 {
				continue
			}
			return fmt.Errorf("relayserver: push journal %s is corrupt", p.journalPath())
		}
		switch e.Op {
		case "put":
			p.loadPutLocked(e)
		case "del":
			p.loadDelLocked(e, now)
		}
	}
	return nil
}

func (p *PushService) loadPutLocked(e pushJournalEntry) {
	owner, err := rawURLB64.DecodeString(e.SignPub)
	if err != nil || len(owner) != 32 || !ValidAccountID(e.AccountID) || !validPushDeviceID(e.DeviceID) ||
		!validPushPlatform(e.Platform) || !validPushEnv(e.Environment) || !validPushToken(e.PushToken) {
		return
	}
	k := pushKey{e.AccountID, e.DeviceID}
	if p.devices[k] == nil && (len(p.byAccount[k.account]) >= p.c.MaxDevicesPerAccount || len(p.devices) >= p.c.MaxDevices) {
		return
	}
	p.putLocked(&pushDevice{key: k, platform: e.Platform, env: e.Environment, token: e.PushToken, owner: string(owner),
		lastTs: e.LastTsMs, registeredMs: e.RegisteredAtMs})
}

func (p *PushService) loadDelLocked(e pushJournalEntry, now time.Time) {
	k := pushKey{e.AccountID, e.DeviceID}
	if d := p.devices[k]; d != nil {
		p.dropLocked(d)
	}
	until := time.UnixMilli(e.UntilMs)
	if now.Before(until) && p.tombRoomLocked(k, now) {
		p.tombs[k] = pushTomb{lastTs: e.LastTsMs, until: until}
	}
}

func validPushDeviceID(id string) bool {
	if len(id) < 1 || len(id) > 128 || strings.Contains(id, "..") {
		return false
	}
	for i := 0; i < len(id); i++ {
		c := id[i]
		if !isASCIIAlphaNum(c) && c != '_' && c != '-' && c != '.' {
			return false
		}
	}
	return true
}

// validPushEventID: 1..=128 of [A-Za-z0-9._:-].
func validPushEventID(id string) bool { return ValidJTI(id) }

func validPushPlatform(s string) bool { return s == PushPlatformIOS || s == PushPlatformAndroid }

func validPushEnv(s string) bool { return s == PushEnvProduction || s == PushEnvSandbox }

// validPushToken: 1..=512 of [A-Za-z0-9._:-] (APNs hex tokens, FCM registration tokens).
func validPushToken(s string) bool {
	if len(s) < 1 || len(s) > 512 {
		return false
	}
	for i := 0; i < len(s); i++ {
		c := s[i]
		if !isASCIIAlphaNum(c) && c != '_' && c != '-' && c != '.' && c != ':' {
			return false
		}
	}
	return true
}
