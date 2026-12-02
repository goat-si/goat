package mdns

import (
	"context"
	"encoding/binary"
	"errors"
	"fmt"
	"net"
	"net/netip"
	"strings"
	"sync/atomic"
	"testing"
	"time"
)

func TestQueryEncodeDecodeRoundTrip(t *testing.T) {
	pkt, err := BuildQuery(ServiceType)
	if err != nil {
		t.Fatalf("BuildQuery: %v", err)
	}
	msg, err := DecodeMessage(pkt)
	if err != nil {
		t.Fatalf("DecodeMessage: %v", err)
	}
	if msg.IsResponse() {
		t.Fatalf("expected query, got response")
	}
	if len(msg.Questions) != 1 {
		t.Fatalf("expected 1 question, got %d", len(msg.Questions))
	}
	q := msg.Questions[0]
	if q.Name != ServiceType || q.Type != TypePTR || q.Class != ClassIN {
		t.Fatalf("unexpected question: %+v", q)
	}
}

func TestAnnouncementAndGoodbyeRoundTrip(t *testing.T) {
	rec := Record{
		Instance: "studio-a",
		NodeID:   "aaaaaaaaaaaaaaaaaaaaaaaaaa",
		MeshID:   "mmmmmmmmmmmmmmmmmmmmmmmmmm",
		HostName: "studio-a.local.",
		Port:     42420,
		Version:  "2.0.0",
		Caps:     []string{"direct", "relay"},
		Addresses: []netip.Addr{
			netip.MustParseAddr("192.168.1.42"),
			netip.MustParseAddr("fe80::1"),
		},
		TXT: map[string]string{"role": "workstation"},
		TTL: 120,
	}

	pkt, err := BuildAnnouncement(rec, ServiceType, rec.TTL)
	if err != nil {
		t.Fatalf("BuildAnnouncement: %v", err)
	}

	now := time.Date(2026, 12, 2, 1, 0, 0, 0, time.UTC)
	got, err := ParseResponse(pkt, ServiceType, now)
	if err != nil {
		t.Fatalf("ParseResponse: %v", err)
	}
	if len(got) != 1 {
		t.Fatalf("expected 1 record, got %d", len(got))
	}
	p := got[0]
	if p.Instance != "studio-a" || p.NodeID != rec.NodeID || p.MeshID != rec.MeshID {
		t.Fatalf("identity mismatch: %+v", p)
	}
	if p.HostName != "studio-a.local." || p.Port != 42420 || p.Version != "2.0.0" {
		t.Fatalf("endpoint mismatch: %+v", p)
	}
	if p.TTL != 120 {
		t.Fatalf("expected TTL 120, got %d", p.TTL)
	}
	if len(p.Caps) != 2 || p.Caps[0] != "direct" || p.Caps[1] != "relay" {
		t.Fatalf("caps mismatch: %v", p.Caps)
	}
	if p.TXT["role"] != "workstation" {
		t.Fatalf("extra TXT missing: %v", p.TXT)
	}
	if len(p.Addresses) != 2 {
		t.Fatalf("expected 2 addresses, got %v", p.Addresses)
	}

	goodbyePkt, err := BuildGoodbye(rec, ServiceType)
	if err != nil {
		t.Fatalf("BuildGoodbye: %v", err)
	}
	gone, err := ParseResponse(goodbyePkt, ServiceType, now)
	if err != nil {
		t.Fatalf("ParseResponse goodbye: %v", err)
	}
	if len(gone) != 1 || gone[0].TTL != 0 || gone[0].Instance != "studio-a" {
		t.Fatalf("unexpected goodbye decode: %+v", gone)
	}
}

func TestDecodeCompressedDNSNames(t *testing.T) {
	// Construct a valid compressed response manually:
	// Header: 1 answer (PTR), 1 additional (SRV using pointer to PTR target & host)
	var pkt []byte
	hdr := make([]byte, 12)
	binary.BigEndian.PutUint16(hdr[2:4], FlagResponse|FlagAuth)
	binary.BigEndian.PutUint16(hdr[6:8], 1)   // ANCount = 1
	binary.BigEndian.PutUint16(hdr[10:12], 1) // ARCount = 1
	pkt = append(pkt, hdr...)

	// Answer 1 at offset 12: name = _pen._tcp.local.
	svcOffset := len(pkt)
	svcWire, err := EncodeName(ServiceType)
	if err != nil {
		t.Fatal(err)
	}
	pkt = append(pkt, svcWire...)
	pkt = binary.BigEndian.AppendUint16(pkt, TypePTR)
	pkt = binary.BigEndian.AppendUint16(pkt, ClassIN)
	pkt = binary.BigEndian.AppendUint32(pkt, 120)
	// PTR RDATA: "node1" + pointer to svcOffset
	ptrRDataStart := len(pkt) + 2
	ptrRData := append([]byte{5}, []byte("node1")...)
	ptrRData = binary.BigEndian.AppendUint16(ptrRData, uint16(0xC000|svcOffset))
	pkt = binary.BigEndian.AppendUint16(pkt, uint16(len(ptrRData)))
	pkt = append(pkt, ptrRData...)

	// Additional 1: name = pointer to ptrRDataStart ("node1._pen._tcp.local.")
	pkt = binary.BigEndian.AppendUint16(pkt, uint16(0xC000|ptrRDataStart))
	pkt = binary.BigEndian.AppendUint16(pkt, TypeSRV)
	pkt = binary.BigEndian.AppendUint16(pkt, ClassCacheFlush)
	pkt = binary.BigEndian.AppendUint32(pkt, 120)
	// SRV RDATA: priority=0, weight=0, port=7777, target="box" + pointer to "local." inside svcWire
	localOffset := svcOffset + 5 + 5 // "_pen" (5 bytes) + "_tcp" (5 bytes)
	srvRData := make([]byte, 6)
	binary.BigEndian.PutUint16(srvRData[4:6], 7777)
	srvRData = append(srvRData, 3, 'b', 'o', 'x')
	srvRData = binary.BigEndian.AppendUint16(srvRData, uint16(0xC000|localOffset))
	pkt = binary.BigEndian.AppendUint16(pkt, uint16(len(srvRData)))
	pkt = append(pkt, srvRData...)

	recs, err := ParseResponse(pkt, ServiceType, time.Now())
	if err != nil {
		t.Fatalf("ParseResponse compressed: %v", err)
	}
	if len(recs) != 1 {
		t.Fatalf("expected 1 record, got %d", len(recs))
	}
	if recs[0].Instance != "node1" || recs[0].HostName != "box.local." || recs[0].Port != 7777 {
		t.Fatalf("unexpected compressed decode: %+v", recs[0])
	}
}

func TestMalformedPacketsRejected(t *testing.T) {
	cases := []struct {
		name string
		pkt  []byte
		want error
	}{
		{
			name: "short header",
			pkt:  []byte{0, 1, 2},
			want: ErrPacketTooShort,
		},
		{
			name: "self compression pointer loop",
			pkt: func() []byte {
				b := make([]byte, 12)
				binary.BigEndian.PutUint16(b[4:6], 1) // 1 question
				// Pointer at offset 12 pointing to offset 12
				b = append(b, 0xC0, 12, 0, 12, 0, 1)
				return b
			}(),
			want: ErrCompressionLoop,
		},
		{
			name: "mutual two-node compression cycle",
			pkt: func() []byte {
				b := make([]byte, 12)
				binary.BigEndian.PutUint16(b[4:6], 1)
				// offset 12 -> 14, offset 14 -> 12
				b = append(b, 0xC0, 14, 0xC0, 12, 0, 12, 0, 1)
				return b
			}(),
			want: ErrCompressionLoop,
		},
		{
			name: "compression pointer out of bounds",
			pkt: func() []byte {
				b := make([]byte, 12)
				binary.BigEndian.PutUint16(b[4:6], 1)
				b = append(b, 0xC0, 0xFF, 0, 12, 0, 1)
				return b
			}(),
			want: ErrCompressionBounds,
		},
		{
			name: "truncated label",
			pkt: func() []byte {
				b := make([]byte, 12)
				binary.BigEndian.PutUint16(b[4:6], 1)
				b = append(b, 10, 'a', 'b', 'c')
				return b
			}(),
			want: ErrPacketTooShort,
		},
		{
			name: "reserved label type bits",
			pkt: func() []byte {
				b := make([]byte, 12)
				binary.BigEndian.PutUint16(b[4:6], 1)
				b = append(b, 0x40, 'a', 0, 0, 12, 0, 1)
				return b
			}(),
			want: ErrInvalidName,
		},
		{
			name: "bad A record length",
			pkt: func() []byte {
				b := make([]byte, 12)
				binary.BigEndian.PutUint16(b[2:4], FlagResponse)
				binary.BigEndian.PutUint16(b[6:8], 1)
				name, _ := EncodeName("a.local.")
				b = append(b, name...)
				b = binary.BigEndian.AppendUint16(b, TypeA)
				b = binary.BigEndian.AppendUint16(b, ClassIN)
				b = binary.BigEndian.AppendUint32(b, 60)
				b = binary.BigEndian.AppendUint16(b, 3) // invalid: must be 4
				b = append(b, 1, 2, 3)
				return b
			}(),
			want: ErrMalformedRecord,
		},
	}

	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			_, err := DecodeMessage(tc.pkt)
			if err == nil {
				t.Fatalf("expected error %v, got nil", tc.want)
			}
			if !errors.Is(err, tc.want) {
				t.Fatalf("expected error %v, got %v", tc.want, err)
			}
		})
	}
}

