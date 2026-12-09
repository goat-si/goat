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
	// directCacheMaxNodes bounds the cache; the entry fetched longest ago leaves first.
	directCacheMaxNodes = 32
	// directRefreshGap is the least time between two asks of one node (a burst of opens asks once).
	directRefreshGap = 30 * time.Second
	// directRefreshAge is the age after which a session that won directly asks again (addresses may have grown).
	directRefreshAge = 24 * time.Hour
	// directFetchTimeoutMs bounds one ask.
	directFetchTimeoutMs = 10000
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
// key, live at most 7 days, are at most 32, and stay on this phone (optionally in one file).
//
// Observe drives it after every dial: a session a relay won although cached candidates were in the race drops the
// node's entry (they were stale) and asks the node again in the background; a refusal from the node (4401: this phone
// is no longer listed) forgets the node. Forget and Clear are for unpairing.
type DirectAddrCache struct {
	path string
	now  func() time.Time
	// fetch asks a node (fetchDirectAddrs; tests replace it).
	fetch       func(*Identity, *Node, int) ([]string, error)
	fetchAnswer func(*Identity, *Node, int) ([]string, []string, error)

	mu       sync.Mutex
	entries  map[string]directEntry
	epoch    int64 // raised by Forget and Clear: a dial or ask started before is not taken
	inflight map[string]bool
	lastAsk  map[string]time.Time
	wg       sync.WaitGroup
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
}

type directFile struct {
	V     int           `json:"v"`
	Nodes []directEntry `json:"nodes"`
}

// NewDirectAddrCache makes a cache. With a path it keeps its entries in that file (written atomically, mode 0600, and
// removed when the cache becomes empty) and starts from what the file holds; a file that cannot be read starts it
// empty, since every entry is only a hint. With an empty path it lives in memory only.
func NewDirectAddrCache(path string) *DirectAddrCache {
	c := &DirectAddrCache{path: path, now: time.Now, fetchAnswer: fetchDirectAnswer, entries: map[string]directEntry{},
		inflight: map[string]bool{}, lastAsk: map[string]time.Time{}}
	c.load()
	return c
}

func (c *DirectAddrCache) load() {
	if c.path == "" {
		return
	}
	b, err := os.ReadFile(c.path)
	if err != nil {
		return
	}
	var f directFile
	if json.Unmarshal(b, &f) != nil || f.V != 1 {
		return
	}
	now := c.now()
	for _, e := range f.Nodes {
		if e, ok := validEntry(e, now); ok {
			c.entries[e.Node] = e
		}
	}
	c.evictLocked()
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
	c.mu.Lock()
	defer c.mu.Unlock()
	if c.evictLocked() {
		c.saveLocked()
	}
	e, ok := c.entries[nodeID]
	if !ok || e.Key != noisePub {
		return ""
	}
	return strings.Join(e.Relays, "\n")
}

// DialRelays is the relay list for a dial to the node: the relays the node itself told this phone (RelayHints, contract
// "Relay refresh") first, then saved (newline-separated, the pairing QR's), each once (a trailing slash ignored), so a
// host that moved relays is raced on its current one from the start.
func (c *DirectAddrCache) DialRelays(nodeID, noisePub, saved string) string {
	var out []string
	seen := map[string]bool{}
	for _, u := range append(parseLines(c.RelayHints(nodeID, noisePub)), parseLines(saved)...) {
		if k := strings.TrimRight(u, "/"); !seen[k] {
			seen[k] = true
			out = append(out, u)
		}
	}
	return strings.Join(out, "\n")
}

// saveLocked writes the entries to the file (best effort: a cache that cannot be written still works in memory).
func (c *DirectAddrCache) saveLocked() {
	if c.path == "" {
		return
	}
	if len(c.entries) == 0 {
		os.Remove(c.path)
		return
	}
	f := directFile{V: 1}
	for _, e := range c.entries {
		f.Nodes = append(f.Nodes, e)
	}
	slices.SortFunc(f.Nodes, func(a, b directEntry) int { return strings.Compare(a.Node, b.Node) })
	b, err := json.Marshal(f)
	if err != nil {
		return
	}
	tmp, err := os.CreateTemp(filepath.Dir(c.path), ".direct-addrs-*")
	if err != nil {
		return
	}
	_, werr := tmp.Write(b)
	cerr := tmp.Close()
	if werr != nil || cerr != nil || os.Chmod(tmp.Name(), 0o600) != nil || os.Rename(tmp.Name(), c.path) != nil {
		os.Remove(tmp.Name())
	}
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
	c.mu.Lock()
	defer c.mu.Unlock()
	if c.evictLocked() {
		c.saveLocked()
	}
	e, ok := c.entries[nodeID]
	if !ok || e.Key != noisePub {
		return ""
	}
	return strings.Join(e.Addrs, "\n")
}

