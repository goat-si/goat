package daemon

import (
	"context"
	"encoding/binary"
	"errors"
	"io"
	"net"
	"net/netip"
	"slices"
	"sync"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/mdns"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
)

const (
	defaultMDNSBrowseEvery  = 30 * time.Second
	defaultMDNSBrowseWindow = 2 * time.Second
	mdnsPassiveRequeryGap   = 250 * time.Millisecond
	maxDirectCandidateURLs  = 8
)

type mdnsState struct {
	// update serializes record changes (setMDNSRecord), so a goodbye always withdraws the record peers last heard.
	update  sync.Mutex
	mux     *mdnsMux
	adv     *mdns.Advertiser
	browser *mdns.Browser
	cache   *mdns.Cache
	cancel  context.CancelFunc
}

type muxPacket struct {
	data []byte
	from net.Addr
}

type muxTimeoutErr struct{}

func (muxTimeoutErr) Error() string   { return "i/o timeout" }
func (muxTimeoutErr) Timeout() bool   { return true }
func (muxTimeoutErr) Temporary() bool { return true }

type muxEndpoint struct {
	parent   *mdnsMux
	inbox    chan muxPacket
	done     chan struct{}
	mu       sync.Mutex
	deadline time.Time
	closed   bool
}

func newMuxEndpoint(parent *mdnsMux) *muxEndpoint {
	return &muxEndpoint{
		parent: parent,
		inbox:  make(chan muxPacket, 64),
		done:   make(chan struct{}),
	}
}

func (e *muxEndpoint) deliver(data []byte, from net.Addr) {
	select {
	case <-e.done:
		return
	default:
	}
	select {
	case e.inbox <- muxPacket{data: data, from: from}:
	default:
	}
}

func (e *muxEndpoint) ReadFrom(p []byte) (int, net.Addr, error) {
	e.mu.Lock()
	deadline := e.deadline
	closed := e.closed
	e.mu.Unlock()
	if closed {
		return 0, nil, net.ErrClosed
	}

	var timer *time.Timer
	var timeoutCh <-chan time.Time
	if !deadline.IsZero() {
		wait := time.Until(deadline)
		if wait <= 0 {
			return 0, nil, muxTimeoutErr{}
		}
		timer = time.NewTimer(wait)
		defer timer.Stop()
		timeoutCh = timer.C
	}

	select {
	case <-e.done:
		return 0, nil, net.ErrClosed
	case <-timeoutCh:
		return 0, nil, muxTimeoutErr{}
	case pkt := <-e.inbox:
		n := copy(p, pkt.data)
		return n, pkt.from, nil
	}
}

func (e *muxEndpoint) WriteTo(p []byte, addr net.Addr) (int, error) {
	return e.parent.writeTo(p, addr)
}

func (e *muxEndpoint) SetReadDeadline(t time.Time) error {
	e.mu.Lock()
	e.deadline = t
	e.mu.Unlock()
	return nil
}

func (e *muxEndpoint) Close() error {
	e.mu.Lock()
	if e.closed {
		e.mu.Unlock()
		return nil
	}
	e.closed = true
	close(e.done)
	e.mu.Unlock()
	return nil
}

// mdnsMux shares one underlying mDNS transport between the Advertiser (receives
// queries) and Browser (receives responses) using a single reader goroutine.
type mdnsMux struct {
	base       mdns.Transport
	writeMu    sync.Mutex
	baseClosed bool
	adv        *muxEndpoint
	brw        *muxEndpoint
	stopCh     chan struct{}
	done       chan struct{}
	closeOnce  sync.Once
}

func newMDNSMux(base mdns.Transport) *mdnsMux {
	m := &mdnsMux{
		base:   base,
		stopCh: make(chan struct{}),
		done:   make(chan struct{}),
	}
	m.adv = newMuxEndpoint(m)
	m.brw = newMuxEndpoint(m)
	go m.readLoop()
	return m
}

func (m *mdnsMux) writeTo(p []byte, addr net.Addr) (int, error) {
	m.writeMu.Lock()
	defer m.writeMu.Unlock()
	if m.baseClosed {
		return 0, net.ErrClosed
	}
	return m.base.WriteTo(p, addr)
}