func TestCacheDedupTTLExpiryAndGoodbye(t *testing.T) {
	cache := NewCache()
	t0 := time.Date(2026, 12, 2, 2, 0, 0, 0, time.UTC)

	rec1 := Record{
		Instance:  "alpha",
		NodeID:    "node-alpha",
		MeshID:    "mesh-1",
		HostName:  "alpha.local.",
		Port:      9000,
		Addresses: []netip.Addr{netip.MustParseAddr("10.0.0.1")},
		TTL:       30,
	}
	rec1Update := Record{
		Instance:  "alpha",
		NodeID:    "node-alpha",
		MeshID:    "mesh-1",
		HostName:  "alpha.local.",
		Port:      9000,
		Addresses: []netip.Addr{netip.MustParseAddr("fd00::1")},
		TTL:       30,
	}
	rec2 := Record{
		Instance:  "beta",
		NodeID:    "node-beta",
		MeshID:    "mesh-2",
		HostName:  "beta.local.",
		Port:      9001,
		Addresses: []netip.Addr{netip.MustParseAddr("10.0.0.2")},
		TTL:       60,
	}

	cache.Upsert(rec1, t0)
	cache.Upsert(rec1Update, t0.Add(5*time.Second))
	cache.Upsert(rec2, t0)

	if cache.Len() != 2 {
		t.Fatalf("expected deduplicated cache len 2, got %d", cache.Len())
	}

	// Non-empty incoming Addresses replace stale addresses instead of accumulating them.
	mesh1Peers := cache.Peers(t0.Add(10*time.Second), "mesh-1")
	if len(mesh1Peers) != 1 || len(mesh1Peers[0].Addresses) != 1 || mesh1Peers[0].Addresses[0] != netip.MustParseAddr("fd00::1") {
		t.Fatalf("expected 1 mesh-1 peer with replaced address fd00::1, got %+v", mesh1Peers)
	}

	// An update omitting addresses preserves existing addresses.
	rec1NoAddr := Record{
		Instance: "alpha",
		NodeID:   "node-alpha",
		MeshID:   "mesh-1",
		HostName: "alpha.local.",
		Port:     9000,
		TTL:      30,
	}
	cache.Upsert(rec1NoAddr, t0.Add(5*time.Second))
	mesh1Preserved := cache.Peers(t0.Add(10*time.Second), "mesh-1")
	if len(mesh1Preserved) != 1 || len(mesh1Preserved[0].Addresses) != 1 || mesh1Preserved[0].Addresses[0] != netip.MustParseAddr("fd00::1") {
		t.Fatalf("expected existing address preserved on empty-addr update, got %+v", mesh1Preserved)
	}

	// At t0 + 35s, alpha (updated at t0+5s with TTL 30s) expires; beta (TTL 60s) remains.
	remaining := cache.Peers(t0.Add(35*time.Second), "")
	if len(remaining) != 1 || remaining[0].Instance != "beta" {
		t.Fatalf("expected only beta after alpha TTL expiry, got %+v", remaining)
	}

	// Goodbye (TTL=0) puts beta into RFC 6762 §10.1 1-second hold and flags re-query.
	goodbye := rec2
	goodbye.TTL = 0
	if !cache.Upsert(goodbye, t0.Add(36*time.Second)) {
		t.Fatalf("expected goodbye to put beta into 1s hold")
	}
	if !cache.TakeRequeryNeeded() {
		t.Fatalf("expected TakeRequeryNeeded to be true after goodbye")
	}
	if cache.TakeRequeryNeeded() {
		t.Fatalf("expected TakeRequeryNeeded to clear after being read")
	}
	// Still retained during the 1-second hold window.
	if got := cache.Peers(t0.Add(36*time.Second+500*time.Millisecond), ""); len(got) != 1 || got[0].Instance != "beta" {
		t.Fatalf("expected beta retained during 1s goodbye hold, got %+v", got)
	}
	// Evicted once GoodbyeHoldDuration elapses without re-announcement.
	if got := cache.Peers(t0.Add(36*time.Second+GoodbyeHoldDuration), ""); len(got) != 0 {
		t.Fatalf("expected empty cache after 1s goodbye hold, got %+v", got)
	}
}

func TestAdvertiserAndBrowserOverMemoryBus(t *testing.T) {
	bus := NewMemoryBus()
	adv1Transport := bus.Join("adv-1")
	adv2Transport := bus.Join("adv-2")
	browserTransport := bus.Join("browser")
	defer adv1Transport.Close()
	defer adv2Transport.Close()
	defer browserTransport.Close()

	adv1 := &Advertiser{
		Record: Record{
			Instance:  "studio-a",
			NodeID:    "aaaaaaaaaaaaaaaaaaaaaaaaaa",
			MeshID:    "mesh-alpha",
			HostName:  "studio-a.local.",
			Port:      51820,
			Version:   "2.1.0",
			Caps:      []string{"direct", "quic"},
			Addresses: []netip.Addr{netip.MustParseAddr("192.168.10.20")},
			TTL:       120,
		},
		Transport: adv1Transport,
	}
	adv2 := &Advertiser{
		Record: Record{
			Instance:  "linux-box",
			NodeID:    "bbbbbbbbbbbbbbbbbbbbbbbbbb",
			MeshID:    "mesh-beta",
			HostName:  "linux-box.local.",
			Port:      51821,
			Version:   "2.1.0",
			Addresses: []netip.Addr{netip.MustParseAddr("192.168.10.21")},
			TTL:       120,
		},
		Transport: adv2Transport,
	}

	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()

	if err := adv1.Start(ctx); err != nil {
		t.Fatalf("adv1.Start: %v", err)
	}
	if err := adv2.Start(ctx); err != nil {
		t.Fatalf("adv2.Start: %v", err)
	}

	browser := &Browser{
		Transport: browserTransport,
		Cache:     NewCache(),
	}

	peers, err := browser.Browse(ctx, 120*time.Millisecond, "")
	if err != nil {
		t.Fatalf("Browse all: %v", err)
	}
	if len(peers) != 2 {
		t.Fatalf("expected 2 discovered peers, got %d (%+v)", len(peers), peers)
	}

	filtered := browser.Cache.Peers(time.Now(), "mesh-alpha")
	if len(filtered) != 1 || filtered[0].NodeID != "aaaaaaaaaaaaaaaaaaaaaaaaaa" || filtered[0].Port != 51820 {
		t.Fatalf("unexpected mesh-alpha filter result: %+v", filtered)
	}

	// Stop adv1 -> sends TTL=0 goodbye; browser picks it up, puts adv1 in 1s hold,
	// and evicts adv1 once GoodbyeHoldDuration elapses with no re-announcement.
	if err := adv1.Stop(); err != nil {
		t.Fatalf("adv1.Stop: %v", err)
	}
	if _, err := browser.Browse(ctx, 100*time.Millisecond, ""); err != nil {
		t.Fatalf("Browse after goodbye: %v", err)
	}
	afterGoodbye := browser.Cache.Peers(time.Now().Add(GoodbyeHoldDuration+10*time.Millisecond), "")
	if len(afterGoodbye) != 1 || afterGoodbye[0].Instance != "linux-box" {
		t.Fatalf("expected only linux-box after studio-a goodbye hold, got %+v", afterGoodbye)
	}

	if err := adv2.Stop(); err != nil {
		t.Fatalf("adv2.Stop: %v", err)
	}
}

