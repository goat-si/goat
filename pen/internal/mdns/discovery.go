package mdns

import (
	"context"
	"errors"
	"io"
	"net"
	"net/netip"
	"sort"
	"strings"
	"sync"
	"time"
)

const (
	// MaxTTL caps accepted mDNS record TTLs (240s) so an attacker cannot pin
	// cache entries with TTL=0xFFFFFFFF.
	MaxTTL uint32 = 2 * DefaultTTL
	// MaxCachedPeers caps the number of distinct peer entries held by Cache.
	MaxCachedPeers = 256
	// MaxAddrsPerPeer caps the number of IP addresses stored per peer record.
	MaxAddrsPerPeer = 8
	// MaxCapsPerPeer caps the number of capability tokens stored per peer record.
	MaxCapsPerPeer = 16
	// GoodbyeHoldDuration is the RFC 6762 §10.1 1-second hold before evicting
	// a record that received a TTL=0 goodbye packet.
	GoodbyeHoldDuration = 1 * time.Second

	rateLimitMaxSources   = 256
	rateLimitBurst        = 4.0
	rateLimitRefillPerSec = 2.0
	browseRequeryMinGap   = 250 * time.Millisecond
	localPrefixCacheTTL   = 5 * time.Second
)

var (
	ipv4ZeroPrefix   = netip.MustParsePrefix("0.0.0.0/8")
	ipv4Broadcast    = netip.MustParseAddr("255.255.255.255")
	ipv4Metadata     = netip.MustParseAddr("169.254.169.254")
	ipv6Metadata     = netip.MustParseAddr("fd00:ec2::254")
	ipv6LinkLocalPfx = netip.MustParsePrefix("fe80::/10")
)

// IsValidPeerAddr reports whether addr is a safe peer IP address to cache and dial.
// IPv4-mapped IPv6 addresses are unmapped before validation. Unspecified, 0.0.0.0/8,
// loopback, multicast, broadcast, and cloud metadata addresses are rejected.
func IsValidPeerAddr(addr netip.Addr) bool {
	if !addr.IsValid() {
		return false
	}
	addr = addr.WithZone("").Unmap()
	if addr.IsUnspecified() || addr.IsLoopback() || addr.IsMulticast() ||
		addr.IsLinkLocalMulticast() || addr.IsInterfaceLocalMulticast() {
		return false
	}
	if addr.Is4() {
		if ipv4ZeroPrefix.Contains(addr) || addr == ipv4Broadcast || addr == ipv4Metadata {
			return false
		}
		return true
	}
	if addr == ipv6Metadata {
		return false
	}
	return true
}

// isValidSourceIP checks whether a UDP query source IP is structurally valid for
// RFC 6762 §6.7 / §11 handling (loopback is permitted when covered by local prefixes).
func isValidSourceIP(addr netip.Addr) bool {
	if !addr.IsValid() {
		return false
	}
	addr = addr.WithZone("").Unmap()
	if addr.IsUnspecified() || addr.IsMulticast() ||
		addr.IsLinkLocalMulticast() || addr.IsInterfaceLocalMulticast() {
		return false
	}
	if addr.Is4() {
		if ipv4ZeroPrefix.Contains(addr) || addr == ipv4Broadcast || addr == ipv4Metadata {
			return false
		}
		return true
	}
	if addr == ipv6Metadata {
		return false
	}
	return true
}

// Record describes a Pen 2 node advertised or discovered over LAN mDNS.
type Record struct {
	Instance   string
	NodeID     string
	MeshID     string
	HostName   string
	Port       uint16
	Version    string
	Caps       []string
	Addresses  []netip.Addr
	TXT        map[string]string
	TTL        uint32
	ObservedAt time.Time
}

// Clone returns a deep copy of the record.
func (r Record) Clone() Record {
	out := r
	if len(r.Caps) > 0 {
		out.Caps = append([]string(nil), r.Caps...)
	}
	if len(r.Addresses) > 0 {
		out.Addresses = append([]netip.Addr(nil), r.Addresses...)
	}
	if len(r.TXT) > 0 {
		out.TXT = make(map[string]string, len(r.TXT))
		for k, v := range r.TXT {
			out.TXT[k] = v
		}
	}
	return out
}

