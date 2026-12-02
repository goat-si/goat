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
				addr := rr.Addr.Unmap()
				if !containsAddr(hostAddrs[name], addr) {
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
		if se, ok := srvs[fullInst]; ok {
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
			rec.TTL = minTTL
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
		rec.TXT = make(map[string]string, len(entries))
	}
	for _, entry := range entries {
		k, v, hasEq := strings.Cut(entry, "=")
		if k == "" {
			continue
		}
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
				caps := make([]string, 0, len(parts))
				for _, p := range parts {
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

// Cache tracks discovered LAN peers with deduplication, TTL expiry, and goodbye eviction.
type Cache struct {
	mu      sync.Mutex
	entries map[string]Record
}

// NewCache creates an empty peer cache.
func NewCache() *Cache {
	return &Cache{
		entries: make(map[string]Record),
	}
}

func cacheKey(rec Record) string {
	if rec.Instance != "" {
		return strings.ToLower(rec.Instance)
	}
	return strings.ToLower(rec.NodeID)
}

// Upsert inserts, updates, or (when TTL == 0) evicts a peer record.
// Returns true if the cache state changed.
func (c *Cache) Upsert(rec Record, now time.Time) bool {
	key := cacheKey(rec)
	if key == "" {
		return false
	}
	c.mu.Lock()
	defer c.mu.Unlock()

	if rec.TTL == 0 {
		if _, existed := c.entries[key]; existed {
			delete(c.entries, key)
			return true
		}
		return false
	}

	next := rec.Clone()
	next.ObservedAt = now
	if existing, ok := c.entries[key]; ok {
		// Merge any addresses not present in the new announcement if host matches.
		if next.HostName == "" {
			next.HostName = existing.HostName
		}
		if next.Port == 0 {
			next.Port = existing.Port
		}
		if next.NodeID == "" {
			next.NodeID = existing.NodeID
		}
		if next.MeshID == "" {
			next.MeshID = existing.MeshID
		}
		if next.Version == "" {
			next.Version = existing.Version
		}
		if len(next.Addresses) == 0 && len(existing.Addresses) > 0 {
			next.Addresses = append([]netip.Addr(nil), existing.Addresses...)
		}
	}
	c.entries[key] = next
	return true
}

// Prune removes expired peers whose TTL elapsed at or before now.
func (c *Cache) Prune(now time.Time) int {
	c.mu.Lock()
	defer c.mu.Unlock()

	removed := 0
	for k, rec := range c.entries {
		expiry := rec.ObservedAt.Add(time.Duration(rec.TTL) * time.Second)
		if !now.Before(expiry) {
			delete(c.entries, k)
			removed++
		}
	}
	return removed
}

// Peers prunes expired entries and returns active peers, optionally filtered by mesh ID.
func (c *Cache) Peers(now time.Time, meshFilter string) []Record {
	c.Prune(now)
	c.mu.Lock()
	defer c.mu.Unlock()

	out := make([]Record, 0, len(c.entries))
	for _, rec := range c.entries {
		if meshFilter != "" && rec.MeshID != meshFilter {
			continue
		}
		out = append(out, rec.Clone())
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

	mu      sync.Mutex
	cancel  context.CancelFunc
	stopped chan struct{}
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

func (a *Advertiser) replyLegacyUnicast(dst net.Addr, queryID uint16, questions []Question) error {
	ttl := a.Record.TTL
	if ttl == 0 {
		ttl = DefaultTTL
	}
	pkt, err := BuildLegacyUnicastReply(queryID, questions, a.Record, a.serviceName(), ttl)
	if err != nil {
		return err
	}
	_, err = a.Transport.WriteTo(pkt, dst)
	return err
}

func (a *Advertiser) announceTo(dst net.Addr) error {
	ttl := a.Record.TTL
	if ttl == 0 {
		ttl = DefaultTTL
	}
	svc := a.serviceName()
	pkt, err := BuildAnnouncement(a.Record, svc, ttl)
	if err != nil {
		return err
	}
	_, err = a.Transport.WriteTo(pkt, dst)
	return err
}

// Announce broadcasts a single announcement packet for the configured record.
func (a *Advertiser) Announce() error {
	return a.announceTo(a.TargetAddr)
}

// Goodbye broadcasts a TTL=0 goodbye packet for the configured record.
func (a *Advertiser) Goodbye() error {
	pkt, err := BuildGoodbye(a.Record, a.serviceName())
	if err != nil {
		return err
	}
	_, err = a.Transport.WriteTo(pkt, a.TargetAddr)
	return err
}

func (a *Advertiser) effectiveReannounceInterval() time.Duration {
	if a.ReannounceInterval > 0 {
		return a.ReannounceInterval
	}
	ttl := a.Record.TTL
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
	if strings.TrimSpace(a.Record.Instance) == "" {
		return ErrEmptyInstance
	}
	if a.Transport == nil {
		return errors.New("mdns: advertiser requires a transport")
	}
	a.mu.Lock()
	if a.cancel != nil {
		a.mu.Unlock()
		return errors.New("mdns: advertiser already started")
	}
	runCtx, cancel := context.WithCancel(ctx)
	done := make(chan struct{})
	a.cancel = cancel
	a.stopped = done
	a.mu.Unlock()

	if err := a.Announce(); err != nil {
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
	fullInst := FullInstanceName(a.Record.Instance, wantSvc)
	reannounceInterval := a.effectiveReannounceInterval()
	nextReannounce := time.Now().Add(reannounceInterval)

	for {
		select {
		case <-runCtx.Done():
			return
		default:
		}

		now := time.Now()
		if !now.Before(nextReannounce) {
			_ = a.Announce()
			nextReannounce = now.Add(reannounceInterval)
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
		for _, q := range msg.Questions {
			qName := NormalizeName(q.Name)
			if (q.Type == TypePTR && qName == wantSvc) || qName == fullInst {
				if isUnicastQuerySource(src) {
					// RFC 6762 §6.7: legacy/ephemeral-port queriers receive a direct unicast reply
					// echoing query ID + questions with TTL capped at 10s.
					_ = a.replyLegacyUnicast(src, msg.Header.ID, msg.Questions)
				} else {
					_ = a.Announce()
				}
				break
			}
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
		n, _, err := b.Transport.ReadFrom(buf)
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
		records, err := ParseResponse(buf[:n], svc, b.now())
		if err != nil {
			continue
		}
		now := b.now()
		for _, rec := range records {
			cache.Upsert(rec, now)
		}
	}

	return cache.Peers(b.now(), meshFilter), nil
}