func TestNewAdvertiserRejectsEmptyInstance(t *testing.T) {
	bus := NewMemoryBus()
	tr := bus.Join("adv")
	defer tr.Close()

	_, err := NewAdvertiser(Record{Instance: "   ", NodeID: "node-1", Port: 51820}, tr, nil)
	if !errors.Is(err, ErrEmptyInstance) {
		t.Fatalf("expected ErrEmptyInstance from NewAdvertiser, got %v", err)
	}

	adv := &Advertiser{
		Record:    Record{Instance: "", NodeID: "node-1", Port: 51820},
		Transport: tr,
	}
	if err := adv.Start(context.Background()); !errors.Is(err, ErrEmptyInstance) {
		t.Fatalf("expected ErrEmptyInstance from Start, got %v", err)
	}
}

func TestAdvertiserUnicastReplyForNon5353Source(t *testing.T) {
	bus := NewMemoryBus()
	advTransport := bus.JoinWithAddr(&net.UDPAddr{IP: net.IPv4(127, 0, 0, 1), Port: Port})
	querierAddr := &net.UDPAddr{IP: net.IPv4(127, 0, 0, 1), Port: 54321}
	querierTransport := bus.JoinWithAddr(querierAddr)
	bystanderTransport := bus.JoinWithAddr(&net.UDPAddr{IP: net.IPv4(127, 0, 0, 2), Port: Port})
	defer advTransport.Close()
	defer querierTransport.Close()
	defer bystanderTransport.Close()

	adv, err := NewAdvertiser(Record{
		Instance:  "studio-a",
		NodeID:    "aaaaaaaaaaaaaaaaaaaaaaaaaa",
		MeshID:    "mesh-alpha",
		HostName:  "studio-a.local.",
		Port:      51820,
		Addresses: []netip.Addr{netip.MustParseAddr("192.168.10.20")},
		TTL:       120,
	}, advTransport, nil)
	if err != nil {
		t.Fatalf("NewAdvertiser: %v", err)
	}

	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	if err := adv.Start(ctx); err != nil {
		t.Fatalf("adv.Start: %v", err)
	}
	defer func() { _ = adv.Stop() }()

	// Drain initial startup multicast announcement on both querier and bystander.
	drain := func(tr *MemoryTransport) {
		buf := make([]byte, 4096)
		_ = tr.SetReadDeadline(time.Now().Add(100 * time.Millisecond))
		_, _, _ = tr.ReadFrom(buf)
	}
	drain(querierTransport)
	drain(bystanderTransport)

	// Send legacy query with non-zero ID from ephemeral port 54321 to multicast group.
	const queryID uint16 = 0x4242
	query, err := EncodeMessage(&Message{
		Header: Header{ID: queryID, Flags: 0},
		Questions: []Question{
			{Name: ServiceType, Type: TypePTR, Class: ClassIN},
		},
	})
	if err != nil {
		t.Fatalf("EncodeMessage: %v", err)
	}
	mcast, _ := net.ResolveUDPAddr("udp4", MulticastAddrV4)
	if _, err := querierTransport.SendTo(query, mcast); err != nil {
		t.Fatalf("querier SendTo: %v", err)
	}

	// Querier must receive a direct RFC 6762 §6.7 unicast reply echoing ID & question with TTL <= 10s.
	buf := make([]byte, 4096)
	_ = querierTransport.SetReadDeadline(time.Now().Add(500 * time.Millisecond))
	n, _, err := querierTransport.ReadFrom(buf)
	if err != nil {
		t.Fatalf("expected unicast reply to ephemeral-port querier, got err: %v", err)
	}
	replyMsg, err := DecodeMessage(buf[:n])
	if err != nil {
		t.Fatalf("DecodeMessage(unicast reply): %v", err)
	}
	if replyMsg.Header.ID != queryID {
		t.Fatalf("expected echoed query ID 0x%04x, got 0x%04x", queryID, replyMsg.Header.ID)
	}
	if len(replyMsg.Questions) != 1 || NormalizeName(replyMsg.Questions[0].Name) != NormalizeName(ServiceType) {
		t.Fatalf("expected echoed question for %s, got %+v", ServiceType, replyMsg.Questions)
	}
	for _, rr := range append(append([]ResourceRecord{}, replyMsg.Answers...), replyMsg.Additionals...) {
		if rr.TTL > LegacyUnicastMaxTTL {
			t.Fatalf("expected legacy unicast TTL <= %d, got %d on %+v", LegacyUnicastMaxTTL, rr.TTL, rr)
		}
		if rr.Class&0x8000 != 0 {
			t.Fatalf("expected cache-flush bit cleared on legacy unicast reply, got class 0x%04x", rr.Class)
		}
	}
	recs, err := ParseResponse(buf[:n], ServiceType, time.Now())
	if err != nil || len(recs) != 1 || recs[0].Instance != "studio-a" {
		t.Fatalf("unexpected unicast response: recs=%+v err=%v", recs, err)
	}

	// Bystander should receive the original query broadcast, but NOT a multicast response.
	_ = bystanderTransport.SetReadDeadline(time.Now().Add(80 * time.Millisecond))
	for {
		n, _, err := bystanderTransport.ReadFrom(buf)
		if err != nil {
			break
		}
		msg, err := DecodeMessage(buf[:n])
		if err == nil && msg.IsResponse() {
			t.Fatalf("expected unicast-only reply for non-5353 querier, but bystander saw multicast response")
		}
	}
}

func TestAdvertiserPeriodicReannounce(t *testing.T) {
	bus := NewMemoryBus()
	advTransport := bus.Join("adv-reannounce")
	listenerTransport := bus.Join("listener")
	defer advTransport.Close()
	defer listenerTransport.Close()

	adv, err := NewAdvertiser(Record{
		Instance:  "studio-a",
		NodeID:    "aaaaaaaaaaaaaaaaaaaaaaaaaa",
		MeshID:    "mesh-alpha",
		HostName:  "studio-a.local.",
		Port:      51820,
		Addresses: []netip.Addr{netip.MustParseAddr("192.168.10.20")},
		TTL:       120,
	}, advTransport, nil)
	if err != nil {
		t.Fatalf("NewAdvertiser: %v", err)
	}
	adv.ReannounceInterval = 25 * time.Millisecond

	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	if err := adv.Start(ctx); err != nil {
		t.Fatalf("adv.Start: %v", err)
	}
	defer func() { _ = adv.Stop() }()

	// Wait for at least 3 announcements (initial + 2 periodic re-announcements) within a bounded deadline.
	deadline := time.Now().Add(2 * time.Second)
	seen := 0
	buf := make([]byte, 4096)
	for seen < 3 && time.Now().Before(deadline) {
		_ = listenerTransport.SetReadDeadline(time.Now().Add(100 * time.Millisecond))
		n, _, err := listenerTransport.ReadFrom(buf)
		if err != nil {
			continue
		}
		recs, err := ParseResponse(buf[:n], ServiceType, time.Now())
		if err == nil && len(recs) == 1 && recs[0].Instance == "studio-a" && recs[0].TTL > 0 {
			seen++
		}
	}
	if seen < 3 {
		t.Fatalf("expected >= 3 announcements (initial + periodic re-announcements), got %d", seen)
	}
}