// ParseResponse extracts Pen 2 peer records for `service` from an mDNS response message.
// Goodbye packets are returned with TTL == 0 so caches can evict the instance immediately.
func ParseResponse(pkt []byte, service string, now time.Time) ([]Record, error) {
	msg, err := DecodeMessage(pkt)
	if err != nil {
		return nil, err
	}
	if !msg.IsResponse() {
		return nil, nil
	}
	if strings.TrimSpace(service) == "" {
		service = ServiceType
	}
	wantSvc := NormalizeName(service)

	all := make([]ResourceRecord, 0, len(msg.Answers)+len(msg.Authorities)+len(msg.Additionals))
	all = append(all, msg.Answers...)
	all = append(all, msg.Authorities...)
	all = append(all, msg.Additionals...)

	type srvEntry struct {
		srv SRVData
		ttl uint32
	}
	type txtEntry struct {
		values []string
		ttl    uint32
	}

	ptrInstances := make(map[string]uint32)
	srvs := make(map[string]srvEntry)
	txts := make(map[string]txtEntry)
	hostAddrs := make(map[string][]netip.Addr)
	hostSawAnyAddr := make(map[string]bool)

	for _, rr := range all {
		name := NormalizeName(rr.Name)
		switch rr.Type {
		case TypePTR:
			if name == wantSvc && rr.Target != "" {
				inst := NormalizeName(rr.Target)
				if prev, ok := ptrInstances[inst]; !ok || rr.TTL < prev {
					ptrInstances[inst] = rr.TTL
				}
			}
		case TypeSRV:
			if rr.SRV != nil && strings.HasSuffix(name, "."+wantSvc) {
				srvs[name] = srvEntry{srv: *rr.SRV, ttl: rr.TTL}
			}
		case TypeTXT:
			if strings.HasSuffix(name, "."+wantSvc) {
				txts[name] = txtEntry{values: rr.TXT, ttl: rr.TTL}
			}
		case TypeA, TypeAAAA:
			if rr.Addr.IsValid() && rr.TTL > 0 {
				hostSawAnyAddr[name] = true
				addr := rr.Addr.WithZone("").Unmap()
				if IsValidPeerAddr(addr) && len(hostAddrs[name]) < MaxAddrsPerPeer && !containsAddr(hostAddrs[name], addr) {
					hostAddrs[name] = append(hostAddrs[name], addr)
				}
			}
		}
	}

	// Collect all matching instance names seen in PTR, SRV, or TXT.
	instanceSet := make(map[string]struct{})
	for inst := range ptrInstances {
		instanceSet[inst] = struct{}{}
	}
	for inst := range srvs {
		instanceSet[inst] = struct{}{}
	}
	for inst := range txts {
		instanceSet[inst] = struct{}{}
	}

	instances := make([]string, 0, len(instanceSet))
	for inst := range instanceSet {
		instances = append(instances, inst)
	}
	sort.Strings(instances)

	records := make([]Record, 0, len(instances))
	for _, fullInst := range instances {
		shortInst := strings.TrimSuffix(fullInst, "."+wantSvc)
		rec := Record{
			Instance:   shortInst,
			ObservedAt: now,
		}

		ttlSet := false
		minTTL := uint32(0)
		applyTTL := func(t uint32) {
			if !ttlSet || t < minTTL {
				minTTL = t
				ttlSet = true
			}
		}

		if ptrTTL, ok := ptrInstances[fullInst]; ok {
			applyTTL(ptrTTL)
		}
		hasSRV := false
		if se, ok := srvs[fullInst]; ok {
			hasSRV = true
			applyTTL(se.ttl)
			rec.HostName = NormalizeName(se.srv.Target)
			rec.Port = se.srv.Port
			if addrs := hostAddrs[rec.HostName]; len(addrs) > 0 {
				rec.Addresses = append([]netip.Addr(nil), addrs...)
			}
		}
		if te, ok := txts[fullInst]; ok {
			applyTTL(te.ttl)
			parseTXTIntoRecord(te.values, &rec)
		}
		if ttlSet {
			if minTTL > MaxTTL {
				minTTL = MaxTTL
			}
			rec.TTL = minTTL
		}

		// If the packet carried A/AAAA records for this host and all of them were invalid,
		// ignore the poisoned non-goodbye address update.
		if rec.TTL > 0 && hasSRV && hostSawAnyAddr[rec.HostName] && len(rec.Addresses) == 0 {
			continue
		}

		// Require either a goodbye (TTL=0) or at least SRV or node metadata.
		if rec.TTL == 0 || rec.Port > 0 || rec.NodeID != "" {
			records = append(records, rec)
		}
	}
	return records, nil
}

func parseTXTIntoRecord(entries []string, rec *Record) {
	if len(entries) == 0 {
		return
	}
	if rec.TXT == nil {
		capHint := min(len(entries), MaxTXTRecords)
		rec.TXT = make(map[string]string, capHint)
	}
	totalBytes := 0
	for _, entry := range entries {
		if len(rec.TXT) >= MaxTXTRecords {
			break
		}
		if totalBytes+len(entry) > MaxTXTBytes {
			break
		}
		k, v, hasEq := strings.Cut(entry, "=")
		if k == "" {
			continue
		}
		totalBytes += len(entry)
		if !hasEq {
			rec.TXT[k] = ""
			continue
		}
		rec.TXT[k] = v
		switch k {
		case "node":
			rec.NodeID = v
		case "mesh":
			rec.MeshID = v
		case "ver":
			rec.Version = v
		case "caps":
			if v == "" {
				rec.Caps = nil
			} else {
				parts := strings.Split(v, ",")
				caps := make([]string, 0, min(len(parts), MaxCapsPerPeer))
				for _, p := range parts {
					if len(caps) >= MaxCapsPerPeer {
						break
					}
					if trimmed := strings.TrimSpace(p); trimmed != "" {
						caps = append(caps, trimmed)
					}
				}
				rec.Caps = caps
			}
		}
	}
}

func containsAddr(list []netip.Addr, target netip.Addr) bool {
	for _, a := range list {
		if a == target {
			return true
		}
	}
	return false
}

type cacheEntry struct {
	rec            Record
	expiresAt      time.Time
	goodbyePending bool
}

// Cache tracks discovered LAN peers with secure keying, bounded memory caps,
// insert-time mesh filtering, TTL expiry, and RFC 6762 §10.1 1-second goodbye hold.
type Cache struct {
	mu            sync.Mutex
	entries       map[string]cacheEntry
	meshFilter    string
	requeryNeeded bool
}

// NewCache creates an empty peer cache.
func NewCache() *Cache {
	return &Cache{
		entries: make(map[string]cacheEntry),
	}
}

// NewCacheWithMeshFilter creates an empty peer cache that admits only records matching meshID.
func NewCacheWithMeshFilter(meshID string) *Cache {
	return &Cache{
		entries:    make(map[string]cacheEntry),
		meshFilter: meshID,
	}
}