// Len is the number of nodes with usable entries.
func (c *DirectAddrCache) Len() int {
	c.mu.Lock()
	defer c.mu.Unlock()
	if c.evictLocked() {
		c.saveLocked()
	}
	return len(c.entries)
}

// Forget drops a node's entry (the phone unpaired it, or the node refused this phone); an ask in flight is not stored.
func (c *DirectAddrCache) Forget(nodeID string) {
	c.mu.Lock()
	defer c.mu.Unlock()
	c.epoch++
	if _, ok := c.entries[nodeID]; ok {
		delete(c.entries, nodeID)
		c.saveLocked()
	}
}

// Clear drops every entry and removes the file; asks in flight are not stored.
func (c *DirectAddrCache) Clear() {
	c.mu.Lock()
	defer c.mu.Unlock()
	c.epoch++
	c.entries = map[string]directEntry{}
	c.saveLocked()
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
	if c == nil || node == nil {
		return
	}
	key := ident.B64.EncodeToString(node.noisePub)
	switch path {
	case "":
		if closeCode == CloseCodeNotAdmitted {
			c.Forget(node.nodeID)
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
	}
	if id != nil {
		c.askLater(epoch, id, node, key)
	}
}

// dropRaced drops a node's entry when any of its candidates was in a race that a relay won; it reports false (and
// does nothing) for a dial that began before a Forget or Clear.
func (c *DirectAddrCache) dropRaced(epoch int64, nodeID string, raced []string) bool {
	c.mu.Lock()
	defer c.mu.Unlock()
	if epoch != c.epoch {
		return false
	}
	e, ok := c.entries[nodeID]
	if !ok {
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
			c.saveLocked()
			return true
		}
	}
	return true
}

func (c *DirectAddrCache) askLater(epoch int64, id *Identity, node *Node, key string) {
	c.mu.Lock()
	now := c.now()
	if epoch != c.epoch || c.inflight[node.nodeID] || now.Sub(c.lastAsk[node.nodeID]) < directRefreshGap {
		c.mu.Unlock()
		return
	}
	c.pruneAsksLocked(now)
	c.inflight[node.nodeID] = true
	c.lastAsk[node.nodeID] = now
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
		c.mu.Lock()
		defer c.mu.Unlock()
		delete(c.inflight, node.nodeID)
		if err != nil || epoch != c.epoch {
			// No answer (an older node, a refusal, no path): the phone stays on what it has.
			return
		}
		now := c.now()
		relaysAt := now.UnixMilli()
		if offered = relays.Allowed(offered); len(offered) == 0 {
			// No relays in this answer: keep what the node told earlier, with its own age.
			relaysAt = 0
			if old, ok := c.entries[node.nodeID]; ok && old.Key == key {
				offered, relaysAt = old.Relays, old.RelaysAt
			}
		}
		if len(addrs) == 0 && len(offered) == 0 {
			if _, ok := c.entries[node.nodeID]; ok {
				delete(c.entries, node.nodeID)
				c.saveLocked()
			}
			return
		}
		if len(addrs) > maxDirectCandidates {
			addrs = addrs[:maxDirectCandidates]
		}
		c.entries[node.nodeID] = directEntry{Node: node.nodeID, Key: key, Addrs: addrs, Relays: offered, At: now.UnixMilli(),
			RelaysAt: relaysAt}
		c.evictLocked()
		c.saveLocked()
	}()
}

// wait returns when no ask is in flight (tests).
func (c *DirectAddrCache) wait() { c.wg.Wait() }

// maxAskTimes bounds lastAsk.
const maxAskTimes = 4 * directCacheMaxNodes

// pruneAsksLocked keeps lastAsk under its bound before one more node is added: asks older than the gap go first (they
// no longer hold anything back), then, only if more than maxAskTimes nodes were asked within one gap, the oldest.
func (c *DirectAddrCache) pruneAsksLocked(now time.Time) {
	if len(c.lastAsk) < maxAskTimes {
		return
	}
	for k, t := range c.lastAsk {
		if now.Sub(t) >= directRefreshGap {
			delete(c.lastAsk, k)
		}
	}
	for len(c.lastAsk) >= maxAskTimes {
		oldest := ""
		for k, t := range c.lastAsk {
			if oldest == "" || t.Before(c.lastAsk[oldest]) {
				oldest = k
			}
		}
		delete(c.lastAsk, oldest)
	}
}