func TestAdvertiserPerSourceRateLimiting(t *testing.T) {
	bus := NewMemoryBus()
	advTransport := bus.JoinWithAddr(&net.UDPAddr{IP: net.IPv4(192, 168, 10, 20), Port: Port})
	defer advTransport.Close()

	var fakeNow atomic.Int64
	base := time.Date(2026, 12, 2, 10, 0, 0, 0, time.UTC)
	fakeNow.Store(base.UnixNano())

	adv, err := NewAdvertiser(Record{
		Instance:  "studio-a",
		NodeID:    "aaaaaaaaaaaaaaaaaaaaaaaaaa",
		MeshID:    "mesh-alpha",
		HostName:  "studio-a.local.",
		Port:      51820,
		Addresses: []netip.Addr{netip.MustParseAddr("192.168.10.20")},
		TTL:       120,
	}, advTransport, nil)
	if err != nil {
		t.Fatalf("NewAdvertiser: %v", err)
	}
	adv.LocalPrefixes = []netip.Prefix{netip.MustParsePrefix("192.168.10.0/24")}
	adv.Now = func() time.Time { return time.Unix(0, fakeNow.Load()) }

	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	if err := adv.Start(ctx); err != nil {
		t.Fatalf("adv.Start: %v", err)
	}
	defer func() { _ = adv.Stop() }()

	mcast, _ := net.ResolveUDPAddr("udp4", MulticastAddrV4)
	sendFromPort := func(port int, qid uint16) bool {
		qtr := bus.JoinWithAddr(&net.UDPAddr{IP: net.IPv4(192, 168, 10, 50), Port: port})
		defer qtr.Close()
		query, err := EncodeMessage(&Message{
			Header:    Header{ID: qid, Flags: 0},
			Questions: []Question{{Name: ServiceType, Type: TypePTR, Class: ClassIN}},
		})
		if err != nil {
			t.Fatalf("EncodeMessage: %v", err)
		}
		if _, err := qtr.SendTo(query, mcast); err != nil {
			t.Fatalf("SendTo: %v", err)
		}
		buf := make([]byte, 4096)
		_ = qtr.SetReadDeadline(time.Now().Add(120 * time.Millisecond))
		n, _, err := qtr.ReadFrom(buf)
		if err != nil {
			return false
		}
		msg, err := DecodeMessage(buf[:n])
		return err == nil && msg.IsResponse() && msg.Header.ID == qid
	}

	// Send 7 queries from the SAME IP with rotating ephemeral ports: burst 4 must succeed, rest dropped.
	replies := 0
	for i := 0; i < 7; i++ {
		if sendFromPort(50001+i, uint16(0x1000+i)) {
			replies++
		}
	}
	if replies != 4 {
		t.Fatalf("expected exactly 4 replies within burst across rotating ephemeral ports, got %d", replies)
	}

	// Advance clock by 1 second -> 2 tokens refill (2/sec).
	fakeNow.Store(base.Add(1 * time.Second).UnixNano())
	refilledReplies := 0
	for i := 0; i < 3; i++ {
		if sendFromPort(51001+i, uint16(0x2000+i)) {
			refilledReplies++
		}
	}
	if refilledReplies != 2 {
		t.Fatalf("expected 2 replies after 1s refill, got %d", refilledReplies)
	}

	// Bounded table eviction check: tracking > 256 distinct source IPs never exceeds rateLimitMaxSources.
	lim := newSourceLimiter(rateLimitMaxSources, rateLimitBurst, rateLimitRefillPerSec)
	for i := 0; i < rateLimitMaxSources+50; i++ {
		key := fmt.Sprintf("10.0.%d.%d", i/256, i%256)
		lim.allowSource(key, base.Add(time.Duration(i)*time.Millisecond))
	}
	if len(lim.buckets) > rateLimitMaxSources {
		t.Fatalf("expected source limiter table <= %d entries, got %d", rateLimitMaxSources, len(lim.buckets))
	}
}

func TestAdvertiserKnownAnswerSuppression(t *testing.T) {
	bus := NewMemoryBus()
	advTransport := bus.Join("adv-ka")
	querierTransport := bus.Join("querier-ka")
	defer advTransport.Close()
	defer querierTransport.Close()

	rec := Record{
		Instance:  "studio-a",
		NodeID:    "aaaaaaaaaaaaaaaaaaaaaaaaaa",
		MeshID:    "mesh-alpha",
		HostName:  "studio-a.local.",
		Port:      51820,
		Addresses: []netip.Addr{netip.MustParseAddr("192.168.10.20")},
		TTL:       120,
	}
	adv, err := NewAdvertiser(rec, advTransport, nil)
	if err != nil {
		t.Fatalf("NewAdvertiser: %v", err)
	}
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	if err := adv.Start(ctx); err != nil {
		t.Fatalf("adv.Start: %v", err)
	}
	defer func() { _ = adv.Stop() }()

	// Drain startup announcement.
	buf := make([]byte, 4096)
	_ = querierTransport.SetReadDeadline(time.Now().Add(150 * time.Millisecond))
	_, _, _ = querierTransport.ReadFrom(buf)

	fullInst := FullInstanceName(rec.Instance, ServiceType)

	// 1. Known-answer PTR with TTL >= effectiveTTL/2 (60 >= 60) MUST suppress response.
	suppressedQuery, err := EncodeMessage(&Message{
		Header:    Header{ID: 0, Flags: 0},
		Questions: []Question{{Name: ServiceType, Type: TypePTR, Class: ClassIN}},
		Answers: []ResourceRecord{
			{Name: ServiceType, Type: TypePTR, Class: ClassIN, TTL: 60, Target: fullInst},
		},
	})
	if err != nil {
		t.Fatalf("EncodeMessage(suppressed): %v", err)
	}
	if _, err := querierTransport.WriteTo(suppressedQuery, nil); err != nil {
		t.Fatalf("WriteTo(suppressed): %v", err)
	}
	_ = querierTransport.SetReadDeadline(time.Now().Add(120 * time.Millisecond))
	if n, _, err := querierTransport.ReadFrom(buf); err == nil {
		msg, derr := DecodeMessage(buf[:n])
		if derr == nil && msg.IsResponse() {
			t.Fatalf("expected known-answer suppression for TTL=60 (>= 120/2), but got response")
		}
	}

	// 2. Known-answer PTR with TTL < effectiveTTL/2 (59 < 60) MUST NOT suppress response.
	staleQuery, err := EncodeMessage(&Message{
		Header:    Header{ID: 0, Flags: 0},
		Questions: []Question{{Name: ServiceType, Type: TypePTR, Class: ClassIN}},
		Answers: []ResourceRecord{
			{Name: ServiceType, Type: TypePTR, Class: ClassIN, TTL: 59, Target: fullInst},
		},
	})
	if err != nil {
		t.Fatalf("EncodeMessage(stale): %v", err)
	}
	if _, err := querierTransport.WriteTo(staleQuery, nil); err != nil {
		t.Fatalf("WriteTo(stale): %v", err)
	}
	_ = querierTransport.SetReadDeadline(time.Now().Add(300 * time.Millisecond))
	n, _, err := querierTransport.ReadFrom(buf)
	if err != nil {
		t.Fatalf("expected response when known-answer TTL=59 < 60, got err: %v", err)
	}
	msg, err := DecodeMessage(buf[:n])
	if err != nil || !msg.IsResponse() {
		t.Fatalf("expected mDNS response for stale known-answer query, got msg=%+v err=%v", msg, err)
	}

	// 3. Explicit SRV query for fullInst with known SRV TTL=60 MUST suppress response.
	suppressedSRV, err := EncodeMessage(&Message{
		Header:    Header{ID: 0, Flags: 0},
		Questions: []Question{{Name: fullInst, Type: TypeSRV, Class: ClassIN}},
		Answers: []ResourceRecord{
			{Name: fullInst, Type: TypeSRV, Class: ClassIN, TTL: 60, SRV: &SRVData{Port: rec.Port, Target: rec.HostName}},
		},
	})
	if err != nil {
		t.Fatalf("EncodeMessage(suppressedSRV): %v", err)
	}
	if _, err := querierTransport.WriteTo(suppressedSRV, nil); err != nil {
		t.Fatalf("WriteTo(suppressedSRV): %v", err)
	}
	_ = querierTransport.SetReadDeadline(time.Now().Add(120 * time.Millisecond))
	if n, _, err := querierTransport.ReadFrom(buf); err == nil {
		msg, derr := DecodeMessage(buf[:n])
		if derr == nil && msg.IsResponse() {
			t.Fatalf("expected known-answer suppression for SRV TTL=60, but got response")
		}
	}
}