// SetMeshFilter updates the cache's insert-time mesh filter. When meshID is non-empty,
// existing cached entries not matching meshID are pruned immediately.
func (c *Cache) SetMeshFilter(meshID string) {
	c.mu.Lock()
	defer c.mu.Unlock()
	c.meshFilter = meshID
	if meshID != "" {
		for k, entry := range c.entries {
			if entry.rec.MeshID != meshID {
				delete(c.entries, k)
			}
		}
	}
}

func cacheKey(rec Record) string {
	if nodeID := strings.TrimSpace(rec.NodeID); nodeID != "" {
		return "node:" + strings.ToLower(nodeID)
	}
	if inst := strings.TrimSpace(rec.Instance); inst != "" {
		return "inst:" + strings.ToLower(inst)
	}
	return ""
}

func sanitizeRecord(rec Record) (Record, bool) {
	out := rec.Clone()
	hadInputAddrs := len(rec.Addresses) > 0
	if hadInputAddrs {
		filtered := make([]netip.Addr, 0, min(len(rec.Addresses), MaxAddrsPerPeer))
		for _, a := range rec.Addresses {
			if len(filtered) >= MaxAddrsPerPeer {
				break
			}
			unmapped := a.WithZone("").Unmap()
			if IsValidPeerAddr(unmapped) && !containsAddr(filtered, unmapped) {
				filtered = append(filtered, unmapped)
			}
		}
		out.Addresses = filtered
	}
	if len(out.Caps) > 0 {
		caps := make([]string, 0, min(len(out.Caps), MaxCapsPerPeer))
		for _, c := range out.Caps {
			if len(caps) >= MaxCapsPerPeer {
				break
			}
			if trimmed := strings.TrimSpace(c); trimmed != "" {
				caps = append(caps, trimmed)
			}
		}
		out.Caps = caps
	}
	if len(out.TXT) > 0 {
		keys := make([]string, 0, len(out.TXT))
		for k := range out.TXT {
			if k != "" {
				keys = append(keys, k)
			}
		}
		sort.Strings(keys)
		capped := make(map[string]string, min(len(keys), MaxTXTRecords))
		totalBytes := 0
		for _, k := range keys {
			if len(capped) >= MaxTXTRecords {
				break
			}
			v := out.TXT[k]
			entryLen := len(k) + len(v)
			if v != "" {
				entryLen++ // '=' separator
			}
			if totalBytes+entryLen > MaxTXTBytes {
				continue
			}
			capped[k] = v
			totalBytes += entryLen
		}
		out.TXT = capped
	}
	return out, hadInputAddrs && len(out.Addresses) == 0
}

func (c *Cache) pruneLocked(now time.Time) int {
	removed := 0
	for k, entry := range c.entries {
		if !now.Before(entry.expiresAt) {
			delete(c.entries, k)
			removed++
		}
	}
	return removed
}

// Upsert inserts, updates, or (when TTL == 0) puts a peer record into RFC 6762 §10.1
// 1-second goodbye hold. Returns true if the cache state changed.
func (c *Cache) Upsert(rec Record, now time.Time) bool {
	key := cacheKey(rec)
	if key == "" {
		return false
	}

	if rec.TTL == 0 {
		c.mu.Lock()
		defer c.mu.Unlock()
		if c.meshFilter != "" && rec.MeshID != "" && rec.MeshID != c.meshFilter {
			return false
		}
		c.pruneLocked(now)
		existing, ok := c.entries[key]
		if !ok {
			return false
		}
		if rec.MeshID != "" && existing.rec.MeshID != "" && rec.MeshID != existing.rec.MeshID {
			return false
		}
		holdExpiry := now.Add(GoodbyeHoldDuration)
		shortened := holdExpiry.Before(existing.expiresAt)
		if shortened {
			existing.expiresAt = holdExpiry
		}
		changed := !existing.goodbyePending || shortened
		existing.goodbyePending = true
		c.entries[key] = existing
		if changed {
			c.requeryNeeded = true
		}
		return changed
	}

	next, allAddrsInvalid := sanitizeRecord(rec)
	if allAddrsInvalid {
		return false
	}
	if next.TTL > MaxTTL {
		next.TTL = MaxTTL
	}

	c.mu.Lock()
	defer c.mu.Unlock()
	// Insert-time mesh filtering BEFORE capacity check so foreign-mesh floods cannot
	// consume the MaxCachedPeers table.
	if c.meshFilter != "" && next.MeshID != c.meshFilter {
		return false
	}
	c.pruneLocked(now)

	// Never allow an empty-NodeID update to overwrite or shadow an existing node-keyed peer
	// that owns the same Instance name.
	if strings.HasPrefix(key, "inst:") {
		instLower := strings.ToLower(strings.TrimSpace(next.Instance))
		for k, e := range c.entries {
			if strings.HasPrefix(k, "node:") && strings.ToLower(strings.TrimSpace(e.rec.Instance)) == instLower {
				return false
			}
		}
	}

	if existing, ok := c.entries[key]; ok {
		if strings.HasPrefix(key, "node:") && existing.rec.MeshID != "" && next.MeshID != "" && next.MeshID != existing.rec.MeshID {
			return false
		}
		if next.Instance == "" {
			next.Instance = existing.rec.Instance
		}
		if next.HostName == "" {
			next.HostName = existing.rec.HostName
		}
		if next.Port == 0 {
			next.Port = existing.rec.Port
		}
		if next.NodeID == "" {
			next.NodeID = existing.rec.NodeID
		}
		if next.MeshID == "" {
			next.MeshID = existing.rec.MeshID
		}
		if next.Version == "" {
			next.Version = existing.rec.Version
		}
		if len(next.Addresses) == 0 && len(existing.rec.Addresses) > 0 {
			next.Addresses = append([]netip.Addr(nil), existing.rec.Addresses...)
		}
	} else if len(c.entries) >= MaxCachedPeers {
		return false
	}

	next.ObservedAt = now
	c.entries[key] = cacheEntry{
		rec:            next,
		expiresAt:      now.Add(time.Duration(next.TTL) * time.Second),
		goodbyePending: false,
	}
	return true
}