func (m *mdnsMux) readLoop() {
	defer close(m.done)
	buf := make([]byte, 4096)
	for {
		select {
		case <-m.stopCh:
			return
		default:
		}
		_ = m.base.SetReadDeadline(time.Now().Add(50 * time.Millisecond))
		n, src, err := m.base.ReadFrom(buf)
		if err != nil {
			var ne net.Error
			if errors.As(err, &ne) && ne.Timeout() {
				continue
			}
			if errors.Is(err, net.ErrClosed) || errors.Is(err, io.EOF) {
				return
			}
			select {
			case <-m.stopCh:
				return
			default:
				continue
			}
		}
		if n < 12 {
			continue
		}
		flags := binary.BigEndian.Uint16(buf[2:4])
		pkt := append([]byte(nil), buf[:n]...)
		if flags&mdns.FlagResponse != 0 {
			m.brw.deliver(pkt, src)
		} else {
			m.adv.deliver(pkt, src)
		}
	}
}

func (m *mdnsMux) Close() error {
	var closeErr error
	m.closeOnce.Do(func() {
		close(m.stopCh)
		_ = m.adv.Close()
		_ = m.brw.Close()
		m.writeMu.Lock()
		m.baseClosed = true
		closeErr = m.base.Close()
		m.writeMu.Unlock()
		<-m.done
	})
	return closeErr
}

func (d *Daemon) mdnsRecord() mdns.Record {
	var port uint16
	if ap, err := netip.ParseAddrPort(d.DirectAddr()); err == nil && ap.Port() > 0 {
		port = ap.Port()
	}

	// LAN addresses first (lanAddrs: the default route's interface first, never a virtual adapter, a tunnel,
	// link-local or an interface without a link, nor one whose self-probe failed), then the Tailscale addresses
	// (tailnetBindIPs).
	ifaces := d.interfaceAddrs()
	var addrs []netip.Addr
	add := func(ip netip.Addr) {
		if len(addrs) < mdns.MaxAddrsPerPeer && mdns.IsValidPeerAddr(ip) && mdnsPrivateAddr(ip) && !slices.Contains(addrs, ip) {
			addrs = append(addrs, ip)
		}
	}
	for _, ip := range d.lanAddrs(ifaces) {
		if port > 0 && d.lanProbeFailed(netip.AddrPortFrom(ip, port)) {
			continue
		}
		add(ip)
	}
	for _, ip := range tailnetBindIPs(ifaces) {
		add(ip)
	}

	caps := []string{"relay"}
	if port > 0 {
		caps = []string{"direct", "relay"}
	}

	meshID := ""
	if m := d.mesh(); m != nil {
		meshID = m.MeshID
	}

	return mdns.Record{
		Instance:  d.nodeID,
		NodeID:    d.nodeID,
		MeshID:    meshID,
		HostName:  d.nodeID + ".local.",
		Port:      port,
		Caps:      caps,
		Addresses: addrs,
		TTL:       mdns.DefaultTTL,
	}
}

var (
	linkLocalV4 = netip.MustParsePrefix("169.254.0.0/16")
	linkLocalV6 = netip.MustParsePrefix("fe80::/10")
)

// mdnsPrivateAddr reports an address the node may advertise on the LAN (owner decision 2026-12-04): RFC 1918,
// link-local, and Tailscale's 100.64.0.0/10 and fd7a:115c:a1e0::/48. A public address is never advertised; a node
// with none of these advertises nothing (mdns.Advertiser sends no record without an address).
func mdnsPrivateAddr(ip netip.Addr) bool {
	ip = ip.WithZone("").Unmap()
	if ip.Is4() {
		return ip.IsPrivate() || linkLocalV4.Contains(ip) || tailscaleV4.Contains(ip)
	}
	return linkLocalV6.Contains(ip) || tailscaleV6.Contains(ip)
}