func TestAdvertiserLegacyUnicastQuestionCap(t *testing.T) {
	bus := NewMemoryBus()
	advTransport := bus.JoinWithAddr(&net.UDPAddr{IP: net.IPv4(192, 168, 10, 20), Port: Port})
	querierAddr := &net.UDPAddr{IP: net.IPv4(192, 168, 10, 50), Port: 54321}
	querierTransport := bus.JoinWithAddr(querierAddr)
	defer advTransport.Close()
	defer querierTransport.Close()

	rec := Record{
		Instance:  "studio-a",
		NodeID:    "aaaaaaaaaaaaaaaaaaaaaaaaaa",
		MeshID:    "mesh-alpha",
		HostName:  "studio-a.local.",
		Port:      51820,
		Addresses: []netip.Addr{netip.MustParseAddr("192.168.10.20")},
		TTL:       120,
	}
	adv, err := NewAdvertiser(rec, advTransport, nil)
	if err != nil {
		t.Fatalf("NewAdvertiser: %v", err)
	}
	adv.LocalPrefixes = []netip.Prefix{netip.MustParsePrefix("192.168.10.0/24")}

	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	if err := adv.Start(ctx); err != nil {
		t.Fatalf("adv.Start: %v", err)
	}
	defer func() { _ = adv.Stop() }()

	// Drain initial startup announcement.
	buf := make([]byte, 4096)
	_ = querierTransport.SetReadDeadline(time.Now().Add(150 * time.Millisecond))
	_, _, _ = querierTransport.ReadFrom(buf)

	// Build a 128-question query: 1 matching question + 127 unrelated attacker questions.
	questions := make([]Question, 0, 128)
	questions = append(questions, Question{Name: ServiceType, Type: TypePTR, Class: ClassIN})
	for i := 0; i < 127; i++ {
		questions = append(questions, Question{
			Name:  fmt.Sprintf("attacker-%03d.local.", i),
			Type:  TypePTR,
			Class: ClassIN,
		})
	}
	query, err := EncodeMessage(&Message{
		Header:    Header{ID: 0xBEEF, Flags: 0},
		Questions: questions,
	})
	if err != nil {
		t.Fatalf("EncodeMessage(128 questions): %v", err)
	}
	mcast, _ := net.ResolveUDPAddr("udp4", MulticastAddrV4)
	if _, err := querierTransport.SendTo(query, mcast); err != nil {
		t.Fatalf("SendTo: %v", err)
	}

	_ = querierTransport.SetReadDeadline(time.Now().Add(400 * time.Millisecond))
	n, _, err := querierTransport.ReadFrom(buf)
	if err != nil {
		t.Fatalf("expected unicast reply, got err: %v", err)
	}
	replyMsg, err := DecodeMessage(buf[:n])
	if err != nil {
		t.Fatalf("DecodeMessage(reply): %v", err)
	}
	if len(replyMsg.Questions) != 1 {
		t.Fatalf("expected only 1 matching echoed question (never 128 attacker questions), got %d: %+v", len(replyMsg.Questions), replyMsg.Questions)
	}
	if NormalizeName(replyMsg.Questions[0].Name) != ServiceType {
		t.Fatalf("unexpected echoed question: %+v", replyMsg.Questions[0])
	}

	// Direct BuildLegacyUnicastReply defense-in-depth cap test.
	directReply, err := BuildLegacyUnicastReply(0x1234, questions, rec, ServiceType, 120)
	if err != nil {
		t.Fatalf("BuildLegacyUnicastReply: %v", err)
	}
	decodedDirect, err := DecodeMessage(directReply)
	if err != nil {
		t.Fatalf("DecodeMessage(directReply): %v", err)
	}
	if len(decodedDirect.Questions) > MaxQuestionsPerPacket {
		t.Fatalf("BuildLegacyUnicastReply echoed %d questions, exceeds MaxQuestionsPerPacket (%d)", len(decodedDirect.Questions), MaxQuestionsPerPacket)
	}
}

func TestAdvertiserOnLinkSourceCheck(t *testing.T) {
	bus := NewMemoryBus()
	advTransport := bus.JoinWithAddr(&net.UDPAddr{IP: net.IPv4(192, 168, 10, 20), Port: Port})
	bystanderTransport := bus.JoinWithAddr(&net.UDPAddr{IP: net.IPv4(192, 168, 10, 99), Port: Port})
	defer advTransport.Close()
	defer bystanderTransport.Close()

	adv, err := NewAdvertiser(Record{
		Instance:  "studio-a",
		NodeID:    "aaaaaaaaaaaaaaaaaaaaaaaaaa",
		MeshID:    "mesh-alpha",
		HostName:  "studio-a.local.",
		Port:      51820,
		Addresses: []netip.Addr{netip.MustParseAddr("192.168.10.20")},
		TTL:       120,
	}, advTransport, nil)
	if err != nil {
		t.Fatalf("NewAdvertiser: %v", err)
	}
	adv.LocalPrefixes = []netip.Prefix{netip.MustParsePrefix("192.168.10.0/24")}

	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	if err := adv.Start(ctx); err != nil {
		t.Fatalf("adv.Start: %v", err)
	}
	defer func() { _ = adv.Stop() }()

	// Drain initial startup announcement on bystander.
	buf := make([]byte, 4096)
	_ = bystanderTransport.SetReadDeadline(time.Now().Add(150 * time.Millisecond))
	_, _, _ = bystanderTransport.ReadFrom(buf)

	mcast, _ := net.ResolveUDPAddr("udp4", MulticastAddrV4)
	rejectedSources := []*net.UDPAddr{
		{IP: net.IPv4(8, 8, 8, 8), Port: 54321},
		{IP: net.IPv4(203, 0, 113, 5), Port: 54321},
		{IP: net.IPv4(0, 0, 0, 0), Port: 54321},
		{IP: net.IPv4(169, 254, 169, 254), Port: 54321},
		{IP: net.IPv4(224, 0, 0, 1), Port: 54321},
		{IP: net.IPv4(255, 255, 255, 255), Port: 54321},
	}

	for i, srcAddr := range rejectedSources {
		qtr := bus.JoinWithAddr(srcAddr)
		query, err := EncodeMessage(&Message{
			Header:    Header{ID: uint16(0x3000 + i), Flags: 0},
			Questions: []Question{{Name: ServiceType, Type: TypePTR, Class: ClassIN}},
		})
		if err != nil {
			qtr.Close()
			t.Fatalf("EncodeMessage: %v", err)
		}
		if _, err := qtr.SendTo(query, mcast); err != nil {
			qtr.Close()
			t.Fatalf("SendTo(%s): %v", srcAddr, err)
		}
		_ = qtr.SetReadDeadline(time.Now().Add(80 * time.Millisecond))
		if n, _, err := qtr.ReadFrom(buf); err == nil {
			msg, derr := DecodeMessage(buf[:n])
			if derr == nil && msg.IsResponse() {
				qtr.Close()
				t.Fatalf("expected off-link/invalid source %s to be dropped, but got unicast response", srcAddr)
			}
		}
		qtr.Close()
	}

	// Verify bystander saw zero multicast responses from any of the rejected queries.
	_ = bystanderTransport.SetReadDeadline(time.Now().Add(80 * time.Millisecond))
	for {
		n, _, err := bystanderTransport.ReadFrom(buf)
		if err != nil {
			break
		}
		if msg, derr := DecodeMessage(buf[:n]); derr == nil && msg.IsResponse() {
			t.Fatalf("expected no multicast response for rejected off-link sources")
		}
	}

	// Verify valid on-link source IS answered via legacy unicast.
	validQuerier := bus.JoinWithAddr(&net.UDPAddr{IP: net.IPv4(192, 168, 10, 77), Port: 54321})
	defer validQuerier.Close()
	query, err := EncodeMessage(&Message{
		Header:    Header{ID: 0x7777, Flags: 0},
		Questions: []Question{{Name: ServiceType, Type: TypePTR, Class: ClassIN}},
	})
	if err != nil {
		t.Fatalf("EncodeMessage: %v", err)
	}
	if _, err := validQuerier.SendTo(query, mcast); err != nil {
		t.Fatalf("SendTo(valid): %v", err)
	}
	_ = validQuerier.SetReadDeadline(time.Now().Add(300 * time.Millisecond))
	n, _, err := validQuerier.ReadFrom(buf)
	if err != nil {
		t.Fatalf("expected unicast reply for on-link source, got err: %v", err)
	}
	replyMsg, err := DecodeMessage(buf[:n])
	if err != nil || !replyMsg.IsResponse() || replyMsg.Header.ID != 0x7777 {
		t.Fatalf("unexpected reply for on-link source: msg=%+v err=%v", replyMsg, err)
	}
}