// TakeRequeryNeeded reports whether a TTL=0 goodbye put an entry into the
// RFC 6762 §10.1 hold state since the last check, and clears the flag.
func (c *Cache) TakeRequeryNeeded() bool {
	c.mu.Lock()
	defer c.mu.Unlock()
	v := c.requeryNeeded
	c.requeryNeeded = false
	return v
}

// Prune removes expired peers whose expiry elapsed at or before now.
func (c *Cache) Prune(now time.Time) int {
	c.mu.Lock()
	defer c.mu.Unlock()
	return c.pruneLocked(now)
}

// Peers prunes expired entries and returns active peers, optionally filtered by mesh ID.
func (c *Cache) Peers(now time.Time, meshFilter string) []Record {
	c.mu.Lock()
	defer c.mu.Unlock()
	c.pruneLocked(now)

	out := make([]Record, 0, len(c.entries))
	for _, entry := range c.entries {
		if meshFilter != "" && entry.rec.MeshID != meshFilter {
			continue
		}
		out = append(out, entry.rec.Clone())
	}
	sort.Slice(out, func(i, j int) bool {
		if out[i].Instance != out[j].Instance {
			return out[i].Instance < out[j].Instance
		}
		return out[i].NodeID < out[j].NodeID
	})
	return out
}

// Len returns the current number of cached entries without pruning.
func (c *Cache) Len() int {
	c.mu.Lock()
	defer c.mu.Unlock()
	return len(c.entries)
}

// Transport abstracts packet I/O (matching a subset of net.PacketConn) so production
// uses multicast UDP while tests use deterministic in-memory transports.
type Transport interface {
	ReadFrom(p []byte) (n int, addr net.Addr, err error)
	WriteTo(p []byte, addr net.Addr) (n int, err error)
	SetReadDeadline(t time.Time) error
	Close() error
}

// ListenMulticastV4 opens a real IPv4 multicast UDP PacketConn joined to 224.0.0.251:5353.
func ListenMulticastV4(ifi *net.Interface) (*net.UDPConn, *net.UDPAddr, error) {
	group, err := net.ResolveUDPAddr("udp4", MulticastAddrV4)
	if err != nil {
		return nil, nil, err
	}
	conn, err := net.ListenMulticastUDP("udp4", ifi, group)
	if err != nil {
		return nil, nil, err
	}
	return conn, group, nil
}

// MemoryBus is a deterministic in-memory multicast bus for hermetic tests.
type MemoryBus struct {
	mu    sync.Mutex
	peers map[*MemoryTransport]struct{}
}

// NewMemoryBus creates an empty in-memory multicast bus.
func NewMemoryBus() *MemoryBus {
	return &MemoryBus{
		peers: make(map[*MemoryTransport]struct{}),
	}
}

// Join attaches a new endpoint to the bus with a default mDNS label address.
func (b *MemoryBus) Join(label string) *MemoryTransport {
	return b.JoinWithAddr(memoryAddr(label))
}

// JoinWithAddr attaches a new endpoint to the bus with an explicit net.Addr
// (for example, a *net.UDPAddr with an ephemeral port to test unicast replies).
func (b *MemoryBus) JoinWithAddr(addr net.Addr) *MemoryTransport {
	t := &MemoryTransport{
		bus:   b,
		addr:  addr,
		inbox: make(chan memoryPacket, 64),
		done:  make(chan struct{}),
	}
	b.mu.Lock()
	b.peers[t] = struct{}{}
	b.mu.Unlock()
	return t
}

func (b *MemoryBus) sendTo(sender *MemoryTransport, dst net.Addr, payload []byte) {
	b.mu.Lock()
	var unicastTarget *MemoryTransport
	if dst != nil {
		dstKey := dst.Network() + ":" + dst.String()
		for peer := range b.peers {
			if peer == sender || peer.addr == nil {
				continue
			}
			if peer.addr.Network()+":"+peer.addr.String() == dstKey {
				unicastTarget = peer
				break
			}
		}
	}
	var targets []*MemoryTransport
	if unicastTarget != nil {
		targets = []*MemoryTransport{unicastTarget}
	} else {
		targets = make([]*MemoryTransport, 0, len(b.peers))
		for peer := range b.peers {
			if peer == sender {
				continue
			}
			targets = append(targets, peer)
		}
	}
	b.mu.Unlock()

	for _, target := range targets {
		cp := append([]byte(nil), payload...)
		select {
		case target.inbox <- memoryPacket{data: cp, from: sender.addr}:
		default:
		}
	}
}

func (b *MemoryBus) leave(t *MemoryTransport) {
	b.mu.Lock()
	delete(b.peers, t)
	b.mu.Unlock()
}

type memoryAddr string

func (a memoryAddr) Network() string { return "mem" }
func (a memoryAddr) String() string  { return string(a) }

type memoryPacket struct {
	data []byte
	from net.Addr
}

// MemoryTransport is one participant attached to a MemoryBus.
type MemoryTransport struct {
	bus      *MemoryBus
	addr     net.Addr
	inbox    chan memoryPacket
	done     chan struct{}
	mu       sync.Mutex
	deadline time.Time
	closed   bool
}

