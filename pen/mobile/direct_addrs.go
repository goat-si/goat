package mobile

import (
	"context"
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"sync"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/directaddrs"
	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/relays"
	"github.com/goat-si/goat/apps/pen/internal/session"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

const (
	// directCacheTTL is how long a node's answer stays usable without a new one.
	directCacheTTL = 7 * 24 * time.Hour
	// directCacheMaxNodes bounds the in-memory cache; the entry fetched longest ago leaves first.
	directCacheMaxNodes = 256
	// directCachePersistMaxNodes bounds the durable v1 file so older 32-cap readers never evict
	// surplus entries in memory only (which could resurrect a forgotten node across a rollback/upgrade).
	directCachePersistMaxNodes = 32
	// Only a successful, authenticated empty answer earns this longer gap.
	directEmptyCooldown = 5 * time.Minute
	// directRefreshGap is the least time between two asks of one node (a burst of opens asks once).
	directRefreshGap = 30 * time.Second
	// directRefreshAge is the age after which a session that won directly asks again (addresses may have grown).
	directRefreshAge = 24 * time.Hour
	// directFetchTimeoutMs bounds one ask.
	directFetchTimeoutMs = 10000
	// directLoadWait bounds how long a dial's read of a cache that is still reading its file (LoadDirectAddrCache)
	// waits for it: the file usually reads in a few milliseconds, and slow storage must not hold a dial.
	directLoadWait = 300 * time.Millisecond
)

// FetchDirectAddrs asks node for its direct candidates over a session authenticated with node's Noise key (contract
// "Direct addresses", v1.5) and returns those this phone can dial, as newline-separated canonical candidates
// (NodeFromHints' rules). A node older than 1.5, or one that does not list this phone, refuses with 4401: the phone
// keeps its relays. What comes back is a hint only; every dial on it still runs the Noise handshake with node's key.
func FetchDirectAddrs(id *Identity, node *Node, timeoutMs int) (string, error) {
	addrs, err := fetchDirectAddrs(id, node, timeoutMs)
	if err != nil {
		return "", err
	}
	return strings.Join(addrs, "\n"), nil
}

func fetchDirectAddrs(id *Identity, node *Node, timeoutMs int) ([]string, error) {
	addrs, _, err := fetchDirectAnswer(id, node, timeoutMs)
	return addrs, err
}

func fetchDirectAnswer(id *Identity, node *Node, timeoutMs int) ([]string, []string, error) {
	if timeoutMs <= 0 {
		timeoutMs = directFetchTimeoutMs
	}
	ctx, cancel := context.WithTimeout(context.Background(), time.Duration(timeoutMs)*time.Millisecond)
	defer cancel()
	sec, _, err := openSecure(ctx, id, node, session.KindSession, nil, session.Payload{V: 1, Stream: directaddrs.Stream})
	if err != nil {
		return nil, nil, err
	}
	defer sec.Close(wire.CodeNormal)
	rec, err := sec.Recv(ctx)
	if err != nil {
		return nil, nil, err
	}
	got, offered, err := directaddrs.DecodeWithRelays(rec)
	if err != nil {
		return nil, nil, err
	}
	out := []string{}
	seen := map[string]bool{}
	for _, a := range got {
		canon, err := parseDirectCandidate(a)
		if err != nil || seen[canon] {
			continue
		}
		seen[canon] = true
		out = append(out, canon)
	}
	return out, relays.Allowed(offered), nil
}

// DirectAddrCache keeps, per paired node, the direct candidates the node itself told this phone (FetchDirectAddrs),
// so the next dial can race them beside LAN discovery's hints and the relays. Entries are bound to the node's Noise
// key, live at most 7 days, are at most 256, and stay on this phone (optionally in one file).
//
// Observe drives it after every dial: a session a relay won although cached candidates were in the race drops the
// node's entry (they were stale) and asks the node again in the background; a refusal from the node (4401: this phone
// is no longer listed) forgets the node. Forget and Clear are for unpairing.
type DirectAddrCache struct {
	path string
	now  func() time.Time
	// writeFile stores data at path atomically, or removes the file when data is nil (writeDirectFile; tests replace it).
	writeFile func(path string, data []byte) error
	// fetch asks a node (fetchDirectAddrs; tests replace it).
	fetch       func(*Identity, *Node, int) ([]string, error)
	fetchAnswer func(*Identity, *Node, int) ([]string, []string, error)

	mu       sync.Mutex
	entries  map[string]directEntry
	epoch    int64 // raised by Forget and Clear: a dial or ask started before is not taken
	inflight map[string]askHold
	lastAsk  map[string]askHistory
	askSeq   uint64 // numbers each refresh reservation (askHold.seq)
	// Per-node generations for the dial tokens other transports hold (DialToken): clearGen is raised by Clear,
	// nodeGen[node] by every forget of that node (unpair or refusal). Unlike epoch, forgetting one node leaves the
	// tokens of the others current.
	clearGen int64
	nodeGen  map[string]int64
	// inc names this cache instance in its tokens and reservations, so none of them is ever taken by another instance
	// (the bridge replaces its memory-only cache once the app names the file).
	inc     uint64
	wg      sync.WaitGroup
	saveSeq uint64 // counts the changes the file must take, under mu
	// While the file is still being read (LoadDirectAddrCache): loading is set, touched names the nodes this run
	// changed or dropped and cleared records a Clear, so the read never brings back what this run removed or replaced.
	loading bool
	touched map[string]bool
	cleared bool

	// The file is written outside mu, so the reads every dial makes never wait for storage: one write at a time
	// (fileMu), each writing the entries as they are when it runs, and none when a later write already covered its
	// change. Writes a dial's read or result causes run in the background (persistLater, counted by persists).
	fileMu   sync.Mutex
	wroteSeq uint64
	persists sync.WaitGroup
	// loaded is closed once the file has been read; writes wait for it, so they never replace a file not yet read.
	loaded chan struct{}
}

// Negative hints live only in the bounded, in-memory refresh history.
type askHistory struct {
	at                   time.Time
	emptyKey, emptyPhone string
}

func (h askHistory) cooling(now time.Time, key, phone string) bool {
	return h.emptyKey != "" && h.emptyKey == key && h.emptyPhone == phone && now.Sub(h.at) < directEmptyCooldown
}

type directEntry struct {
	Node   string   `json:"node"`
	Key    string   `json:"key"`
	Addrs  []string `json:"addrs"`
	Relays []string `json:"relays,omitempty"`
	At     int64    `json:"at"`
	// RelaysAt is when the node last told Relays (ms): relays expire 7 days after it, whatever later answers without
	// relays did to At (contract "Relay refresh").
	RelaysAt int64 `json:"relaysAt,omitempty"`
	// Phone is the phone Noise key (ident.B64) the answer came through, when known: the node's refusal of another phone
	// key (an account's retired key) does not forget what this one learned. Older files have none.
	Phone string `json:"phone,omitempty"`
	// dialAt is when the dial that learned the answer began (Unix ms; this run only): the sign-out forget
	// (ForgetStoredBefore) also drops an answer that arrived after its cutoff for a dial begun before it.
	dialAt int64
}

type directFile struct {
	V     int           `json:"v"`
	Nodes []directEntry `json:"nodes"`
}

// NewDirectAddrCache makes a cache. With a path it keeps its entries in that file (written atomically, mode 0600, and
// removed when the cache becomes empty) and starts from what the file holds; a file that cannot be read starts it
// empty, since every entry is only a hint. With an empty path it lives in memory only.
func NewDirectAddrCache(path string) *DirectAddrCache {
	c := newDirectAddrCache(path)
	c.entries = readDirectFile(path, c.now())
	c.evictLocked()
	close(c.loaded)
	return c
}

// LoadDirectAddrCache is NewDirectAddrCache that returns at once and reads the file in the background, for a
// caller that must not wait for storage (the native module while it is created). A read (Hints, RelayHints, Len)
// waits for the file up to directLoadWait and then answers from what it has. What this run stored, dropped, forgot or
// cleared before the file was read wins over the file, and the file is written again once it has been read.
// Its name must not start with NewDirectAddrCache: gomobile turns every such function into a Java constructor, and two
// DirectAddrCache(String) constructors fail the Android bind (javac "constructor is already defined").
func LoadDirectAddrCache(path string) *DirectAddrCache {
	c := newDirectAddrCache(path)
	if path == "" {
		close(c.loaded)
		return c
	}
	c.loading, c.touched = true, map[string]bool{}
	now := c.now
	go func() {
		defer close(c.loaded)
		stored := readDirectFile(path, now())
		c.mu.Lock()
		defer c.mu.Unlock()
		for k, e := range stored {
			if _, ok := c.entries[k]; !ok && !c.cleared && !c.touched[k] {
				c.entries[k] = e
			}
		}
		c.evictLocked()
		c.loading, c.touched, c.cleared = false, nil, false
	}()
	return c
}

func newDirectAddrCache(path string) *DirectAddrCache {
	return &DirectAddrCache{path: path, now: time.Now, writeFile: writeDirectFile, fetchAnswer: fetchDirectAnswer,
		entries: map[string]directEntry{}, inflight: map[string]askHold{}, lastAsk: map[string]askHistory{},
		nodeGen: map[string]int64{}, inc: cacheIncarnations.Add(1), loaded: make(chan struct{})}
}

// waitLoaded returns once the file has been read, or after limit.
func (c *DirectAddrCache) waitLoaded(limit time.Duration) {
	select {
	case <-c.loaded:
		return
	default:
	}
	t := time.NewTimer(limit)
	defer t.Stop()
	select {
	case <-c.loaded:
	case <-t.C:
	}
}

// readDirectFile returns the valid entries the file at path holds (none when it is missing or unreadable).
func readDirectFile(path string, now time.Time) map[string]directEntry {
	entries := map[string]directEntry{}
	if path == "" {
		return entries
	}
	b, err := os.ReadFile(path)
	if err != nil {
		return entries
	}
	var f directFile
	if json.Unmarshal(b, &f) != nil || f.V != 1 {
		return entries
	}
	for _, e := range f.Nodes {
		if e, ok := validEntry(e, now); ok {
			entries[e.Node] = e
		}
	}
	return entries
}

// validEntry keeps a stored entry only when every field is well formed and it is neither expired nor from the future.
func validEntry(e directEntry, now time.Time) (directEntry, bool) {
	if e.Relays = relays.Allowed(e.Relays); !fresh(e.RelaysAt, now) {
		e.Relays, e.RelaysAt = nil, 0
	}
	if !ident.ValidNodeID(e.Node) || len(e.Addrs) == 0 && len(e.Relays) == 0 || len(e.Addrs) > maxDirectCandidates {
		return e, false
	}
	if _, err := ident.DecodeKey(e.Key); err != nil {
		return e, false
	}
	if _, err := ident.DecodeKey(e.Phone); e.Phone != "" && err != nil {
		e.Phone = ""
	}
	if !fresh(e.At, now) {
		return e, false
	}
	for _, a := range e.Addrs {
		if canon, err := parseDirectCandidate(a); err != nil || canon != a {
			return e, false
		}
	}
	return e, true
}

// fresh reports a cache time (ms) that is neither expired (directCacheTTL) nor from the future.
func fresh(ms int64, now time.Time) bool {
	at := time.UnixMilli(ms)
	return ms != 0 && now.Sub(at) < directCacheTTL && !at.After(now.Add(time.Minute))
}

// RelayHints returns the authenticated, allowlisted relay hints for this node and key.
func (c *DirectAddrCache) RelayHints(nodeID, noisePub string) string {
	c.waitLoaded(directLoadWait)
	c.mu.Lock()
	change := c.evictAndMarkLocked()
	e, ok := c.entries[nodeID]
	c.mu.Unlock()
	c.persistLater(change)
	if !ok || e.Key != noisePub {
		return ""
	}
	return strings.Join(e.Relays, "\n")
}

// DialRelays is the relay list for a dial to the node: the relays the node itself told this phone (RelayHints, contract
// "Relay refresh") first, then saved (newline-separated, the pairing QR's), each origin once (the QR's wss://host and
// the node's https://host are one relay), so a host that moved relays is raced on its current one from the start.
func (c *DirectAddrCache) DialRelays(nodeID, noisePub, saved string) string {
	var out []string
	seen := map[string]bool{}
	for _, u := range append(parseLines(c.RelayHints(nodeID, noisePub)), parseLines(saved)...) {
		if k := wire.RelayKey(u); !seen[k] {
			seen[k] = true
			out = append(out, u)
		}
	}
	return strings.Join(out, "\n")
}

// markLocked records a change the file must take and returns its number for persist (0 without a file).
func (c *DirectAddrCache) markLocked() uint64 {
	if c.path == "" {
		return 0
	}
	c.saveSeq++
	return c.saveSeq
}

// touchLocked keeps the file's entry for nodeID from coming back when the file is read after this change.
func (c *DirectAddrCache) touchLocked(nodeID string) {
	if c.loading {
		c.touched[nodeID] = true
	}
}

// encodeLocked is the file's content for the entries (nil: remove the file).
// Durable v1 files keep at most directCachePersistMaxNodes newest entries for rollback safety.
func (c *DirectAddrCache) encodeLocked() ([]byte, error) {
	if len(c.entries) == 0 {
		return nil, nil
	}
	nodes := make([]directEntry, 0, len(c.entries))
	for _, e := range c.entries {
		nodes = append(nodes, e)
	}
	if len(nodes) > directCachePersistMaxNodes {
		slices.SortFunc(nodes, func(a, b directEntry) int {
			if a.At != b.At {
				if a.At > b.At {
					return -1
				}
				return 1
			}
			return strings.Compare(a.Node, b.Node)
		})
		nodes = nodes[:directCachePersistMaxNodes]
	}
	slices.SortFunc(nodes, func(a, b directEntry) int { return strings.Compare(a.Node, b.Node) })
	return json.Marshal(directFile{V: 1, Nodes: nodes})
}

// evictAndMarkLocked drops expired entries and returns the change for the file when that dropped anything.
func (c *DirectAddrCache) evictAndMarkLocked() uint64 {
	if c.evictLocked() {
		return c.markLocked()
	}
	return 0
}

// persist writes the entries to the file for change, outside mu (best effort: a cache that cannot be written still
// works in memory). It writes them as they are when it runs, after the file was read, so a later change or what the
// read merged is never lost to an earlier write; a change a later write already covered writes nothing.
func (c *DirectAddrCache) persist(change uint64) {
	if change == 0 {
		return
	}
	<-c.loaded
	c.fileMu.Lock()
	defer c.fileMu.Unlock()
	if change <= c.wroteSeq {
		return
	}
	c.mu.Lock()
	upTo := c.saveSeq
	data, err := c.encodeLocked()
	c.mu.Unlock()
	if err != nil {
		return
	}
	c.wroteSeq = upTo
	_ = c.writeFile(c.path, data)
}

// persistLater is persist in the background, for a dial's read or result: a dial never waits for storage.
func (c *DirectAddrCache) persistLater(change uint64) {
	if change == 0 {
		return
	}
	c.persists.Add(1)
	go func() {
		defer c.persists.Done()
		c.persist(change)
	}()
}

// writeDirectFile writes data to path atomically with mode 0600 (a temp file renamed over it), or removes path when
// data is nil.
func writeDirectFile(path string, data []byte) error {
	if data == nil {
		return os.Remove(path)
	}
	tmp, err := os.CreateTemp(filepath.Dir(path), ".direct-addrs-*")
	if err != nil {
		return err
	}
	_, werr := tmp.Write(data)
	cerr := tmp.Close()
	if werr != nil || cerr != nil || os.Chmod(tmp.Name(), 0o600) != nil || os.Rename(tmp.Name(), path) != nil {
		os.Remove(tmp.Name())
		return errors.New("mobile: direct address cache not written")
	}
	return nil
}

// evictLocked drops expired entries and then, past the bound, the ones fetched longest ago.
func (c *DirectAddrCache) evictLocked() bool {
	changed := false
	now := c.now()
	for k, e := range c.entries {
		if len(e.Relays) > 0 && now.Sub(time.UnixMilli(e.RelaysAt)) >= directCacheTTL {
			e.Relays, e.RelaysAt = nil, 0
			c.entries[k] = e
			changed = true
		}
		if now.Sub(time.UnixMilli(e.At)) >= directCacheTTL || len(e.Addrs) == 0 && len(e.Relays) == 0 {
			delete(c.entries, k)
			changed = true
		}
	}
	for len(c.entries) > directCacheMaxNodes {
		oldest := ""
		for k, e := range c.entries {
			if oldest == "" || e.At < c.entries[oldest].At || e.At == c.entries[oldest].At && k < oldest {
				oldest = k
			}
		}
		delete(c.entries, oldest)
		changed = true
	}
	return changed
}

// Hints returns the node's cached candidates, one per line, when they were told by the node with Noise key noisePub
// and have not expired; otherwise "".
func (c *DirectAddrCache) Hints(nodeID, noisePub string) string {
	c.waitLoaded(directLoadWait)
	c.mu.Lock()
	change := c.evictAndMarkLocked()
	e, ok := c.entries[nodeID]
	c.mu.Unlock()
	c.persistLater(change)
	if !ok || e.Key != noisePub {
		return ""
	}
	return strings.Join(e.Addrs, "\n")
}

// Len is the number of nodes with usable entries.
func (c *DirectAddrCache) Len() int {
	c.waitLoaded(directLoadWait)
	c.mu.Lock()
	change := c.evictAndMarkLocked()
	n := len(c.entries)
	c.mu.Unlock()
	c.persistLater(change)
	return n
}

// Forget drops a node's entry (the phone unpaired it, or the node refused this phone) and writes the file; an ask in
// flight is not stored.
func (c *DirectAddrCache) Forget(nodeID string) {
	c.persist(c.forget(nodeID))
}

// forget is Forget without the file write; it returns the change for persist.
func (c *DirectAddrCache) forget(nodeID string) uint64 {
	c.mu.Lock()
	defer c.mu.Unlock()
	return c.forgetLocked(nodeID)
}

// forgetLocked is forget under mu.
func (c *DirectAddrCache) forgetLocked(nodeID string) uint64 {
	c.epoch++
	c.bumpNodeLocked(nodeID)
	c.touchLocked(nodeID)
	if _, ok := c.entries[nodeID]; ok || c.loading {
		delete(c.entries, nodeID)
		return c.markLocked()
	}
	return 0
}

// Clear drops every entry and removes the file; asks in flight are not stored.
func (c *DirectAddrCache) Clear() {
	c.mu.Lock()
	c.epoch++
	c.clearGen++
	for node, h := range c.lastAsk {
		c.lastAsk[node] = askHistory{at: h.at}
	}
	c.nodeGen = map[string]int64{}
	c.entries = map[string]directEntry{}
	if c.loading {
		c.cleared = true
	}
	change := c.markLocked()
	c.mu.Unlock()
	c.persist(change)
}

// Epoch is the cache's generation, raised by every Forget and Clear. Read it before a dial and pass it to ObserveDial,
// so a dial that was under way while the phone unpaired a node cannot fill the cache again.
func (c *DirectAddrCache) Epoch() int64 {
	c.mu.Lock()
	defer c.mu.Unlock()
	return c.epoch
}

// Observe is ObserveDial for a dial that started at the current epoch.
func (c *DirectAddrCache) Observe(id *Identity, node *Node, path string, closeCode int) {
	c.ObserveDial(c.Epoch(), id, node, path, closeCode)
}

// ObserveDialResult is ObserveDial for a Dial's result: path is the winning path ("" when err is set) and err the
// Dial's error. The node's "unregistered" answer (ErrNotRegistered, contract v1.15: GOAT there quit, crashed, is
// updating or restarting) passes, so it keeps what the node told this phone; every other 4401 forgets it as before.
func (c *DirectAddrCache) ObserveDialResult(epoch int64, id *Identity, node *Node, path string, err error) {
	code := RelayCloseCode(err)
	if errors.Is(err, ErrNotRegistered) {
		code = 0
	}
	c.ObserveDial(epoch, id, node, path, code)
}

// ObserveDial records how a dial to node ended: epoch is Epoch() read before the dial, path the winning path
// (Stream.Path(), "" when the dial failed) and closeCode the failure's relay close code (RelayCloseCode). A dial that
// began before a Forget or Clear changes nothing but its own 4401 forget. It never blocks on the network: an ask runs
// in the background, at most one per node at a time and one per node every 30 s.
func (c *DirectAddrCache) ObserveDial(epoch int64, id *Identity, node *Node, path string, closeCode int) {
	c.observeDial(epoch, 0, id, node, path, closeCode)
}

// observeDial is ObserveDial for a dial begun at dialAt (Unix ms; 0: when its ask is reserved).
func (c *DirectAddrCache) observeDial(epoch, dialAt int64, id *Identity, node *Node, path string, closeCode int) {
	if c == nil || node == nil {
		return
	}
	key := ident.B64.EncodeToString(node.noisePub)
	switch path {
	case "":
		if closeCode == CloseCodeNotAdmitted {
			c.persistLater(c.forget(node.nodeID))
		}
		return
	case relay.DirectLabel:
		c.mu.Lock()
		e, ok := c.entries[node.nodeID]
		fresh := ok && e.Key == key && c.now().Sub(time.UnixMilli(e.At)) < directRefreshAge
		stale := epoch != c.epoch
		c.mu.Unlock()
		if fresh || stale {
			return
		}
	default:
		direct, _ := node.paths()
		if !c.dropRaced(epoch, node.nodeID, direct) {
			return
		}
		if id != nil {
			c.mu.Lock()
			cooling := c.lastAsk[node.nodeID].cooling(c.now(), key, id.NoisePub())
			c.mu.Unlock()
			if cooling {
				return
			}
		}
	}
	if id != nil {
		c.askLater(epoch, dialAt, id, node, key)
	}
}

// dropRaced drops a node's entry when any of its candidates was in a race that a relay won; it reports false (and
// does nothing) for a dial that began before a Forget or Clear.
func (c *DirectAddrCache) dropRaced(epoch int64, nodeID string, raced []string) bool {
	c.mu.Lock()
	if epoch != c.epoch {
		c.mu.Unlock()
		return false
	}
	e, ok := c.entries[nodeID]
	if !ok {
		c.mu.Unlock()
		return true
	}
	for _, a := range e.Addrs {
		if slices.Contains(raced, a) {
			e.Addrs = nil
			if len(e.Relays) == 0 {
				delete(c.entries, nodeID)
			} else {
				c.entries[nodeID] = e
			}
			c.touchLocked(nodeID)
			change := c.markLocked()
			c.mu.Unlock()
			c.persistLater(change)
			return true
		}
	}
	c.mu.Unlock()
	return true
}

func (c *DirectAddrCache) askLater(epoch, dialAt int64, id *Identity, node *Node, key string) {
	c.mu.Lock()
	now := c.now()
	if dialAt == 0 {
		dialAt = now.UnixMilli()
	}
	if epoch != c.epoch {
		c.mu.Unlock()
		return
	}
	seq, ok := c.reserveAskLocked(node.nodeID, now)
	if !ok {
		c.mu.Unlock()
		return
	}
	c.wg.Add(1)
	c.mu.Unlock()
	go func() {
		defer c.wg.Done()
		var addrs, offered []string
		var err error
		if c.fetch != nil {
			addrs, err = c.fetch(id, node, directFetchTimeoutMs)
		} else {
			addrs, offered, err = c.fetchAnswer(id, node, directFetchTimeoutMs)
		}
		c.persist(c.storeAnswer(epoch, seq, dialAt, node, key, id.NoisePub(), addrs, offered, err))
	}()
}

// storeAnswer records a node's answer to askLater (reservation seq) and returns the change for persist (0: nothing to
// write). An answer whose reservation is no longer the node's active one (it outlived askHoldFor and another ask took
// the node) is dropped.
func (c *DirectAddrCache) storeAnswer(epoch int64, seq uint64, dialAt int64, node *Node, key, phone string, addrs, offered []string, err error) uint64 {
	c.mu.Lock()
	defer c.mu.Unlock()
	if !c.releaseAskLocked(node.nodeID, seq) || err != nil || epoch != c.epoch {
		// No answer (an older node, a refusal, no path): the phone stays on what it has.
		return 0
	}
	return c.applyAnswerLocked(node.nodeID, key, phone, dialAt, addrs, offered)
}

// applyAnswerLocked stores a node's authenticated answer (canonical candidates, offered relays) for key, as learned
// through phone key phone by a dial begun at dialAt, and returns the change for persist. An answer without relays keeps the relays the node told
// earlier for the same key, with their own age; an answer without candidates and relays drops the node's entry.
func (c *DirectAddrCache) applyAnswerLocked(nodeID, key, phone string, dialAt int64, addrs, offered []string) uint64 {
	now := c.now()
	if len(addrs) == 0 {
		c.lastAsk[nodeID] = askHistory{at: now, emptyKey: key, emptyPhone: phone}
	}
	relaysAt := now.UnixMilli()
	if offered = relays.Allowed(offered); len(offered) == 0 {
		// No relays in this answer: keep what the node told earlier, with its own age.
		relaysAt = 0
		if old, ok := c.entries[nodeID]; ok && old.Key == key {
			offered, relaysAt = old.Relays, old.RelaysAt
		}
	}
	if len(addrs) == 0 && len(offered) == 0 {
		c.touchLocked(nodeID)
		if _, ok := c.entries[nodeID]; ok || c.loading {
			delete(c.entries, nodeID)
			return c.markLocked()
		}
		return 0
	}
	if len(addrs) > maxDirectCandidates {
		addrs = addrs[:maxDirectCandidates]
	}
	c.entries[nodeID] = directEntry{Node: nodeID, Key: key, Addrs: addrs, Relays: offered, At: now.UnixMilli(),
		RelaysAt: relaysAt, Phone: phone, dialAt: dialAt}
	c.touchLocked(nodeID)
	c.evictLocked()
	return c.markLocked()
}

// wait returns when no ask and no background write is in flight (tests).
func (c *DirectAddrCache) wait() {
	c.wg.Wait()
	c.persists.Wait()
}

// maxAskTimes bounds lastAsk.
const maxAskTimes = 4 * directCacheMaxNodes

// pruneAsksLocked keeps lastAsk under its bound before one more node is added: asks past their respective gaps go first (they
// no longer hold anything back), then, only if more than maxAskTimes nodes were asked within one gap, the oldest.
func (c *DirectAddrCache) pruneAsksLocked(now time.Time) {
	if len(c.lastAsk) < maxAskTimes {
		return
	}
	for k, t := range c.lastAsk {
		if now.Sub(t.at) >= directRefreshGap && (t.emptyKey == "" || now.Sub(t.at) >= directEmptyCooldown) {
			delete(c.lastAsk, k)
		}
	}
	for len(c.lastAsk) >= maxAskTimes {
		oldest := ""
		for k, t := range c.lastAsk {
			if oldest == "" || t.at.Before(c.lastAsk[oldest].at) {
				oldest = k
			}
		}
		delete(c.lastAsk, oldest)
	}
}