func TestCacheOOMCaps(t *testing.T) {
	cache := NewCache()
	t0 := time.Date(2026, 12, 2, 11, 0, 0, 0, time.UTC)

	// Fill cache with MaxCachedPeers (256) established peers.
	for i := 0; i < MaxCachedPeers; i++ {
		rec := Record{
			Instance:  fmt.Sprintf("peer-%03d", i),
			NodeID:    fmt.Sprintf("node-%03d", i),
			MeshID:    "mesh-1",
			HostName:  fmt.Sprintf("peer-%03d.local.", i),
			Port:      50000 + uint16(i),
			Addresses: []netip.Addr{netip.AddrFrom4([4]byte{10, 1, byte(i / 256), byte(i%255 + 1)})},
			TTL:       120,
		}
		if !cache.Upsert(rec, t0) {
			t.Fatalf("failed to insert established peer %d", i)
		}
	}
	if cache.Len() != MaxCachedPeers {
		t.Fatalf("expected cache len %d, got %d", MaxCachedPeers, cache.Len())
	}

	// Attacker floods 50 new fake peers -> must be rejected without evicting established peers.
	for i := 0; i < 50; i++ {
		fake := Record{
			Instance:  fmt.Sprintf("evil-%03d", i),
			NodeID:    fmt.Sprintf("evil-node-%03d", i),
			MeshID:    "mesh-1",
			HostName:  fmt.Sprintf("evil-%03d.local.", i),
			Port:      60000,
			Addresses: []netip.Addr{netip.MustParseAddr("10.2.0.1")},
			TTL:       120,
		}
		if cache.Upsert(fake, t0.Add(time.Second)) {
			t.Fatalf("expected fake peer %d to be rejected at MaxCachedPeers", i)
		}
	}
	if cache.Len() != MaxCachedPeers {
		t.Fatalf("expected cache len capped at %d, got %d", MaxCachedPeers, cache.Len())
	}
	for _, p := range cache.Peers(t0.Add(2*time.Second), "mesh-1") {
		if strings.HasPrefix(p.NodeID, "evil-") {
			t.Fatalf("attacker peer evicted an established peer: %+v", p)
		}
	}

	// DecodeTXT caps at MaxTXTRecords (32) and MaxTXTBytes (2048).
	var rawTXT []byte
	for i := 0; i < 64; i++ {
		s := fmt.Sprintf("k%02d=value", i)
		rawTXT = append(rawTXT, byte(len(s)))
		rawTXT = append(rawTXT, s...)
	}
	decodedTXT, err := DecodeTXT(rawTXT)
	if err != nil {
		t.Fatalf("DecodeTXT: %v", err)
	}
	if len(decodedTXT) > MaxTXTRecords {
		t.Fatalf("DecodeTXT returned %d records, exceeds MaxTXTRecords (%d)", len(decodedTXT), MaxTXTRecords)
	}

	var bigTXT []byte
	for i := 0; i < 20; i++ {
		s := fmt.Sprintf("b%02d=%s", i, strings.Repeat("x", 200))
		bigTXT = append(bigTXT, byte(len(s)))
		bigTXT = append(bigTXT, s...)
	}
	decodedBig, err := DecodeTXT(bigTXT)
	if err != nil {
		t.Fatalf("DecodeTXT(big): %v", err)
	}
	totalBigBytes := 0
	for _, s := range decodedBig {
		totalBigBytes += len(s)
	}
	if totalBigBytes > MaxTXTBytes {
		t.Fatalf("DecodeTXT returned %d bytes, exceeds MaxTXTBytes (%d)", totalBigBytes, MaxTXTBytes)
	}

	// Cache.Upsert enforces MaxAddrsPerPeer (8), MaxCapsPerPeer (16), MaxTXTRecords (32), MaxTXTBytes (2048).
	capCache := NewCache()
	manyAddrs := make([]netip.Addr, 0, 20)
	for i := 1; i <= 20; i++ {
		manyAddrs = append(manyAddrs, netip.AddrFrom4([4]byte{192, 168, 5, byte(i)}))
	}
	manyCaps := make([]string, 0, 32)
	for i := 0; i < 32; i++ {
		manyCaps = append(manyCaps, fmt.Sprintf("cap-%02d", i))
	}
	manyTXT := make(map[string]string, 64)
	for i := 0; i < 64; i++ {
		manyTXT[fmt.Sprintf("k%02d", i)] = strings.Repeat("v", 100)
	}
	capCache.Upsert(Record{
		Instance:  "capped",
		NodeID:    "node-capped",
		MeshID:    "mesh-1",
		Port:      42420,
		Addresses: manyAddrs,
		Caps:      manyCaps,
		TXT:       manyTXT,
		TTL:       120,
	}, t0)
	got := capCache.Peers(t0, "mesh-1")
	if len(got) != 1 {
		t.Fatalf("expected 1 peer, got %d", len(got))
	}
	if len(got[0].Addresses) > MaxAddrsPerPeer {
		t.Fatalf("expected <= %d addresses, got %d", MaxAddrsPerPeer, len(got[0].Addresses))
	}
	if len(got[0].Caps) > MaxCapsPerPeer {
		t.Fatalf("expected <= %d caps, got %d", MaxCapsPerPeer, len(got[0].Caps))
	}
	if len(got[0].TXT) > MaxTXTRecords {
		t.Fatalf("expected <= %d TXT records, got %d", MaxTXTRecords, len(got[0].TXT))
	}
	txtBytes := 0
	for k, v := range got[0].TXT {
		txtBytes += len(k) + len(v)
	}
	if txtBytes > MaxTXTBytes {
		t.Fatalf("expected <= %d TXT bytes, got %d", MaxTXTBytes, txtBytes)
	}
}

func TestInvalidPeerAddrRejection(t *testing.T) {
	rejected := []netip.Addr{
		{},
		netip.MustParseAddr("127.0.0.1"),
		netip.MustParseAddr("::1"),
		netip.MustParseAddr("::ffff:127.0.0.1"),
		netip.MustParseAddr("0.0.0.0"),
		netip.MustParseAddr("0.1.2.3"),
		netip.MustParseAddr("::"),
		netip.MustParseAddr("224.0.0.251"),
		netip.MustParseAddr("ff02::1"),
		netip.MustParseAddr("255.255.255.255"),
		netip.MustParseAddr("169.254.169.254"),
		netip.MustParseAddr("::ffff:169.254.169.254"),
		netip.MustParseAddr("fd00:ec2::254"),
	}
	for _, a := range rejected {
		if IsValidPeerAddr(a) {
			t.Fatalf("expected IsValidPeerAddr(%q) == false", a)
		}
	}

	allowed := []netip.Addr{
		netip.MustParseAddr("192.168.1.42"),
		netip.MustParseAddr("10.0.0.1"),
		netip.MustParseAddr("fd00::1"),
		netip.MustParseAddr("fe80::1"),
	}
	for _, a := range allowed {
		if !IsValidPeerAddr(a) {
			t.Fatalf("expected IsValidPeerAddr(%q) == true", a)
		}
	}

	now := time.Date(2026, 12, 2, 12, 0, 0, 0, time.UTC)

	// Packet containing ONLY invalid addresses must be ignored by ParseResponse.
	poisonPkt, err := BuildAnnouncement(Record{
		Instance: "poison",
		NodeID:   "node-poison",
		MeshID:   "mesh-1",
		HostName: "poison.local.",
		Port:     42420,
		Addresses: []netip.Addr{
			netip.MustParseAddr("127.0.0.1"),
			netip.MustParseAddr("169.254.169.254"),
			netip.MustParseAddr("::1"),
		},
		TTL: 120,
	}, ServiceType, 120)
	if err != nil {
		t.Fatalf("BuildAnnouncement(poison): %v", err)
	}
	poisonRecs, err := ParseResponse(poisonPkt, ServiceType, now)
	if err != nil {
		t.Fatalf("ParseResponse(poison): %v", err)
	}
	if len(poisonRecs) != 0 {
		t.Fatalf("expected all-invalid-address packet to be ignored, got %+v", poisonRecs)
	}

	// Packet containing mixed invalid + valid addresses must strip invalid ones and keep valid.
	mixedPkt, err := BuildAnnouncement(Record{
		Instance: "mixed",
		NodeID:   "node-mixed",
		MeshID:   "mesh-1",
		HostName: "mixed.local.",
		Port:     42420,
		Addresses: []netip.Addr{
			netip.MustParseAddr("127.0.0.1"),
			netip.MustParseAddr("192.168.1.42"),
			netip.MustParseAddr("169.254.169.254"),
			netip.MustParseAddr("fd00:ec2::254"),
		},
		TTL: 120,
	}, ServiceType, 120)
	if err != nil {
		t.Fatalf("BuildAnnouncement(mixed): %v", err)
	}
	mixedRecs, err := ParseResponse(mixedPkt, ServiceType, now)
	if err != nil || len(mixedRecs) != 1 {
		t.Fatalf("ParseResponse(mixed): recs=%+v err=%v", mixedRecs, err)
	}
	if len(mixedRecs[0].Addresses) != 1 || mixedRecs[0].Addresses[0] != netip.MustParseAddr("192.168.1.42") {
		t.Fatalf("expected only [192.168.1.42] after stripping invalid addrs, got %v", mixedRecs[0].Addresses)
	}

	// Cache.Upsert must not poison an existing entry when incoming addresses are all invalid.
	cache := NewCache()
	cache.Upsert(mixedRecs[0], now)
	poisonUpdate := Record{
		Instance:  "mixed",
		NodeID:    "node-mixed",
		MeshID:    "mesh-1",
		HostName:  "mixed.local.",
		Port:      9999,
		Addresses: []netip.Addr{netip.MustParseAddr("127.0.0.1"), netip.MustParseAddr("::ffff:169.254.169.254")},
		TTL:       120,
	}
	if cache.Upsert(poisonUpdate, now.Add(time.Second)) {
		t.Fatalf("expected Cache.Upsert to reject all-invalid address update")
	}
	peers := cache.Peers(now.Add(time.Second), "mesh-1")
	if len(peers) != 1 || peers[0].Port != 42420 || len(peers[0].Addresses) != 1 || peers[0].Addresses[0] != netip.MustParseAddr("192.168.1.42") {
		t.Fatalf("existing peer was poisoned: %+v", peers)
	}
}