// LocalAddr returns this endpoint's configured address on the MemoryBus.
func (t *MemoryTransport) LocalAddr() net.Addr {
	return t.addr
}

// ReadFrom blocks until a packet arrives, the read deadline expires, or the transport closes.
func (t *MemoryTransport) ReadFrom(p []byte) (int, net.Addr, error) {
	t.mu.Lock()
	deadline := t.deadline
	closed := t.closed
	t.mu.Unlock()
	if closed {
		return 0, nil, net.ErrClosed
	}

	var timer *time.Timer
	var timeoutCh <-chan time.Time
	if !deadline.IsZero() {
		wait := time.Until(deadline)
		if wait <= 0 {
			return 0, nil, osTimeoutErr{}
		}
		timer = time.NewTimer(wait)
		defer timer.Stop()
		timeoutCh = timer.C
	}

	select {
	case <-t.done:
		return 0, nil, net.ErrClosed
	case <-timeoutCh:
		return 0, nil, osTimeoutErr{}
	case pkt := <-t.inbox:
		n := copy(p, pkt.data)
		return n, pkt.from, nil
	}
}

// WriteTo delivers the packet unicast if dst matches another participant's address on the
// MemoryBus, or broadcasts it to all other participants otherwise.
func (t *MemoryTransport) WriteTo(p []byte, dst net.Addr) (int, error) {
	t.mu.Lock()
	closed := t.closed
	t.mu.Unlock()
	if closed {
		return 0, net.ErrClosed
	}
	t.bus.sendTo(t, dst, p)
	return len(p), nil
}

// SendTo is a convenience wrapper around WriteTo for explicit unicast/multicast sends.
func (t *MemoryTransport) SendTo(p []byte, dst net.Addr) (int, error) {
	return t.WriteTo(p, dst)
}

// SetReadDeadline sets the read deadline for subsequent ReadFrom calls.
func (t *MemoryTransport) SetReadDeadline(dl time.Time) error {
	t.mu.Lock()
	t.deadline = dl
	t.mu.Unlock()
	return nil
}

// Close detaches this participant from the MemoryBus and unblocks pending reads.
func (t *MemoryTransport) Close() error {
	t.mu.Lock()
	if t.closed {
		t.mu.Unlock()
		return nil
	}
	t.closed = true
	close(t.done)
	t.mu.Unlock()
	t.bus.leave(t)
	return nil
}

type osTimeoutErr struct{}

func (osTimeoutErr) Error() string   { return "i/o timeout" }
func (osTimeoutErr) Timeout() bool   { return true }
func (osTimeoutErr) Temporary() bool { return true }

// ErrEmptyInstance is returned when an Advertiser is configured without a non-empty Record.Instance.
var ErrEmptyInstance = errors.New("mdns: advertiser requires non-empty Record.Instance")

// Advertiser announces a local Pen 2 node record and responds to matching mDNS queries.
type Advertiser struct {
	Record             Record
	ServiceType        string
	Transport          Transport
	TargetAddr         net.Addr
	ReannounceInterval time.Duration
	// LocalPrefixes, when non-empty, overrides active host interface subnets for
	// RFC 6762 §6.7 / §11 on-link query source validation (tests).
	LocalPrefixes []netip.Prefix
	// Now, when set, overrides time.Now for query rate limiting (tests).
	Now func() time.Time

	mu      sync.Mutex
	cancel  context.CancelFunc
	stopped chan struct{}
}

type tokenBucket struct {
	tokens   float64
	lastTick time.Time
	lastSeen time.Time
}

func (tb *tokenBucket) allow(now time.Time, burst, refillPerSec float64) bool {
	if tb.lastTick.IsZero() {
		tb.tokens = burst
		tb.lastTick = now
	} else if elapsed := now.Sub(tb.lastTick).Seconds(); elapsed > 0 {
		tb.tokens += elapsed * refillPerSec
		if tb.tokens > burst {
			tb.tokens = burst
		}
		tb.lastTick = now
	}
	tb.lastSeen = now
	if tb.tokens < 1.0 {
		return false
	}
	tb.tokens -= 1.0
	return true
}

type sourceLimiter struct {
	mu         sync.Mutex
	buckets    map[string]*tokenBucket
	mcast      tokenBucket
	maxSources int
	burst      float64
	refill     float64
}

func newSourceLimiter(maxSources int, burst, refill float64) *sourceLimiter {
	return &sourceLimiter{
		buckets:    make(map[string]*tokenBucket),
		maxSources: maxSources,
		burst:      burst,
		refill:     refill,
	}
}

func (l *sourceLimiter) allowSource(key string, now time.Time) bool {
	l.mu.Lock()
	defer l.mu.Unlock()
	if b, ok := l.buckets[key]; ok {
		return b.allow(now, l.burst, l.refill)
	}
	if len(l.buckets) >= l.maxSources {
		var oldestKey string
		var oldestTime time.Time
		first := true
		for k, b := range l.buckets {
			if first || b.lastSeen.Before(oldestTime) {
				oldestKey = k
				oldestTime = b.lastSeen
				first = false
			}
		}
		if oldestKey != "" {
			delete(l.buckets, oldestKey)
		}
	}
	b := &tokenBucket{}
	l.buckets[key] = b
	return b.allow(now, l.burst, l.refill)
}

func (l *sourceLimiter) allowMulticast(now time.Time) bool {
	l.mu.Lock()
	defer l.mu.Unlock()
	return l.mcast.allow(now, l.burst, l.refill)
}