func (d *Daemon) startMDNS(ctx context.Context) {
	if d.opt.MDNSDisabled {
		return
	}
	var (
		tr     mdns.Transport
		target net.Addr
		err    error
	)
	if d.opt.MDNSTransport != nil {
		tr, target, err = d.opt.MDNSTransport()
	} else {
		var conn *net.UDPConn
		var group *net.UDPAddr
		conn, group, err = mdns.ListenMulticastV4(nil)
		if err == nil {
			tr, target = conn, group
		}
	}
	if err != nil {
		d.opt.Logf("mdns: cannot open multicast transport: %v; continuing without LAN discovery", err)
		return
	}
	if tr == nil {
		return
	}

	mux := newMDNSMux(tr)
	rec := d.mdnsRecord()
	cache := mdns.NewCacheWithMeshFilter(rec.MeshID)
	adv, err := mdns.NewAdvertiser(rec, mux.adv, target)
	if err != nil {
		d.opt.Logf("mdns: advertiser init failed: %v; continuing without LAN discovery", err)
		_ = mux.Close()
		return
	}
	adv.Now = d.now

	mdnsCtx, mdnsCancel := context.WithCancel(context.Background())
	if err := adv.Start(mdnsCtx); err != nil {
		d.opt.Logf("mdns: advertiser start failed: %v; continuing without LAN discovery", err)
		mdnsCancel()
		_ = mux.Close()
		return
	}

	browser := &mdns.Browser{
		Transport:  mux.brw,
		TargetAddr: target,
		Cache:      cache,
		Now:        d.now,
	}

	st := &mdnsState{
		mux:     mux,
		adv:     adv,
		browser: browser,
		cache:   cache,
		cancel:  mdnsCancel,
	}

	d.mdnsMu.Lock()
	d.mdns = st
	d.mdnsMu.Unlock()

	browseEvery := d.opt.MDNSBrowseEvery
	if browseEvery <= 0 {
		browseEvery = defaultMDNSBrowseEvery
	}
	browseWindow := d.opt.MDNSBrowseWindow
	if browseWindow <= 0 {
		browseWindow = defaultMDNSBrowseWindow
	}

	d.spawn(func() { d.mdnsBrowseLoop(mdnsCtx, st, browseEvery, browseWindow) })
}

func (d *Daemon) mdnsBrowseLoop(ctx context.Context, st *mdnsState, browseEvery, browseWindow time.Duration) {
	_, _ = st.browser.Browse(ctx, browseWindow, "")

	buf := make([]byte, 4096)
	var lastRequery time.Time

	for {
		if ctx.Err() != nil {
			return
		}
		nextBrowse := time.Now().Add(browseEvery)
		for time.Now().Before(nextBrowse) {
			if ctx.Err() != nil {
				return
			}
			step := time.Until(nextBrowse)
			if step <= 0 {
				break
			}
			if step > 50*time.Millisecond {
				step = 50 * time.Millisecond
			}
			_ = st.mux.brw.SetReadDeadline(time.Now().Add(step))
			n, src, err := st.mux.brw.ReadFrom(buf)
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
			if !mdns.IsValidOnLinkSource(src, nil) {
				continue
			}
			records, err := mdns.ParseResponse(buf[:n], mdns.ServiceType, d.now())
			if err != nil {
				continue
			}
			now := d.now()
			for _, rec := range records {
				st.cache.Upsert(rec, now)
			}
			if st.cache.TakeRequeryNeeded() {
				if lastRequery.IsZero() || time.Since(lastRequery) >= mdnsPassiveRequeryGap {
					_ = st.browser.QueryOnce()
					lastRequery = time.Now()
				}
			}
		}
		if ctx.Err() != nil {
			return
		}
		// Interface addresses change without the signed addrs record changing (a host that started offline, a move
		// to another LAN): re-check them every browse cycle.
		d.refreshMDNSAddresses(st)
		_, _ = st.browser.Browse(ctx, browseWindow, "")
	}
}

// refreshMDNSAddresses re-advertises this node's mDNS record when its addresses, port or capabilities changed.
func (d *Daemon) refreshMDNSAddresses(st *mdnsState) {
	if st == nil || st.adv == nil {
		return
	}
	d.setMDNSRecord(st, false)
}

// setMDNSRecord is the one path that changes the advertised record (and the cache's mesh filter). It reads the
// node's current record under the update lock, so a slower refresh never applies an older record last. A record that
// loses its last address is withdrawn (goodbye) before it is replaced, since the advertiser sends nothing for an empty
// record; unless force, an unchanged record is left alone.
func (d *Daemon) setMDNSRecord(st *mdnsState, force bool) {
	st.update.Lock()
	defer st.update.Unlock()
	rec := d.mdnsRecord()
	if st.cache != nil {
		st.cache.SetMeshFilter(rec.MeshID)
	}
	old := st.adv.Current()
	if !force && slices.Equal(old.Addresses, rec.Addresses) && old.Port == rec.Port && slices.Equal(old.Caps, rec.Caps) &&
		old.MeshID == rec.MeshID {
		return
	}
	if len(rec.Addresses) == 0 && len(old.Addresses) > 0 {
		_ = st.adv.Goodbye()
	}
	if err := st.adv.SetRecord(rec); err != nil {
		d.opt.Logf("mdns: refresh failed: %v", err)
	}
}