func TestCacheAntiOverwriteKeying(t *testing.T) {
	cache := NewCache()
	t0 := time.Date(2026, 12, 2, 13, 0, 0, 0, time.UTC)

	realPeer := Record{
		Instance:  "studio-a",
		NodeID:    "node-real",
		MeshID:    "mesh-1",
		HostName:  "studio-a.local.",
		Port:      51820,
		Addresses: []netip.Addr{netip.MustParseAddr("192.168.1.10")},
		TTL:       120,
	}
	if !cache.Upsert(realPeer, t0) {
		t.Fatalf("failed to insert real peer")
	}

	// 1. Attacker with same Instance and empty NodeID cannot overwrite or shadow real peer.
	emptyNodeAttack := Record{
		Instance:  "studio-a",
		NodeID:    "",
		MeshID:    "mesh-1",
		HostName:  "evil.local.",
		Port:      6666,
		Addresses: []netip.Addr{netip.MustParseAddr("192.168.1.99")},
		TTL:       120,
	}
	if cache.Upsert(emptyNodeAttack, t0.Add(time.Second)) {
		t.Fatalf("expected empty-NodeID update to be rejected when node-keyed peer owns Instance")
	}
	if cache.Len() != 1 {
		t.Fatalf("expected cache len 1, got %d", cache.Len())
	}

	// 2. Attacker with empty NodeID goodbye cannot evict node-keyed peer.
	emptyNodeGoodbye := Record{
		Instance: "studio-a",
		NodeID:   "",
		TTL:      0,
	}
	if cache.Upsert(emptyNodeGoodbye, t0.Add(time.Second)) {
		t.Fatalf("expected empty-NodeID goodbye to be rejected for node-keyed peer")
	}

	// 3. Attacker with same Instance and DIFFERENT NodeID gets distinct key and cannot overwrite real peer.
	diffNodePeer := Record{
		Instance:  "studio-a",
		NodeID:    "node-other",
		MeshID:    "mesh-1",
		HostName:  "other.local.",
		Port:      6667,
		Addresses: []netip.Addr{netip.MustParseAddr("192.168.1.88")},
		TTL:       120,
	}
	if !cache.Upsert(diffNodePeer, t0.Add(time.Second)) {
		t.Fatalf("expected distinct NodeID peer to be stored under its own key")
	}
	if cache.Len() != 2 {
		t.Fatalf("expected 2 distinct cache entries, got %d", cache.Len())
	}

	// 4. Attacker with same NodeID and conflicting non-empty MeshID is rejected.
	conflictMesh := Record{
		Instance:  "studio-a",
		NodeID:    "node-real",
		MeshID:    "mesh-evil",
		HostName:  "evil.local.",
		Port:      6668,
		Addresses: []netip.Addr{netip.MustParseAddr("192.168.1.77")},
		TTL:       120,
	}
	if cache.Upsert(conflictMesh, t0.Add(2*time.Second)) {
		t.Fatalf("expected conflicting MeshID update for existing NodeID to be rejected")
	}

	// Verify real peer remained completely intact.
	peers := cache.Peers(t0.Add(2*time.Second), "mesh-1")
	foundReal := false
	for _, p := range peers {
		if p.NodeID == "node-real" {
			foundReal = true
			if p.Port != 51820 || p.MeshID != "mesh-1" || len(p.Addresses) != 1 || p.Addresses[0] != netip.MustParseAddr("192.168.1.10") {
				t.Fatalf("real peer was tampered with: %+v", p)
			}
		}
	}
	if !foundReal {
		t.Fatalf("real peer missing from cache: %+v", peers)
	}
}

func TestGoodbyeHoldAndRequeryDefeatsSpoofedGoodbye(t *testing.T) {
	bus := NewMemoryBus()
	advTransport := bus.Join("adv-live")
	browserTransport := bus.Join("browser-live")
	attackerTransport := bus.Join("attacker")
	defer advTransport.Close()
	defer browserTransport.Close()
	defer attackerTransport.Close()

	rec := Record{
		Instance:  "studio-a",
		NodeID:    "node-live",
		MeshID:    "mesh-alpha",
		HostName:  "studio-a.local.",
		Port:      51820,
		Addresses: []netip.Addr{netip.MustParseAddr("192.168.10.20")},
		TTL:       120,
	}
	adv, err := NewAdvertiser(rec, advTransport, nil)
	if err != nil {
		t.Fatalf("NewAdvertiser: %v", err)
	}

	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	if err := adv.Start(ctx); err != nil {
		t.Fatalf("adv.Start: %v", err)
	}

	browser := &Browser{
		Transport: browserTransport,
		Cache:     NewCache(),
	}

	// Initial discovery populates cache.
	peers, err := browser.Browse(ctx, 120*time.Millisecond, "mesh-alpha")
	if err != nil || len(peers) != 1 {
		t.Fatalf("initial browse: peers=%+v err=%v", peers, err)
	}

	// Part 1: Attacker injects a spoofed TTL=0 goodbye mid-browse (after initial query settled)
	// while adv is still alive. Browser must trigger re-query, live adv re-announces, and peer survives.
	spoofPkt, err := BuildGoodbye(rec, ServiceType)
	if err != nil {
		t.Fatalf("BuildGoodbye(spoof): %v", err)
	}
	spoofSent := make(chan error, 1)
	go func() {
		time.Sleep(50 * time.Millisecond)
		_, werr := attackerTransport.WriteTo(spoofPkt, nil)
		spoofSent <- werr
	}()

	if _, err := browser.Browse(ctx, 250*time.Millisecond, "mesh-alpha"); err != nil {
		t.Fatalf("Browse during spoofed goodbye: %v", err)
	}
	if err := <-spoofSent; err != nil {
		t.Fatalf("attacker WriteTo: %v", err)
	}
	survived := browser.Cache.Peers(time.Now().Add(GoodbyeHoldDuration+100*time.Millisecond), "mesh-alpha")
	if len(survived) != 1 || survived[0].NodeID != "node-live" {
		t.Fatalf("expected live peer to survive spoofed goodbye via RFC 6762 §10.1 re-query, got %+v", survived)
	}

	// Part 2: Genuine goodbye (adv stops, no re-announcement) holds for 1s and then evicts.
	if err := adv.Stop(); err != nil {
		t.Fatalf("adv.Stop: %v", err)
	}
	if _, err := browser.Browse(ctx, 150*time.Millisecond, "mesh-alpha"); err != nil {
		t.Fatalf("Browse after genuine goodbye: %v", err)
	}
	stillHeld := browser.Cache.Peers(time.Now(), "mesh-alpha")
	if len(stillHeld) != 1 {
		t.Fatalf("expected peer held during RFC 6762 §10.1 1s hold, got %+v", stillHeld)
	}
	evicted := browser.Cache.Peers(time.Now().Add(GoodbyeHoldDuration+50*time.Millisecond), "mesh-alpha")
	if len(evicted) != 0 {
		t.Fatalf("expected peer evicted after 1s hold with no re-announcement, got %+v", evicted)
	}
}