func sourceRateKey(src net.Addr) string {
	if src == nil {
		return "unknown"
	}
	if udp, ok := src.(*net.UDPAddr); ok {
		if ip, ok := netip.AddrFromSlice(udp.IP); ok {
			return ip.WithZone("").Unmap().String()
		}
	}
	if host, _, err := net.SplitHostPort(src.String()); err == nil && host != "" {
		if ip, err := netip.ParseAddr(host); err == nil {
			return ip.WithZone("").Unmap().String()
		}
		return host
	}
	return src.Network() + ":" + src.String()
}

func localInterfacePrefixes() []netip.Prefix {
	ifaces, err := net.Interfaces()
	if err != nil {
		return nil
	}
	var prefixes []netip.Prefix
	for _, ifc := range ifaces {
		if ifc.Flags&net.FlagUp == 0 {
			continue
		}
		addrs, err := ifc.Addrs()
		if err != nil {
			continue
		}
		for _, a := range addrs {
			if p, err := netip.ParsePrefix(a.String()); err == nil {
				prefixes = append(prefixes, p.Masked())
			}
		}
	}
	return prefixes
}

var (
	localPrefixMu       sync.Mutex
	localPrefixCached   []netip.Prefix
	localPrefixCachedAt time.Time
)

func cachedLocalInterfacePrefixes() []netip.Prefix {
	now := time.Now()
	localPrefixMu.Lock()
	defer localPrefixMu.Unlock()
	if !localPrefixCachedAt.IsZero() && now.Sub(localPrefixCachedAt) < localPrefixCacheTTL {
		return localPrefixCached
	}
	localPrefixCached = localInterfacePrefixes()
	localPrefixCachedAt = now
	return localPrefixCached
}

// IsValidOnLinkSource reports whether src is a valid RFC 6762 §6.7 / §11 on-link
// mDNS packet source. Non-UDP test transports (such as MemoryBus) are allowed.
// For *net.UDPAddr, invalid, unspecified, 0.0.0.0/8, multicast, broadcast, and cloud
// metadata IPs are rejected, and the IP must belong to fe80::/10 or one of localPrefixes
// (or active host interface subnets when localPrefixes is empty).
func IsValidOnLinkSource(src net.Addr, localPrefixes []netip.Prefix) bool {
	if src == nil {
		return true
	}
	udp, ok := src.(*net.UDPAddr)
	if !ok {
		return true
	}
	ip, ok := netip.AddrFromSlice(udp.IP)
	if !ok {
		return false
	}
	ip = ip.WithZone("").Unmap()
	if !isValidSourceIP(ip) {
		return false
	}
	if ipv6LinkLocalPfx.Contains(ip) {
		return true
	}
	prefixes := localPrefixes
	if len(prefixes) == 0 {
		prefixes = cachedLocalInterfacePrefixes()
	}
	for _, pfx := range prefixes {
		if pfx.Contains(ip) {
			return true
		}
	}
	return false
}

func (a *Advertiser) now() time.Time {
	if a.Now != nil {
		return a.Now()
	}
	return time.Now()
}

func (a *Advertiser) currentRecord() Record {
	a.mu.Lock()
	rec := a.Record.Clone()
	a.mu.Unlock()
	return rec
}

// Current is a copy of the record the advertiser serves.
func (a *Advertiser) Current() Record { return a.currentRecord() }

func (a *Advertiser) isAllowedSource(src net.Addr) bool {
	return IsValidOnLinkSource(src, a.LocalPrefixes)
}

func isKnownAnswerSuppressed(rec Record, msg *Message, matched []Question, wantSvc, fullInst string) bool {
	if len(msg.Answers) == 0 || len(matched) == 0 {
		return false
	}
	effTTL := rec.TTL
	if effTTL == 0 {
		effTTL = DefaultTTL
	}
	minKnownTTL := effTTL / 2
	var wantPTR, wantSRV, wantTXT bool
	for _, q := range matched {
		switch {
		case q.Type == TypePTR && q.Name == wantSvc:
			wantPTR = true
		case q.Name == fullInst && q.Type == TypeSRV:
			wantSRV = true
		case q.Name == fullInst && q.Type == TypeTXT:
			wantTXT = true
		case q.Name == fullInst:
			wantSRV = true
			wantTXT = true
		}
	}
	if !wantPTR && !wantSRV && !wantTXT {
		return false
	}
	var knownPTR, knownSRV, knownTXT bool
	for _, rr := range msg.Answers {
		if rr.TTL < minKnownTTL {
			continue
		}
		rrName := NormalizeName(rr.Name)
		switch rr.Type {
		case TypePTR:
			if rrName == wantSvc && NormalizeName(rr.Target) == fullInst {
				knownPTR = true
			}
		case TypeSRV:
			if rrName == fullInst && (rr.SRV == nil || rr.SRV.Port == 0 || rr.SRV.Port == rec.Port) {
				knownSRV = true
			}
		case TypeTXT:
			if rrName == fullInst {
				knownTXT = true
			}
		}
	}
	if wantPTR && !knownPTR {
		return false
	}
	if wantSRV && !knownSRV {
		return false
	}
	if wantTXT && !knownTXT {
		return false
	}
	return true
}

// NewAdvertiser validates rec and constructs an Advertiser.
func NewAdvertiser(rec Record, transport Transport, targetAddr net.Addr) (*Advertiser, error) {
	if strings.TrimSpace(rec.Instance) == "" {
		return nil, ErrEmptyInstance
	}
	if transport == nil {
		return nil, errors.New("mdns: advertiser requires a transport")
	}
	return &Advertiser{
		Record:     rec.Clone(),
		Transport:  transport,
		TargetAddr: targetAddr,
	}, nil
}