// refreshMDNS updates the insert-time cache mesh filter and re-advertises this node's
// current mDNS record (e.g. after switching meshes or updating direct addresses).
func (d *Daemon) refreshMDNS() {
	d.mdnsMu.Lock()
	st := d.mdns
	d.mdnsMu.Unlock()
	if st == nil {
		return
	}
	if st.adv != nil {
		d.setMDNSRecord(st, true)
	} else if st.cache != nil {
		st.cache.SetMeshFilter(d.mdnsRecord().MeshID)
	}
	if st.browser != nil {
		_ = st.browser.QueryOnce()
	}
}

// startMDNSOnce starts mDNS unless it runs already. Never on Windows (rule 3, docs/design/pen-lan-off.md).
func (d *Daemon) startMDNSOnce(ctx context.Context) {
	if goos == "windows" {
		return
	}
	d.mdnsMu.Lock()
	running := d.mdns != nil
	d.mdnsMu.Unlock()
	if !running {
		d.startMDNS(ctx)
	}
}

// startupMDNS starts mDNS at the start of a run only when the direct listener runs: mDNS advertises that listener, and
// without it LAN discovery is traffic the person never turned on (docs/design/pen-lan-off.md; slice 2b review r1: a
// node started off, which the host never sends direct.set because nothing differs, must not hold UDP 5353).
func (d *Daemon) startupMDNS(ctx context.Context) {
	d.direct.op.Lock()
	defer d.direct.op.Unlock()
	// Tailnet mode never runs LAN discovery: its listeners serve Tailscale addresses only.
	if d.DirectAddr() == "" || d.DirectMode() == DirectModeTailnet || goos == "windows" {
		return
	}
	d.startMDNSOnce(ctx)
}

func (d *Daemon) stopMDNS() {
	d.mdnsMu.Lock()
	st := d.mdns
	d.mdns = nil
	d.mdnsMu.Unlock()
	if st == nil {
		return
	}
	st.cancel()
	_ = st.mux.adv.Close()
	_ = st.adv.Stop()
	_ = st.mux.Close()
}

// MDNSPeers returns active LAN peers discovered via mDNS for this node's current mesh,
// excluding this node itself.
func (d *Daemon) MDNSPeers() []mdns.Record {
	d.mdnsMu.Lock()
	st := d.mdns
	d.mdnsMu.Unlock()
	if st == nil || st.cache == nil {
		return nil
	}
	meshID := ""
	if m := d.mesh(); m != nil {
		meshID = m.MeshID
	}
	peers := st.cache.Peers(d.now(), meshID)
	out := make([]mdns.Record, 0, len(peers))
	for _, rec := range peers {
		if rec.NodeID != "" && rec.NodeID == d.nodeID {
			continue
		}
		if rec.NodeID == "" && rec.Instance == d.nodeID {
			continue
		}
		out = append(out, rec)
	}
	return out
}

// directURLsForMember combines signed member direct URLs with valid LAN endpoints
// discovered via mDNS for m.NodeID in this node's mesh, deduplicated and capped at 8.
func (d *Daemon) directURLsForMember(m mesh.Member) []string {
	base := directURLs(m)
	seen := make(map[string]struct{}, len(base))
	out := make([]string, 0, min(len(base), maxDirectCandidateURLs))
	for _, u := range base {
		if _, dup := seen[u]; dup {
			continue
		}
		seen[u] = struct{}{}
		out = append(out, u)
		if len(out) >= maxDirectCandidateURLs {
			return out
		}
	}
	if m.NodeID == "" {
		return out
	}
	for _, peer := range d.MDNSPeers() {
		if peer.NodeID != m.NodeID || peer.Port == 0 {
			continue
		}
		for _, rawAddr := range peer.Addresses {
			ip := rawAddr.WithZone("").Unmap()
			if !mdns.IsValidPeerAddr(ip) || !dialable(ip) {
				continue
			}
			addrPort := netip.AddrPortFrom(ip, peer.Port).String()
			if !mesh.ValidAddr(addrPort) {
				continue
			}
			u := "ws://" + addrPort
			if _, dup := seen[u]; dup {
				continue
			}
			seen[u] = struct{}{}
			out = append(out, u)
			if len(out) >= maxDirectCandidateURLs {
				return out
			}
		}
	}
	return out
}