func TestMaxTTLClampingInParseAndCache(t *testing.T) {
	t0 := time.Date(2026, 12, 2, 14, 0, 0, 0, time.UTC)

	hugeTTL := uint32(0xFFFFFFFF)
	rec := Record{
		Instance:  "sticky",
		NodeID:    "node-sticky",
		MeshID:    "mesh-1",
		HostName:  "sticky.local.",
		Port:      51820,
		Addresses: []netip.Addr{netip.MustParseAddr("192.168.10.30")},
		TTL:       hugeTTL,
	}

	// ParseResponse must clamp TTL=0xFFFFFFFF down to MaxTTL (240s).
	pkt, err := BuildAnnouncement(rec, ServiceType, hugeTTL)
	if err != nil {
		t.Fatalf("BuildAnnouncement: %v", err)
	}
	parsed, err := ParseResponse(pkt, ServiceType, t0)
	if err != nil || len(parsed) != 1 {
		t.Fatalf("ParseResponse: recs=%+v err=%v", parsed, err)
	}
	if parsed[0].TTL != MaxTTL {
		t.Fatalf("expected ParseResponse TTL clamped to %d, got %d", MaxTTL, parsed[0].TTL)
	}

	// Direct Cache.Upsert must also clamp TTL=0xFFFFFFFF to MaxTTL and expire at t0 + MaxTTL.
	cache := NewCache()
	if !cache.Upsert(rec, t0) {
		t.Fatalf("Cache.Upsert failed")
	}
	beforeExpiry := cache.Peers(t0.Add(time.Duration(MaxTTL-1)*time.Second), "mesh-1")
	if len(beforeExpiry) != 1 || beforeExpiry[0].TTL != MaxTTL {
		t.Fatalf("expected peer alive with clamped TTL=%d before expiry, got %+v", MaxTTL, beforeExpiry)
	}
	atExpiry := cache.Peers(t0.Add(time.Duration(MaxTTL)*time.Second), "mesh-1")
	if len(atExpiry) != 0 {
		t.Fatalf("expected peer expired at t0+%ds, got %+v", MaxTTL, atExpiry)
	}
}

func TestCacheInsertTimeMeshFilterDefeatsForeignFlood(t *testing.T) {
	t0 := time.Date(2026, 12, 2, 15, 0, 0, 0, time.UTC)
	cache := NewCache()
	cache.SetMeshFilter("mesh-a")

	// Flood 300 foreign-mesh peers (> MaxCachedPeers) -> all rejected at insert time.
	for i := 0; i < 300; i++ {
		foreignMesh := "mesh-foreign"
		if i%3 == 0 {
			foreignMesh = ""
		}
		rec := Record{
			Instance:  fmt.Sprintf("foreign-%03d", i),
			NodeID:    fmt.Sprintf("node-foreign-%03d", i),
			MeshID:    foreignMesh,
			HostName:  fmt.Sprintf("foreign-%03d.local.", i),
			Port:      50000 + uint16(i),
			Addresses: []netip.Addr{netip.MustParseAddr("10.0.1.10")},
			TTL:       120,
		}
		if cache.Upsert(rec, t0) {
			t.Fatalf("expected foreign-mesh peer %d (mesh=%q) to be rejected at insert time", i, foreignMesh)
		}
	}
	if cache.Len() != 0 {
		t.Fatalf("expected empty cache after foreign-mesh flood, got %d", cache.Len())
	}

	// Valid mesh-a peer is still admitted with full capacity available.
	validA := Record{
		Instance:  "alpha",
		NodeID:    "node-alpha",
		MeshID:    "mesh-a",
		HostName:  "alpha.local.",
		Port:      51820,
		Addresses: []netip.Addr{netip.MustParseAddr("192.168.1.10")},
		TTL:       120,
	}
	if !cache.Upsert(validA, t0) {
		t.Fatalf("expected valid mesh-a peer to be admitted after foreign flood")
	}
	if got := cache.Peers(t0, "mesh-a"); len(got) != 1 || got[0].NodeID != "node-alpha" {
		t.Fatalf("unexpected mesh-a peers: %+v", got)
	}

	// Switching mesh filter immediately prunes entries from the old mesh.
	cache.SetMeshFilter("mesh-b")
	if cache.Len() != 0 {
		t.Fatalf("expected SetMeshFilter(mesh-b) to prune old mesh-a entries, got len %d", cache.Len())
	}

	// NewCacheWithMeshFilter enforces filter from construction.
	cacheB := NewCacheWithMeshFilter("mesh-b")
	if cacheB.Upsert(validA, t0) {
		t.Fatalf("expected NewCacheWithMeshFilter(mesh-b) to reject mesh-a peer")
	}
	validB := validA
	validB.NodeID = "node-beta"
	validB.MeshID = "mesh-b"
	if !cacheB.Upsert(validB, t0) {
		t.Fatalf("expected NewCacheWithMeshFilter(mesh-b) to admit mesh-b peer")
	}
}

func TestBrowserDropsOffLinkResponses(t *testing.T) {
	bus := NewMemoryBus()
	browserTransport := bus.JoinWithAddr(&net.UDPAddr{IP: net.IPv4(192, 168, 10, 10), Port: Port})
	offLinkTransport := bus.JoinWithAddr(&net.UDPAddr{IP: net.IPv4(8, 8, 8, 8), Port: Port})
	onLinkTransport := bus.JoinWithAddr(&net.UDPAddr{IP: net.IPv4(192, 168, 10, 20), Port: Port})
	defer browserTransport.Close()
	defer offLinkTransport.Close()
	defer onLinkTransport.Close()

	offLinkRec := Record{
		Instance:  "offlink-peer",
		NodeID:    "node-offlink",
		MeshID:    "mesh-alpha",
		HostName:  "offlink.local.",
		Port:      51820,
		Addresses: []netip.Addr{netip.MustParseAddr("192.168.10.99")},
		TTL:       120,
	}
	onLinkRec := Record{
		Instance:  "onlink-peer",
		NodeID:    "node-onlink",
		MeshID:    "mesh-alpha",
		HostName:  "onlink.local.",
		Port:      51821,
		Addresses: []netip.Addr{netip.MustParseAddr("192.168.10.20")},
		TTL:       120,
	}

	offPkt, err := BuildAnnouncement(offLinkRec, ServiceType, 120)
	if err != nil {
		t.Fatalf("BuildAnnouncement(offlink): %v", err)
	}
	onPkt, err := BuildAnnouncement(onLinkRec, ServiceType, 120)
	if err != nil {
		t.Fatalf("BuildAnnouncement(onlink): %v", err)
	}

	mcast, _ := net.ResolveUDPAddr("udp4", MulticastAddrV4)
	if _, err := offLinkTransport.SendTo(offPkt, mcast); err != nil {
		t.Fatalf("offLink SendTo: %v", err)
	}
	if _, err := onLinkTransport.SendTo(onPkt, mcast); err != nil {
		t.Fatalf("onLink SendTo: %v", err)
	}

	browser := &Browser{
		Transport:     browserTransport,
		Cache:         NewCache(),
		LocalPrefixes: []netip.Prefix{netip.MustParsePrefix("192.168.10.0/24")},
	}
	peers, err := browser.Browse(context.Background(), 150*time.Millisecond, "mesh-alpha")
	if err != nil {
		t.Fatalf("Browse: %v", err)
	}
	if len(peers) != 1 || peers[0].NodeID != "node-onlink" {
		t.Fatalf("expected only on-link peer (off-link 8.8.8.8:5353 dropped), got %+v", peers)
	}
}