// SetRecord updates the advertised record at runtime. If the advertiser is running and the
// previous record had a different MeshID or Instance, a TTL=0 goodbye is broadcast for the
// old record before announcing the new record.
func (a *Advertiser) SetRecord(rec Record) error {
	if strings.TrimSpace(rec.Instance) == "" {
		return ErrEmptyInstance
	}
	next := rec.Clone()
	a.mu.Lock()
	old := a.Record.Clone()
	running := a.cancel != nil
	a.Record = next
	a.mu.Unlock()

	if !running {
		return nil
	}
	if strings.TrimSpace(old.Instance) != "" && (old.MeshID != next.MeshID || !strings.EqualFold(old.Instance, next.Instance)) {
		_ = a.goodbyeRecord(old)
	}
	return a.announceRecordTo(next, a.TargetAddr)
}

func (a *Advertiser) replyLegacyUnicast(dst net.Addr, queryID uint16, questions []Question) error {
	rec := a.currentRecord()
	if len(rec.Addresses) == 0 {
		// A record without an address is never sent: the node is not on a network it may advertise on.
		return nil
	}
	ttl := rec.TTL
	if ttl == 0 {
		ttl = DefaultTTL
	}
	pkt, err := BuildLegacyUnicastReply(queryID, questions, rec, a.serviceName(), ttl)
	if err != nil {
		return err
	}
	_, err = a.Transport.WriteTo(pkt, dst)
	return err
}

func (a *Advertiser) announceRecordTo(rec Record, dst net.Addr) error {
	if len(rec.Addresses) == 0 {
		return nil
	}
	ttl := rec.TTL
	if ttl == 0 {
		ttl = DefaultTTL
	}
	svc := a.serviceName()
	pkt, err := BuildAnnouncement(rec, svc, ttl)
	if err != nil {
		return err
	}
	_, err = a.Transport.WriteTo(pkt, dst)
	return err
}

func (a *Advertiser) announceTo(dst net.Addr) error {
	return a.announceRecordTo(a.currentRecord(), dst)
}

// Announce broadcasts a single announcement packet for the configured record.
func (a *Advertiser) Announce() error {
	return a.announceTo(a.TargetAddr)
}

func (a *Advertiser) goodbyeRecord(rec Record) error {
	if len(rec.Addresses) == 0 {
		// Never announced (announceRecordTo), so there is nothing to withdraw.
		return nil
	}
	pkt, err := BuildGoodbye(rec, a.serviceName())
	if err != nil {
		return err
	}
	_, err = a.Transport.WriteTo(pkt, a.TargetAddr)
	return err
}

// Goodbye broadcasts a TTL=0 goodbye packet for the configured record.
func (a *Advertiser) Goodbye() error {
	return a.goodbyeRecord(a.currentRecord())
}

func (a *Advertiser) effectiveReannounceInterval() time.Duration {
	if a.ReannounceInterval > 0 {
		return a.ReannounceInterval
	}
	rec := a.currentRecord()
	ttl := rec.TTL
	if ttl == 0 {
		ttl = DefaultTTL
	}
	interval := time.Duration(ttl) * time.Second / 2
	if interval < time.Second {
		interval = time.Second
	}
	return interval
}

func isUnicastQuerySource(src net.Addr) bool {
	if src == nil {
		return false
	}
	switch addr := src.(type) {
	case *net.UDPAddr:
		return addr.Port != 0 && addr.Port != Port
	case interface{ Port() int }:
		p := addr.Port()
		return p != 0 && p != Port
	default:
		return false
	}
}

// Start sends an initial announcement and responds to incoming PTR queries until ctx or Stop cancels it.
func (a *Advertiser) Start(ctx context.Context) error {
	if a.Transport == nil {
		return errors.New("mdns: advertiser requires a transport")
	}
	a.mu.Lock()
	if strings.TrimSpace(a.Record.Instance) == "" {
		a.mu.Unlock()
		return ErrEmptyInstance
	}
	if a.cancel != nil {
		a.mu.Unlock()
		return errors.New("mdns: advertiser already started")
	}
	a.Record = a.Record.Clone()
	runCtx, cancel := context.WithCancel(ctx)
	done := make(chan struct{})
	a.cancel = cancel
	a.stopped = done
	a.mu.Unlock()

	if err := a.Announce(); err != nil {
		a.mu.Lock()
		a.cancel = nil
		a.stopped = nil
		a.mu.Unlock()
		cancel()
		close(done)
		return err
	}

	go a.serveLoop(runCtx, done)
	return nil
}

