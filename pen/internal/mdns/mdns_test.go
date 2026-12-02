package mdns

import (
	"context"
	"encoding/binary"
	"errors"
	"net"
	"net/netip"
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

	// Goodbye (TTL=0) evicts beta immediately.
	goodbye := rec2
	goodbye.TTL = 0
	if !cache.Upsert(goodbye, t0.Add(36*time.Second)) {
		t.Fatalf("expected goodbye to evict beta")
	}
	if len(cache.Peers(t0.Add(36*time.Second), "")) != 0 {
		t.Fatalf("expected empty cache after goodbye")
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

	// Stop adv1 -> sends TTL=0 goodbye; browser picks it up and evicts adv1.
	if err := adv1.Stop(); err != nil {
		t.Fatalf("adv1.Stop: %v", err)
	}
	afterGoodbye, err := browser.Browse(ctx, 100*time.Millisecond, "")
	if err != nil {
		t.Fatalf("Browse after goodbye: %v", err)
	}
	if len(afterGoodbye) != 1 || afterGoodbye[0].Instance != "linux-box" {
		t.Fatalf("expected only linux-box after studio-a goodbye, got %+v", afterGoodbye)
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