func (a *Advertiser) serveLoop(runCtx context.Context, done chan struct{}) {
	defer close(done)
	buf := make([]byte, 4096)
	wantSvc := NormalizeName(a.serviceName())
	reannounceInterval := a.effectiveReannounceInterval()
	nextReannounce := time.Now().Add(reannounceInterval)
	limiter := newSourceLimiter(rateLimitMaxSources, rateLimitBurst, rateLimitRefillPerSec)

	type qKey struct {
		name  string
		qtype uint16
		class uint16
	}

	for {
		select {
		case <-runCtx.Done():
			return
		default:
		}

		nowWall := time.Now()
		if !nowWall.Before(nextReannounce) {
			_ = a.Announce()
			nextReannounce = nowWall.Add(reannounceInterval)
		}

		step := 50 * time.Millisecond
		if until := time.Until(nextReannounce); until > 0 && until < step {
			step = until
		}
		_ = a.Transport.SetReadDeadline(time.Now().Add(step))
		n, src, err := a.Transport.ReadFrom(buf)
		if err != nil {
			var ne net.Error
			if errors.As(err, &ne) && ne.Timeout() {
				continue
			}
			if errors.Is(err, net.ErrClosed) || errors.Is(err, io.EOF) {
				return
			}
			continue
		}
		msg, err := DecodeMessage(buf[:n])
		if err != nil || msg.IsResponse() {
			continue
		}
		if !a.isAllowedSource(src) {
			continue
		}

		rec := a.currentRecord()
		fullInst := FullInstanceName(rec.Instance, wantSvc)

		limit := min(len(msg.Questions), MaxQuestionsPerPacket)
		var matched []Question
		seenQ := make(map[qKey]struct{}, limit)
		for i := 0; i < limit; i++ {
			q := msg.Questions[i]
			qName := NormalizeName(q.Name)
			if (q.Type == TypePTR && qName == wantSvc) || qName == fullInst {
				k := qKey{name: qName, qtype: q.Type, class: q.Class & 0x7FFF}
				if _, dup := seenQ[k]; dup {
					continue
				}
				seenQ[k] = struct{}{}
				matched = append(matched, Question{
					Name:  qName,
					Type:  q.Type,
					Class: q.Class & 0x7FFF,
				})
			}
		}
		if len(matched) == 0 {
			continue
		}

		unicast := isUnicastQuerySource(src)
		if !unicast && isKnownAnswerSuppressed(rec, msg, matched, wantSvc, fullInst) {
			continue
		}

		now := a.now()
		if !limiter.allowSource(sourceRateKey(src), now) {
			continue
		}

		if unicast {
			// RFC 6762 §6.7: legacy/ephemeral-port queriers receive a direct unicast reply
			// echoing query ID + only matching questions (<= MaxQuestionsPerPacket) with TTL capped at 10s.
			_ = a.replyLegacyUnicast(src, msg.Header.ID, matched)
		} else {
			if !limiter.allowMulticast(now) {
				continue
			}
			_ = a.Announce()
		}
	}
}

// Stop stops the responder loop and broadcasts a goodbye (TTL=0) packet.
func (a *Advertiser) Stop() error {
	a.mu.Lock()
	cancel := a.cancel
	done := a.stopped
	a.cancel = nil
	a.stopped = nil
	a.mu.Unlock()

	if cancel != nil {
		cancel()
	}
	if done != nil {
		<-done
	}
	return a.Goodbye()
}

func (a *Advertiser) serviceName() string {
	if strings.TrimSpace(a.ServiceType) == "" {
		return ServiceType
	}
	return a.ServiceType
}

// Browser queries for Pen 2 LAN peers and maintains a Cache of active responses.
type Browser struct {
	ServiceType string
	Transport   Transport
	TargetAddr  net.Addr
	Cache       *Cache
	Now         func() time.Time
	// LocalPrefixes, when non-empty, overrides active host interface subnets for
	// RFC 6762 §11 on-link response source validation (tests).
	LocalPrefixes []netip.Prefix
}

func (b *Browser) localPrefixes() []netip.Prefix {
	return b.LocalPrefixes
}

func (b *Browser) serviceName() string {
	if strings.TrimSpace(b.ServiceType) == "" {
		return ServiceType
	}
	return b.ServiceType
}

func (b *Browser) now() time.Time {
	if b.Now != nil {
		return b.Now()
	}
	return time.Now()
}

func (b *Browser) ensureCache() *Cache {
	if b.Cache == nil {
		b.Cache = NewCache()
	}
	return b.Cache
}

// QueryOnce broadcasts a single mDNS PTR query for the configured service type.
func (b *Browser) QueryOnce() error {
	if b.Transport == nil {
		return errors.New("mdns: browser requires a transport")
	}
	pkt, err := BuildQuery(b.serviceName())
	if err != nil {
		return err
	}
	_, err = b.Transport.WriteTo(pkt, b.TargetAddr)
	return err
}

// Browse sends a PTR query, collects responses until timeout or ctx cancellation,
// updates the cache (including goodbye TTL=0 eviction), and returns matching active peers.
func (b *Browser) Browse(ctx context.Context, timeout time.Duration, meshFilter string) ([]Record, error) {
	if b.Transport == nil {
		return nil, errors.New("mdns: browser requires a transport")
	}
	cache := b.ensureCache()
	if err := b.QueryOnce(); err != nil {
		return nil, err
	}

	deadline := time.Now().Add(timeout)
	buf := make([]byte, 4096)
	svc := b.serviceName()
	var lastRequery time.Time

	for {
		select {
		case <-ctx.Done():
			return cache.Peers(b.now(), meshFilter), ctx.Err()
		default:
		}
		remaining := time.Until(deadline)
		if remaining <= 0 {
			break
		}
		step := remaining
		if step > 50*time.Millisecond {
			step = 50 * time.Millisecond
		}
		_ = b.Transport.SetReadDeadline(time.Now().Add(step))
		n, src, err := b.Transport.ReadFrom(buf)
		if err != nil {
			var ne net.Error
			if errors.As(err, &ne) && ne.Timeout() {
				continue
			}
			if errors.Is(err, net.ErrClosed) || errors.Is(err, io.EOF) {
				break
			}
			continue
		}
		if !IsValidOnLinkSource(src, b.localPrefixes()) {
			continue
		}
		records, err := ParseResponse(buf[:n], svc, b.now())
		if err != nil {
			continue
		}
		now := b.now()
		for _, rec := range records {
			cache.Upsert(rec, now)
		}
		if cache.TakeRequeryNeeded() {
			if lastRequery.IsZero() || time.Since(lastRequery) >= browseRequeryMinGap {
				_ = b.QueryOnce()
				lastRequery = time.Now()
			}
		}
	}

	return cache.Peers(b.now(), meshFilter), nil
}
