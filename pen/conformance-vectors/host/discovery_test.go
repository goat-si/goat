package host

// Lane P1-E (discovery) vectors for crates/goat2-pen-discovery. Go is the oracle: every case runs Go's own mdns,
// magicdns and directaddrs packages, and the results are written as JSON into the crate's tests/vectors directory
// (the lane owns only this file under pen/, so its JSON lives with the crate that reads it). Without
// -update-host-vectors each test checks that the files on disk are byte for byte what Go produces now.
//
// TestDiscoveryLiveHelper is not a check: it is the Go advertiser or browser the crate's live multicast test
// (tests/discovery_live.rs) starts as a child, and it skips unless that test sets GOAT2_PEN_DISCOVERY_HELPER.

import (
	"bufio"
	"bytes"
	"context"
	"crypto/ed25519"
	"crypto/tls"
	"crypto/x509"
	"crypto/x509/pkix"
	"encoding/binary"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"math/big"
	"math/rand/v2"
	"net"
	"net/netip"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"testing"
	"time"
	"unicode/utf8"

	"golang.org/x/net/dns/dnsmessage"
	"golang.org/x/net/ipv4"

	"github.com/goat-si/goat/apps/pen/internal/directaddrs"
	"github.com/goat-si/goat/apps/pen/internal/magicdns"
	"github.com/goat-si/goat/apps/pen/internal/mdns"
)

var discoveryVectorDir = filepath.Join("..", "..", "..", "crates", "goat2-pen-discovery", "tests", "vectors")

// discoveryCheckVector writes v as indented JSON with -update-host-vectors, and otherwise compares it to the file.
func discoveryCheckVector(t *testing.T, file string, v any) {
	t.Helper()
	b, err := json.MarshalIndent(v, "", "  ")
	if err != nil {
		t.Fatal(err)
	}
	b = append(b, '\n')
	path := filepath.Join(discoveryVectorDir, file)
	if *updateHostVectors {
		if err := os.MkdirAll(discoveryVectorDir, 0o755); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(path, b, 0o644); err != nil {
			t.Fatal(err)
		}
		return
	}
	got, err := os.ReadFile(path)
	if err != nil {
		t.Fatalf("%s: %v (regenerate with go test ./conformance-vectors/host -update-host-vectors)", path, err)
	}
	if !bytes.Equal(got, b) {
		t.Fatalf("%s differs from what Go produces now (regenerate with -update-host-vectors)", path)
	}
}

// ---- mDNS records and messages as JSON ----

// discoveryText is s as text in the same bytes on every Go version: each byte that does not start a valid UTF-8
// sequence becomes one U+FFFD, as ranging over the string reads it. encoding/json writes such a byte as the escape
// \ufffd up to Go 1.26 and as the raw character from Go 1.27 on, so no string reaches it invalid.
func discoveryText(s string) string {
	if utf8.ValidString(s) {
		return s
	}
	return string([]rune(s))
}

func discoveryTexts(ss []string) []string {
	out := []string{}
	for _, s := range ss {
		out = append(out, discoveryText(s))
	}
	return out
}

type discoveryRecord struct {
	Instance string            `json:"instance"`
	Node     string            `json:"node"`
	Mesh     string            `json:"mesh"`
	Host     string            `json:"host"`
	Port     uint16            `json:"port"`
	Ver      string            `json:"ver"`
	Caps     []string          `json:"caps"`
	Addrs    []string          `json:"addrs"`
	TXT      map[string]string `json:"txt"`
	TTL      uint32            `json:"ttl"`
}

func discoveryRecordOut(r mdns.Record) discoveryRecord {
	out := discoveryRecord{
		Instance: discoveryText(r.Instance), Node: discoveryText(r.NodeID), Mesh: discoveryText(r.MeshID),
		Host: discoveryText(r.HostName), Port: r.Port, Ver: discoveryText(r.Version), Caps: discoveryTexts(r.Caps),
		Addrs: []string{}, TXT: map[string]string{}, TTL: r.TTL,
	}
	for _, a := range r.Addresses {
		out.Addrs = append(out.Addrs, a.String())
	}
	// In raw key order, so two raw keys that read as the same text always leave the same value.
	keys := make([]string, 0, len(r.TXT))
	for k := range r.TXT {
		keys = append(keys, k)
	}
	sort.Strings(keys)
	for _, k := range keys {
		out.TXT[discoveryText(k)] = discoveryText(r.TXT[k])
	}
	return out
}

func discoveryRecordIn(d discoveryRecord) mdns.Record {
	r := mdns.Record{
		Instance: d.Instance, NodeID: d.Node, MeshID: d.Mesh, HostName: d.Host, Port: d.Port, Version: d.Ver, TTL: d.TTL,
	}
	if len(d.Caps) > 0 {
		r.Caps = append([]string(nil), d.Caps...)
	}
	for _, a := range d.Addrs {
		r.Addresses = append(r.Addresses, netip.MustParseAddr(a))
	}
	if len(d.TXT) > 0 {
		r.TXT = map[string]string{}
		for k, v := range d.TXT {
			r.TXT[k] = v
		}
	}
	return r
}

func discoveryRecordsOut(rs []mdns.Record) []discoveryRecord {
	out := []discoveryRecord{}
	for _, r := range rs {
		out = append(out, discoveryRecordOut(r))
	}
	return out
}

type discoverySRV struct {
	Priority uint16 `json:"priority"`
	Weight   uint16 `json:"weight"`
	Port     uint16 `json:"port"`
	Target   string `json:"target"`
}

type discoveryRR struct {
	Name   string        `json:"name"`
	Type   uint16        `json:"type"`
	Class  uint16        `json:"class"`
	TTL    uint32        `json:"ttl"`
	RData  string        `json:"rdata"`
	Target string        `json:"target"`
	SRV    *discoverySRV `json:"srv"`
	TXT    []string      `json:"txt"`
	Addr   string        `json:"addr"`
}

type discoveryQuestion struct {
	Name  string `json:"name"`
	Type  uint16 `json:"type"`
	Class uint16 `json:"class"`
}

type discoveryMessage struct {
	Header      [6]uint16           `json:"header"`
	Questions   []discoveryQuestion `json:"questions"`
	Answers     []discoveryRR       `json:"answers"`
	Authorities []discoveryRR       `json:"authorities"`
	Additionals []discoveryRR       `json:"additionals"`
}

func discoveryRRsOut(rrs []mdns.ResourceRecord) []discoveryRR {
	out := []discoveryRR{}
	for _, rr := range rrs {
		d := discoveryRR{Name: discoveryText(rr.Name), Type: rr.Type, Class: rr.Class, TTL: rr.TTL,
			RData: hex.EncodeToString(rr.RData), Target: discoveryText(rr.Target), TXT: []string{}}
		if rr.SRV != nil {
			d.SRV = &discoverySRV{rr.SRV.Priority, rr.SRV.Weight, rr.SRV.Port, discoveryText(rr.SRV.Target)}
		}
		for _, s := range rr.TXT {
			d.TXT = append(d.TXT, hex.EncodeToString([]byte(s)))
		}
		if rr.Addr.IsValid() {
			d.Addr = rr.Addr.String()
		}
		out = append(out, d)
	}
	return out
}

func discoveryMessageOut(m *mdns.Message) *discoveryMessage {
	h := m.Header
	out := &discoveryMessage{
		Header:    [6]uint16{h.ID, h.Flags, h.QDCount, h.ANCount, h.NSCount, h.ARCount},
		Questions: []discoveryQuestion{}, Answers: discoveryRRsOut(m.Answers),
		Authorities: discoveryRRsOut(m.Authorities), Additionals: discoveryRRsOut(m.Additionals),
	}
	for _, q := range m.Questions {
		out.Questions = append(out.Questions, discoveryQuestion{discoveryText(q.Name), q.Type, q.Class})
	}
	return out
}

func discoveryWireErr(err error) string {
	for _, e := range []struct {
		name string
		err  error
	}{
		{"ErrPacketTooShort", mdns.ErrPacketTooShort}, {"ErrInvalidName", mdns.ErrInvalidName},
		{"ErrLabelTooLong", mdns.ErrLabelTooLong}, {"ErrNameTooLong", mdns.ErrNameTooLong},
		{"ErrCompressionLoop", mdns.ErrCompressionLoop}, {"ErrCompressionBounds", mdns.ErrCompressionBounds},
		{"ErrMalformedRecord", mdns.ErrMalformedRecord}, {"ErrRecordCountTooHigh", mdns.ErrRecordCountTooHigh},
	} {
		if errors.Is(err, e.err) {
			return e.name
		}
	}
	return "other: " + err.Error()
}

// ---- hand-made packets ----

func discoveryName(labels ...string) []byte {
	var b []byte
	for _, l := range labels {
		b = append(b, byte(len(l)))
		b = append(b, l...)
	}
	return append(b, 0)
}

func discoveryHeader(id, flags, qd, an, ns, ar uint16) []byte {
	b := make([]byte, 12)
	for i, v := range []uint16{id, flags, qd, an, ns, ar} {
		binary.BigEndian.PutUint16(b[2*i:], v)
	}
	return b
}

func discoveryRawRR(name []byte, typ, class uint16, ttl uint32, rdata []byte) []byte {
	b := append([]byte(nil), name...)
	b = binary.BigEndian.AppendUint16(b, typ)
	b = binary.BigEndian.AppendUint16(b, class)
	b = binary.BigEndian.AppendUint32(b, ttl)
	b = binary.BigEndian.AppendUint16(b, uint16(len(rdata)))
	return append(b, rdata...)
}

func discoveryTXTData(entries ...string) []byte {
	var b []byte
	for _, e := range entries {
		b = append(b, byte(len(e)))
		b = append(b, e...)
	}
	return b
}

func discoverySRVData(port uint16, target []byte) []byte {
	b := []byte{0, 0, 0, 0}
	b = binary.BigEndian.AppendUint16(b, port)
	return append(b, target...)
}

var (
	discoverySvcName = discoveryName("_pen", "_tcp", "local")
	discoveryRecA    = mdns.Record{
		Instance: "node-a", NodeID: "n-a", MeshID: "m1", Port: 7000, Version: "1.2.3", Caps: []string{"direct", "v2"},
		Addresses: []netip.Addr{netip.MustParseAddr("10.0.0.2"), netip.MustParseAddr("fd00::2"),
			netip.MustParseAddr("::ffff:10.0.0.3")},
		TXT: map[string]string{"x": "1", "node": "replaced"}, TTL: 120,
	}
)

func discoveryMust(b []byte, err error) []byte {
	if err != nil {
		panic(err)
	}
	return b
}

// discoveryResponse builds a response with PTR, SRV (port 7000), TXT and A/AAAA records of one instance.
func discoveryResponse(instance string, ttl uint32, txt []string, addrs ...[]byte) []byte {
	inst := append(discoveryName(instance)[:len(instance)+1], discoverySvcName...)
	host := discoveryName(instance, "local")
	b := discoveryHeader(0, mdns.FlagResponse|mdns.FlagAuth, 0, 1, 0, uint16(2+len(addrs)))
	b = append(b, discoveryRawRR(discoverySvcName, mdns.TypePTR, mdns.ClassIN, ttl, inst)...)
	b = append(b, discoveryRawRR(inst, mdns.TypeSRV, mdns.ClassCacheFlush, ttl, discoverySRVData(7000, host))...)
	b = append(b, discoveryRawRR(inst, mdns.TypeTXT, mdns.ClassCacheFlush, ttl, discoveryTXTData(txt...))...)
	for _, a := range addrs {
		typ := mdns.TypeA
		if len(a) == 16 {
			typ = mdns.TypeAAAA
		}
		b = append(b, discoveryRawRR(host, typ, mdns.ClassCacheFlush, ttl, a)...)
	}
	return b
}

type discoveryPacket struct {
	Name string
	Pkt  []byte
}

func discoveryPointers(n int) []byte {
	var c []byte
	for i := 0; i < n; i++ {
		off := 12 + 2*(i+1)
		c = append(c, 0xC0|byte(off>>8), byte(off))
	}
	return append(c, discoveryName("end")...)
}

func discoveryHandPackets() []discoveryPacket {
	var ps []discoveryPacket
	add := func(name string, b []byte) { ps = append(ps, discoveryPacket{name, b}) }

	add("query default", discoveryMust(mdns.BuildQuery("")))
	add("query other service", discoveryMust(mdns.BuildQuery("_Other._udp.local")))
	add("announcement", discoveryMust(mdns.BuildAnnouncement(discoveryRecA, "", 120)))
	add("goodbye", discoveryMust(mdns.BuildGoodbye(discoveryRecA, "")))
	add("legacy reply", discoveryMust(mdns.BuildLegacyUnicastReply(0x1234, []mdns.Question{
		{Name: "_PEN._tcp.local", Type: mdns.TypePTR, Class: 0x8001}}, discoveryRecA, "", 120)))

	// Compression: every name after the first points back into the packet.
	{
		b := discoveryHeader(0, mdns.FlagResponse, 0, 1, 0, 4)
		b = append(b, discoveryRawRR(discoverySvcName, mdns.TypePTR, mdns.ClassIN, 120, nil)...)
		rdStart := len(b)
		inst := []byte{6, 'n', 'o', 'd', 'e', '-', 'c', 0xC0, 12}
		b = append(b, inst...)
		binary.BigEndian.PutUint16(b[rdStart-2:], uint16(len(inst)))
		ptrInst := []byte{0xC0 | byte(rdStart>>8), byte(rdStart)}
		srvTarget := len(b) + len(ptrInst) + 10 + 6
		host := []byte{6, 'h', 'o', 's', 't', '-', 'c', 0xC0, 22} // "local." inside _pen._tcp.local. at 12+10
		b = append(b, discoveryRawRR(ptrInst, mdns.TypeSRV, mdns.ClassCacheFlush, 120, discoverySRVData(7100, host))...)
		b = append(b, discoveryRawRR(ptrInst, mdns.TypeTXT, mdns.ClassCacheFlush, 120,
			discoveryTXTData("node=n-c", "mesh=m1", "caps=a, b"))...)
		ptrHost := []byte{0xC0 | byte(srvTarget>>8), byte(srvTarget)}
		b = append(b, discoveryRawRR(ptrHost, mdns.TypeA, mdns.ClassCacheFlush, 120, []byte{192, 168, 1, 7})...)
		b = append(b, discoveryRawRR(ptrHost, mdns.TypeAAAA, mdns.ClassCacheFlush, 120,
			netip.MustParseAddr("fe80::7").AsSlice())...)
		add("compressed response", b)
	}

	q := func(name []byte) []byte {
		b := discoveryHeader(0, 0, 1, 0, 0, 0)
		b = append(b, name...)
		return append(b, 0, 12, 0, 1)
	}
	add("pointer to itself", q([]byte{0xC0, 12}))
	add("pointer cycle", q([]byte{0xC0, 14, 0xC0, 12}))
	add("pointer out of bounds", q([]byte{0xC0, 0xFF}))
	add("seventeen pointer jumps", q(discoveryPointers(17)))
	add("sixteen pointer jumps", q(discoveryPointers(16)))
	add("reserved label 0x40", q([]byte{0x41, 'a', 0}))
	add("reserved label 0x80", q([]byte{0x81, 'a', 0}))
	{
		l := strings.Repeat("a", 63)
		add("name over 255 bytes", q(discoveryName(l, l, l, l, "b")))
		add("name of 255 bytes", q(discoveryName(l, l, l, strings.Repeat("a", 61))))
	}
	add("record count over 128", discoveryHeader(0, 0, 129, 0, 0, 0))
	add("header of 11 bytes", discoveryHeader(0, 0, 0, 0, 0, 0)[:11])
	add("question without type", append(discoveryHeader(0, 0, 1, 0, 0, 0), discoverySvcName...))
	add("label past the end", q([]byte{5, 'a', 'b'})[:15])
	{
		resp := func(rrs ...[]byte) []byte {
			b := discoveryHeader(0, mdns.FlagResponse, 0, uint16(len(rrs)), 0, 0)
			for _, r := range rrs {
				b = append(b, r...)
			}
			return b
		}
		inst := discoveryName("i", "_pen", "_tcp", "local")
		rr := discoveryRawRR(inst, mdns.TypeTXT, 1, 120, discoveryTXTData("node=x"))
		add("rdata past the end", resp(rr[:len(rr)-2]))
		add("record header cut", resp(rr[:len(inst)+6]))
		add("ptr trailing bytes", resp(discoveryRawRR(discoverySvcName, mdns.TypePTR, 1, 120, append(append([]byte(nil), inst...), 1))))
		add("srv rdata of 6 bytes", resp(discoveryRawRR(inst, mdns.TypeSRV, 1, 120, []byte{0, 0, 0, 0, 0, 1})))
		add("srv trailing bytes", resp(discoveryRawRR(inst, mdns.TypeSRV, 1, 120,
			append(discoverySRVData(1, discoveryName("h", "local")), 9))))
		add("a of 5 bytes", resp(discoveryRawRR(inst, mdns.TypeA, 1, 120, []byte{1, 2, 3, 4, 5})))
		add("aaaa of 4 bytes", resp(discoveryRawRR(inst, mdns.TypeAAAA, 1, 120, []byte{1, 2, 3, 4})))
		add("txt entry cut", resp(discoveryRawRR(inst, mdns.TypeTXT, 1, 120, []byte{5, 'a', 'b'})))
		add("unknown type kept raw", resp(discoveryRawRR(inst, 99, 1, 120, []byte{1, 2, 3})))
		add("empty rdata txt", resp(discoveryRawRR(inst, mdns.TypeTXT, 1, 120, nil)))
		add("ptr to another service", resp(discoveryRawRR(discoveryName("_x", "_tcp", "local"), mdns.TypePTR, 1, 120,
			discoveryName("i", "_x", "_tcp", "local"))))
	}
	{
		var many []string
		for i := 0; i < 40; i++ {
			many = append(many, fmt.Sprintf("k%02d=%s", i, strings.Repeat("v", 6)))
		}
		add("txt over 32 entries", discoveryResponse("txt-many", 120, append([]string{"node=n-t"}, many...), []byte{10, 0, 0, 9}))
		var big []string
		for i := 0; i < 9; i++ {
			big = append(big, fmt.Sprintf("b%d=%s", i, strings.Repeat("x", 245)))
		}
		add("txt over 2048 bytes", discoveryResponse("txt-big", 120, append([]string{"node=n-b"}, big...), []byte{10, 0, 0, 9}))
		caps := "caps= a, ,b,,c"
		for i := 0; i < 20; i++ {
			caps += fmt.Sprintf(",c%d", i)
		}
		add("txt keys and caps", discoveryResponse("txt-keys", 120,
			[]string{"node", "=v", "", "mesh=m1", caps, "ver=", "node=n-k", "flag"}, []byte{10, 0, 0, 9}))
		add("invalid utf-8", discoveryResponse("Bad\xffName", 120, []string{"node=n\xfe\xff", "mesh=m\xe2\x82", "k\xff=v"},
			[]byte{10, 0, 0, 9}))
		add("upper case names", bytes.ToUpper(discoveryResponse("upper", 120, []string{"node=n-u"}, []byte{10, 0, 0, 9})))
		add("poisoned addresses", discoveryResponse("poison", 120, []string{"node=n-p"}, []byte{127, 0, 0, 1},
			[]byte{224, 0, 0, 251}))
		add("poisoned goodbye", discoveryResponse("poison", 0, []string{"node=n-p"}, []byte{127, 0, 0, 1}))
		add("ttl clamp", discoveryResponse("long", 100000, []string{"node=n-l"}, []byte{10, 0, 0, 9}))
		var addrs [][]byte
		for _, s := range []string{"169.254.169.254", "255.255.255.255", "0.1.2.3", "239.1.1.1", "10.0.0.1", "10.0.0.1",
			"fd00:ec2::254", "::1", "ff02::fb", "::ffff:10.0.0.2", "10.0.0.3", "10.0.0.4", "10.0.0.5", "10.0.0.6",
			"10.0.0.7", "10.0.0.8", "10.0.0.9", "10.0.0.10"} {
			addrs = append(addrs, netip.MustParseAddr(s).AsSlice())
		}
		add("address filtering", discoveryResponse("addrs", 120, []string{"node=n-a2"}, addrs...))
	}
	{
		inst := discoveryName("solo", "_pen", "_tcp", "local")
		b := discoveryHeader(0, mdns.FlagResponse, 0, 0, 2, 0)
		b = append(b, discoveryRawRR(inst, mdns.TypeTXT, 1, 30, discoveryTXTData("node=n-s"))...)
		b = append(b, discoveryRawRR(discoverySvcName, mdns.TypePTR, 1, 50, inst)...)
		add("authority section", b)
		b2 := discoveryHeader(0, mdns.FlagResponse, 0, 1, 0, 0)
		b2 = append(b2, discoveryRawRR(inst, mdns.TypeTXT, 1, 30, discoveryTXTData("mesh=m1"))...)
		add("txt without node or port", b2)
		b3 := discoveryHeader(0, 0, 0, 1, 0, 0)
		b3 = append(b3, discoveryRawRR(inst, mdns.TypeTXT, 1, 30, discoveryTXTData("node=n-q"))...)
		add("query carrying answers", b3)
		add("response without records", discoveryHeader(7, mdns.FlagResponse, 0, 0, 0, 0))
	}
	return ps
}

// discoveryFuzzPackets mutates valid packets with a fixed seed: byte flips, cuts, inserts, pointers and counts.
func discoveryFuzzPackets(base []discoveryPacket, n int) []discoveryPacket {
	r := rand.New(rand.NewPCG(0x9e3779b97f4a7c15, 0x50e))
	var out []discoveryPacket
	for i := 0; i < n; i++ {
		src := base[r.IntN(len(base))]
		b := append([]byte(nil), src.Pkt...)
		if len(b) < 12 {
			continue
		}
		op := r.IntN(5)
		switch op {
		case 0:
			for j := 0; j <= r.IntN(3); j++ {
				b[r.IntN(len(b))] ^= byte(1 << r.IntN(8))
			}
		case 1:
			b = b[:r.IntN(len(b))]
		case 2:
			at := r.IntN(len(b))
			b = append(b[:at], append([]byte{byte(r.IntN(256))}, b[at:]...)...)
		case 3:
			if len(b) > 12 {
				b[12+r.IntN(len(b)-12)] = 0xC0
			}
		case 4:
			binary.BigEndian.PutUint16(b[6:], uint16(r.IntN(8)))
		}
		out = append(out, discoveryPacket{fmt.Sprintf("fuzz %03d (%s, op %d)", i, src.Name, op), b})
	}
	return out
}

type discoveryMessageVector struct {
	Name     string            `json:"name"`
	Hex      string            `json:"hex"`
	Decoded  *discoveryMessage `json:"decoded"`
	Err      string            `json:"err"`
	Records  []discoveryRecord `json:"records"`
	ParseErr string            `json:"parse_err"`
}

type discoveryBuildVector struct {
	Kind      string              `json:"kind"`
	Service   string              `json:"service"`
	TTL       uint32              `json:"ttl"`
	QueryID   uint16              `json:"query_id"`
	Questions []discoveryQuestion `json:"questions"`
	Record    discoveryRecord     `json:"record"`
	Hex       string              `json:"hex"`
	Err       string              `json:"err"`
}

type discoveryStringVector struct {
	In  string `json:"in"`
	Arg string `json:"arg"`
	Out string `json:"out"`
	Err string `json:"err"`
}

type discoveryBoolVector struct {
	In       string   `json:"in"`
	Prefixes []string `json:"prefixes"`
	Out      bool     `json:"out"`
}

type discoveryMDNSFile struct {
	Note         string                   `json:"note"`
	Normalize    []discoveryStringVector  `json:"normalize"`
	FullInstance []discoveryStringVector  `json:"full_instance"`
	EncodeName   []discoveryStringVector  `json:"encode_name"`
	PeerAddr     []discoveryBoolVector    `json:"peer_addr"`
	OnLinkSource []discoveryBoolVector    `json:"on_link_source"`
	Build        []discoveryBuildVector   `json:"build"`
	Messages     []discoveryMessageVector `json:"messages"`
}

func TestDiscoveryMDNSVectors(t *testing.T) {
	f := discoveryMDNSFile{Note: "Written by pen/conformance-vectors/host/discovery_test.go from pen/internal/mdns; " +
		"checked by crates/goat2-pen-discovery/tests/discovery_vectors.rs."}
	for _, s := range []string{"", ".", " ", "  Foo.Local  ", "a", "A.B.", "_PEN._tcp.local", "\u212A.local", "\u0130x",
		"ÄÖ.local", "x..y", "x\xffY", "\u00a0pad\u2003"} {
		f.Normalize = append(f.Normalize, discoveryStringVector{In: discoveryText(s), Out: discoveryText(mdns.NormalizeName(s))})
	}
	for _, c := range [][2]string{{"node-a", ""}, {"Node-A", "_pen._tcp.local"}, {"", "_pen._tcp.local."},
		{"x._pen._tcp.local", "_pen._tcp.local."}, {"X._PEN._TCP.LOCAL.", "_pen._tcp.local."}, {" spaced. ", "_Svc._udp"},
		{"x._pen._tcp.local.", "_pen._tcp.local"}} {
		f.FullInstance = append(f.FullInstance, discoveryStringVector{In: c[0], Arg: c[1], Out: mdns.FullInstanceName(c[0], c[1])})
	}
	for _, s := range []string{"", ".", "a", "a.", "a.b.c.", "a..b", ".a", strings.Repeat("x", 63) + ".y",
		strings.Repeat("x", 64), strings.Repeat(strings.Repeat("x", 63)+".", 4), strings.Repeat(strings.Repeat("x", 62)+".", 4)} {
		v := discoveryStringVector{In: s}
		if b, err := mdns.EncodeName(s); err != nil {
			v.Err = discoveryWireErr(err)
		} else {
			v.Out = hex.EncodeToString(b)
		}
		f.EncodeName = append(f.EncodeName, v)
	}
	for _, s := range []string{"10.0.0.1", "192.168.1.1", "100.64.0.1", "8.8.8.8", "0.0.0.0", "0.1.2.3", "127.0.0.1",
		"224.0.0.251", "239.255.255.250", "255.255.255.255", "169.254.169.254", "169.254.1.1", "::", "::1", "fe80::1",
		"ff02::fb", "ff01::1", "fd00:ec2::254", "fd00::1", "2001:db8::1", "::ffff:127.0.0.1", "::ffff:10.0.0.1"} {
		f.PeerAddr = append(f.PeerAddr, discoveryBoolVector{In: s, Prefixes: []string{}, Out: mdns.IsValidPeerAddr(netip.MustParseAddr(s))})
	}
	prefixes := []string{"10.0.0.0/8", "192.168.1.0/24", "fd00::/8"}
	var parsed []netip.Prefix
	for _, p := range prefixes {
		parsed = append(parsed, netip.MustParsePrefix(p))
	}
	for _, s := range []string{"10.1.2.3:5353", "10.1.2.3:40000", "192.168.1.9:5353", "192.168.2.9:5353", "[fe80::9]:5353",
		"[fd00::9]:5353", "[fe00::9]:5353", "[::ffff:10.0.0.1]:5353", "0.0.0.0:5353", "255.255.255.255:5353",
		"169.254.169.254:5353", "224.0.0.251:5353", "127.0.0.1:5353", "[::1]:5353", "mem"} {
		var src net.Addr
		if s != "mem" {
			src = net.UDPAddrFromAddrPort(netip.MustParseAddrPort(s))
		}
		f.OnLinkSource = append(f.OnLinkSource, discoveryBoolVector{In: s, Prefixes: prefixes,
			Out: mdns.IsValidOnLinkSource(src, parsed)})
	}
	f.OnLinkSource = append(f.OnLinkSource, discoveryBoolVector{In: "10.1.2.3:5353", Prefixes: []string{"192.168.0.0/16"},
		Out: mdns.IsValidOnLinkSource(net.UDPAddrFromAddrPort(netip.MustParseAddrPort("10.1.2.3:5353")),
			[]netip.Prefix{netip.MustParsePrefix("192.168.0.0/16")})})

	recs := []mdns.Record{
		discoveryRecA,
		{Instance: "Node-B.", HostName: "HostB.Local", Port: 1, TXT: map[string]string{"": "x", "a": ""},
			Addresses: []netip.Addr{netip.MustParseAddr("192.168.1.4")}},
		{NodeID: "n-c", MeshID: "m2", Addresses: []netip.Addr{netip.MustParseAddr("2001:db8::c")}},
		{},
		{Instance: strings.Repeat("i", 64), Addresses: []netip.Addr{netip.MustParseAddr("10.0.0.1")}},
		{Instance: "t", TXT: map[string]string{"k": strings.Repeat("v", 300)}},
		{Instance: "x._pen._tcp.local", Port: 9},
		{Instance: "noaddr", NodeID: "n-n", Port: 5},
	}
	questions := []mdns.Question{{Name: "_PEN._tcp.local", Type: mdns.TypePTR, Class: 0x8001}}
	for i := 0; i < 10; i++ {
		questions = append(questions, mdns.Question{Name: fmt.Sprintf("q%d.local", i), Type: mdns.TypeSRV, Class: 1})
	}
	for _, rec := range recs {
		for _, k := range []struct {
			kind    string
			service string
			ttl     uint32
			id      uint16
			qs      []mdns.Question
		}{{"announce", "", 120, 0, nil}, {"announce", "_Svc._udp", 4500, 0, nil}, {"goodbye", "", 0, 0, nil},
			{"legacy", "", 120, 0xBEEF, questions}, {"legacy", "", 5, 7, questions[:1]}} {
			v := discoveryBuildVector{Kind: k.kind, Service: k.service, TTL: k.ttl, QueryID: k.id,
				Questions: []discoveryQuestion{}, Record: discoveryRecordOut(rec)}
			for _, q := range k.qs {
				v.Questions = append(v.Questions, discoveryQuestion{q.Name, q.Type, q.Class})
			}
			var b []byte
			var err error
			switch k.kind {
			case "announce":
				b, err = mdns.BuildAnnouncement(rec, k.service, k.ttl)
			case "goodbye":
				b, err = mdns.BuildGoodbye(rec, k.service)
			case "legacy":
				b, err = mdns.BuildLegacyUnicastReply(k.id, k.qs, rec, k.service, k.ttl)
			}
			if err != nil {
				v.Err = discoveryWireErr(err)
			} else {
				v.Hex = hex.EncodeToString(b)
			}
			f.Build = append(f.Build, v)
		}
	}
	for _, s := range []string{"", "   ", "_x._tcp", "_X._TCP.LOCAL."} {
		f.Build = append(f.Build, discoveryBuildVector{Kind: "query", Service: s, Questions: []discoveryQuestion{},
			Record: discoveryRecordOut(mdns.Record{}), Hex: hex.EncodeToString(discoveryMust(mdns.BuildQuery(s)))})
	}

	hand := discoveryHandPackets()
	packets := append(hand, discoveryFuzzPackets(hand, 400)...)
	now := time.Unix(1_700_000_000, 0)
	for _, p := range packets {
		v := discoveryMessageVector{Name: p.Name, Hex: hex.EncodeToString(p.Pkt)}
		if m, err := mdns.DecodeMessage(p.Pkt); err != nil {
			v.Err = discoveryWireErr(err)
		} else {
			v.Decoded = discoveryMessageOut(m)
		}
		if rs, err := mdns.ParseResponse(p.Pkt, "", now); err != nil {
			v.ParseErr = discoveryWireErr(err)
		} else {
			v.Records = discoveryRecordsOut(rs)
		}
		f.Messages = append(f.Messages, v)
	}
	discoveryCheckVector(t, "discovery-mdns.json", f)
}

// ---- cache scenarios ----

type discoveryCacheOp struct {
	Op     string           `json:"op"`
	AtMS   int64            `json:"at_ms"`
	Mesh   string           `json:"mesh"`
	Record *discoveryRecord `json:"record"`
	Out    any              `json:"out"`
}

type discoveryCacheScenario struct {
	Name       string             `json:"name"`
	MeshFilter string             `json:"mesh_filter"`
	Ops        []discoveryCacheOp `json:"ops"`
}

// discoveryRunCache runs ops against a fresh Go cache and fills in each op's result.
func discoveryRunCache(s discoveryCacheScenario) discoveryCacheScenario {
	c := mdns.NewCacheWithMeshFilter(s.MeshFilter)
	t0 := time.Unix(1_700_000_000, 0)
	at := func(ms int64) time.Time { return t0.Add(time.Duration(ms) * time.Millisecond) }
	ops := make([]discoveryCacheOp, len(s.Ops))
	copy(ops, s.Ops)
	for i := range ops {
		op := &ops[i]
		switch op.Op {
		case "upsert":
			op.Out = c.Upsert(discoveryRecordIn(*op.Record), at(op.AtMS))
		case "peers":
			op.Out = discoveryRecordsOut(c.Peers(at(op.AtMS), op.Mesh))
		case "prune":
			op.Out = c.Prune(at(op.AtMS))
		case "take_requery":
			op.Out = c.TakeRequeryNeeded()
		case "set_mesh_filter":
			c.SetMeshFilter(op.Mesh)
		case "len":
			op.Out = c.Len()
		default:
			panic(op.Op)
		}
	}
	s.Ops = ops
	return s
}

func discoveryRec(inst, node, mesh string, port uint16, ttl uint32, addrs ...string) *discoveryRecord {
	r := discoveryRecord{Instance: inst, Node: node, Mesh: mesh, Port: port, TTL: ttl, Caps: []string{},
		Addrs: append([]string{}, addrs...), TXT: map[string]string{}}
	return &r
}

func discoveryCacheScenarios() []discoveryCacheScenario {
	up := func(ms int64, r *discoveryRecord) discoveryCacheOp {
		return discoveryCacheOp{Op: "upsert", AtMS: ms, Record: r}
	}
	peers := func(ms int64, mesh string) discoveryCacheOp {
		return discoveryCacheOp{Op: "peers", AtMS: ms, Mesh: mesh}
	}
	take := discoveryCacheOp{Op: "take_requery"}
	ln := discoveryCacheOp{Op: "len"}
	a := discoveryRec("node-a", "n-a", "m1", 7000, 120, "10.0.0.2")
	var ss []discoveryCacheScenario
	ss = append(ss, discoveryCacheScenario{Name: "expiry at ttl", Ops: []discoveryCacheOp{
		up(0, a), peers(119_999, ""), peers(120_000, ""), ln, {Op: "prune", AtMS: 120_000}}})
	ss = append(ss, discoveryCacheScenario{Name: "ttl clamp", Ops: []discoveryCacheOp{
		up(0, discoveryRec("long", "n-l", "m1", 1, 100000, "10.0.0.3")), peers(239_999, ""), peers(240_000, "")}})
	ss = append(ss, discoveryCacheScenario{Name: "goodbye hold", MeshFilter: "m1", Ops: []discoveryCacheOp{
		up(0, a), take, up(5000, discoveryRec("node-a", "n-a", "m1", 0, 0)), take, take,
		up(5500, discoveryRec("node-a", "n-a", "", 0, 0)), take, peers(5999, ""), peers(6000, ""),
		up(7000, discoveryRec("node-a", "n-a", "m1", 0, 0))}})
	ss = append(ss, discoveryCacheScenario{Name: "goodbye of another mesh", Ops: []discoveryCacheOp{
		up(0, a), up(10, discoveryRec("node-a", "n-a", "m2", 0, 0)), take, peers(2000, "")}})
	ss = append(ss, discoveryCacheScenario{Name: "mesh filter", MeshFilter: "m1", Ops: []discoveryCacheOp{
		up(0, discoveryRec("x", "n-x", "m2", 1, 120, "10.0.0.4")), up(0, discoveryRec("y", "n-y", "", 1, 120, "10.0.0.5")),
		up(0, a), ln, {Op: "set_mesh_filter", Mesh: "m9"}, ln, {Op: "set_mesh_filter", Mesh: ""},
		up(1, discoveryRec("x", "n-x", "m2", 1, 120, "10.0.0.4")), peers(2, ""), peers(2, "m2")}})
	ss = append(ss, discoveryCacheScenario{Name: "instance key never shadows a node", Ops: []discoveryCacheOp{
		up(0, discoveryRec("Shared", "n-s", "m1", 1, 120, "10.0.0.6")), up(1, discoveryRec("shared", "", "m1", 2, 120, "10.0.0.7")),
		up(2, discoveryRec("other", "", "m1", 3, 120, "10.0.0.8")), up(3, discoveryRec("other", "n-o", "m1", 4, 120, "10.0.0.9")),
		peers(4, "")}})
	ss = append(ss, discoveryCacheScenario{Name: "update merges", Ops: []discoveryCacheOp{
		up(0, &discoveryRecord{Instance: "m", Node: "N-M", Mesh: "m1", Host: "h.local.", Port: 9, Ver: "1", TTL: 120,
			Caps: []string{" a ", "", "b"}, Addrs: []string{"10.0.0.10", "::ffff:10.0.0.10", "127.0.0.1"},
			TXT: map[string]string{"k": "v"}}),
		up(1, discoveryRec("", "n-m", "", 0, 60)), peers(2, ""),
		up(3, discoveryRec("m", "n-m", "m2", 1, 60, "10.0.0.11")), peers(4, ""),
		up(5, discoveryRec("m", "n-m", "m1", 1, 60, "127.0.0.1", "0.0.0.0")), peers(6, "")}})
	ss = append(ss, discoveryCacheScenario{Name: "no key", Ops: []discoveryCacheOp{up(0, discoveryRec(" ", " ", "m1", 1, 120)), ln}})
	{
		big := discoveryRec("big", "n-big", "m1", 1, 120, "10.0.1.1")
		for i := 0; i < 20; i++ {
			big.Caps = append(big.Caps, fmt.Sprintf(" c%d", i))
		}
		for i := 0; i < 40; i++ {
			big.TXT[fmt.Sprintf("k%02d", i)] = strings.Repeat("v", 90)
		}
		big.TXT["e"] = ""
		for i := 0; i < 12; i++ {
			big.Addrs = append(big.Addrs, fmt.Sprintf("10.0.2.%d", i))
		}
		ss = append(ss, discoveryCacheScenario{Name: "caps", Ops: []discoveryCacheOp{up(0, big), peers(1, "")}})
	}
	{
		var ops []discoveryCacheOp
		for i := 0; i < 257; i++ {
			ops = append(ops, up(int64(i), discoveryRec(fmt.Sprintf("p%03d", i), fmt.Sprintf("n%03d", i), "m1", 1, 120, "10.0.3.1")))
		}
		ops = append(ops, ln, up(120_000, discoveryRec("late", "n-late", "m1", 1, 120, "10.0.3.2")), ln)
		ss = append(ss, discoveryCacheScenario{Name: "capacity", Ops: ops})
	}
	{
		r := rand.New(rand.NewPCG(7, 11))
		var ops []discoveryCacheOp
		ms := int64(0)
		meshes := []string{"m1", "m2", ""}
		for i := 0; i < 600; i++ {
			ms += int64(r.IntN(4000))
			switch r.IntN(10) {
			case 0:
				ops = append(ops, peers(ms, meshes[r.IntN(3)]))
			case 1:
				ops = append(ops, take)
			case 2:
				ops = append(ops, discoveryCacheOp{Op: "prune", AtMS: ms})
			default:
				n := r.IntN(12)
				var addrs []string
				for j := 0; j < r.IntN(3); j++ {
					addrs = append(addrs, []string{"10.0.4.1", "127.0.0.1", "fd00::4", "10.0.4.2"}[r.IntN(4)])
				}
				node := ""
				if r.IntN(4) != 0 {
					node = fmt.Sprintf("n%d", n%6)
				}
				ttl := []uint32{0, 0, 1, 5, 120, 100000}[r.IntN(6)]
				ops = append(ops, up(ms, discoveryRec(fmt.Sprintf("i%d", n), node, meshes[r.IntN(3)], uint16(r.IntN(3)), ttl, addrs...)))
			}
		}
		ss = append(ss, discoveryCacheScenario{Name: "seeded sequence", Ops: ops})
		ss = append(ss, discoveryCacheScenario{Name: "seeded sequence filtered", MeshFilter: "m1", Ops: ops})
	}
	return ss
}

func TestDiscoveryCacheVectors(t *testing.T) {
	var out []discoveryCacheScenario
	for _, s := range discoveryCacheScenarios() {
		out = append(out, discoveryRunCache(s))
	}
	discoveryCheckVector(t, "discovery-cache.json", map[string]any{
		"note":      "Go mdns.Cache scenarios (times in ms after a base instant); written by discovery_test.go.",
		"scenarios": out,
	})
}

// ---- advertiser replies ----

type discoveryAdvVector struct {
	Name     string          `json:"name"`
	Record   discoveryRecord `json:"record"`
	Prefixes []string        `json:"prefixes"`
	Src      string          `json:"src"`
	Query    string          `json:"query"`
	ReplyTo  string          `json:"reply_to"`
	Reply    string          `json:"reply"`
}

var discoveryAdvPrefixes = []string{"10.0.0.0/8", "192.168.0.0/16"}

// discoveryProbeSrc is the legacy querier whose reply proves the advertiser handled the packet sent before it.
var discoveryProbeSrc = netip.MustParseAddrPort("10.255.0.250:40999")

const discoveryProbeID = 0xABCD

func discoveryQueryPkt(id uint16, qs []mdns.Question, answers []mdns.ResourceRecord) []byte {
	return discoveryMust(mdns.EncodeMessage(&mdns.Message{Header: mdns.Header{ID: id}, Questions: qs, Answers: answers}))
}

// discoveryAdvRun sends query from src to a Go advertiser on a MemoryBus and returns where its reply went
// ("unicast", "multicast" or "" for none) and the reply.
func discoveryAdvRun(t *testing.T, rec mdns.Record, src string, query []byte) (string, []byte) {
	t.Helper()
	bus := mdns.NewMemoryBus()
	group := &net.UDPAddr{IP: net.IPv4(224, 0, 0, 251), Port: mdns.Port}
	advT := bus.Join("advertiser")
	a, err := mdns.NewAdvertiser(rec, advT, group)
	if err != nil {
		t.Fatal(err)
	}
	a.ReannounceInterval = time.Hour
	for _, p := range discoveryAdvPrefixes {
		a.LocalPrefixes = append(a.LocalPrefixes, netip.MustParsePrefix(p))
	}
	clock := time.Unix(1_700_000_000, 0)
	a.Now = func() time.Time { clock = clock.Add(time.Hour); return clock }
	if err := a.Start(context.Background()); err != nil {
		t.Fatal(err)
	}
	defer a.Stop()
	listener := bus.Join("listener")
	var q *mdns.MemoryTransport
	if src == "mem" {
		q = bus.Join("querier")
	} else {
		q = bus.JoinWithAddr(net.UDPAddrFromAddrPort(netip.MustParseAddrPort(src)))
	}
	probe := bus.JoinWithAddr(net.UDPAddrFromAddrPort(discoveryProbeSrc))
	if _, err := q.WriteTo(query, group); err != nil {
		t.Fatal(err)
	}
	buf := make([]byte, 4096)
	// An advertiser never sends a record without an address, so then there is no reply to wait for (and none can come
	// late); otherwise the probe's reply proves the case's packet was handled.
	if len(rec.Addresses) > 0 {
		probeQ := discoveryQueryPkt(discoveryProbeID, []mdns.Question{{Name: mdns.ServiceType, Type: mdns.TypePTR, Class: 1}}, nil)
		if _, err := probe.WriteTo(probeQ, group); err != nil {
			t.Fatal(err)
		}
		deadline := time.Now().Add(10 * time.Second)
		for {
			probe.SetReadDeadline(deadline)
			n, _, err := probe.ReadFrom(buf)
			if err != nil {
				t.Fatalf("no probe reply: %v", err)
			}
			if n >= 2 && binary.BigEndian.Uint16(buf[:2]) == discoveryProbeID {
				break
			}
		}
	}
	// The first packet the advertiser sent to tr (queries from the other members are skipped).
	read := func(tr *mdns.MemoryTransport) []byte {
		for {
			tr.SetReadDeadline(time.Now().Add(20 * time.Millisecond))
			n, from, err := tr.ReadFrom(buf)
			if err != nil {
				return nil
			}
			if from != nil && from.String() == "advertiser" {
				return append([]byte(nil), buf[:n]...)
			}
		}
	}
	got := read(q)
	if got == nil {
		return "", nil
	}
	if heard := read(listener); bytes.Equal(heard, got) {
		return "multicast", got
	}
	return "unicast", got
}

func TestDiscoveryAdvertiserVectors(t *testing.T) {
	rec := discoveryRecA
	svc := mdns.ServiceType
	full := "node-a._pen._tcp.local."
	ptrQ := []mdns.Question{{Name: svc, Type: mdns.TypePTR, Class: 1}}
	knownPTR := func(ttl uint32) []mdns.ResourceRecord {
		return []mdns.ResourceRecord{{Name: svc, Type: mdns.TypePTR, Class: 1, TTL: ttl, Target: full}}
	}
	var many []mdns.Question
	for i := 0; i < 10; i++ {
		many = append(many, mdns.Question{Name: "_PEN._tcp.local", Type: mdns.TypePTR, Class: 0x8001})
		many = append(many, mdns.Question{Name: full, Type: uint16(i), Class: 1})
	}
	upper := rec.Clone()
	upper.Instance = "Node-A"
	noAddr := rec.Clone()
	noAddr.Addresses = nil
	srvQ := func(name string) []mdns.Question { return []mdns.Question{{Name: name, Type: mdns.TypeSRV, Class: 1}} }
	cases := []struct {
		name  string
		rec   mdns.Record
		src   string
		query []byte
	}{
		{"ptr query from 5353", rec, "10.0.0.5:5353", discoveryQueryPkt(1, ptrQ, nil)},
		{"ptr query from an ephemeral port", rec, "10.0.0.6:40000", discoveryQueryPkt(0x5151, ptrQ, nil)},
		{"srv query for the instance", rec, "10.0.0.5:5353", discoveryQueryPkt(2, srvQ("Node-A._PEN._tcp.local"), nil)},
		{"upper case service", rec, "10.0.0.6:40001", discoveryQueryPkt(3, []mdns.Question{{Name: "_PEN._TCP.LOCAL.", Type: mdns.TypePTR, Class: 0x8001}}, nil)},
		{"other service", rec, "10.0.0.5:5353", discoveryQueryPkt(4, []mdns.Question{{Name: "_x._tcp.local.", Type: mdns.TypePTR, Class: 1}}, nil)},
		{"response is ignored", rec, "10.0.0.5:5353", discoveryMust(mdns.BuildAnnouncement(rec, "", 120))},
		{"off-link source", rec, "172.16.0.1:5353", discoveryQueryPkt(5, ptrQ, nil)},
		{"metadata source", rec, "169.254.169.254:40000", discoveryQueryPkt(5, ptrQ, nil)},
		{"link-local v6 source", rec, "[fe80::9]:5353", discoveryQueryPkt(6, ptrQ, nil)},
		{"non-udp source", rec, "mem", discoveryQueryPkt(7, ptrQ, nil)},
		{"known answer suppresses", rec, "10.0.0.5:5353", discoveryQueryPkt(8, ptrQ, knownPTR(60))},
		{"stale known answer", rec, "10.0.0.5:5353", discoveryQueryPkt(9, ptrQ, knownPTR(59))},
		{"known answer ignored for legacy", rec, "10.0.0.6:40002", discoveryQueryPkt(10, ptrQ, knownPTR(120))},
		{"known srv of another port", rec, "10.0.0.5:5353", discoveryQueryPkt(11, srvQ(full),
			[]mdns.ResourceRecord{{Name: full, Type: mdns.TypeSRV, Class: 1, TTL: 120, SRV: &mdns.SRVData{Port: 1, Target: "h.local."}}})},
		{"known srv of this port", rec, "10.0.0.5:5353", discoveryQueryPkt(12, srvQ(full),
			[]mdns.ResourceRecord{{Name: full, Type: mdns.TypeSRV, Class: 1, TTL: 120, SRV: &mdns.SRVData{Port: 7000, Target: "h.local."}}})},
		{"any question needs srv and txt", rec, "10.0.0.5:5353", discoveryQueryPkt(13, []mdns.Question{{Name: full, Type: 255, Class: 1}},
			[]mdns.ResourceRecord{{Name: full, Type: mdns.TypeTXT, Class: 1, TTL: 120}})},
		{"twenty questions, legacy", rec, "10.0.0.6:40003", discoveryQueryPkt(14, many, nil)},
		{"upper case instance never matches by name", upper, "10.0.0.6:40004", discoveryQueryPkt(15, srvQ("Node-A._pen._tcp.local."), nil)},
		{"no address, no reply", noAddr, "10.0.0.6:40005", discoveryQueryPkt(16, ptrQ, nil)},
		{"malformed packet", rec, "10.0.0.5:5353", []byte{0, 1, 0, 0, 0, 1}},
	}
	var out []discoveryAdvVector
	for _, c := range cases {
		to, reply := discoveryAdvRun(t, c.rec, c.src, c.query)
		out = append(out, discoveryAdvVector{Name: c.name, Record: discoveryRecordOut(c.rec), Prefixes: discoveryAdvPrefixes,
			Src: c.src, Query: hex.EncodeToString(c.query), ReplyTo: to, Reply: hex.EncodeToString(reply)})
	}
	discoveryCheckVector(t, "discovery-advertiser.json", map[string]any{
		"note": "Go mdns.Advertiser replies on a MemoryBus (reply_to empty: no reply); the probe querier " +
			discoveryProbeSrc.String() + " asks with id 0xabcd after each case; written by discovery_test.go.",
		"cases": out,
	})
}

// ---- MagicDNS ----

type discoveryDNSReply struct {
	Hex     string `json:"hex"`
	WrongID bool   `json:"wrong_id"`
}

type discoveryDNSPlan struct {
	UDP []discoveryDNSReply `json:"udp"`
	TCP *discoveryDNSReply  `json:"tcp"`
}

type discoveryLookupVector struct {
	Name      string                      `json:"name"`
	Query     string                      `json:"query"`
	Family    string                      `json:"family"`
	TimeoutMS int                         `json:"timeout_ms"`
	Plans     map[string]discoveryDNSPlan `json:"plans"`
	Addrs     []string                    `json:"addrs"`
	Err       string                      `json:"err"`
}

func discoveryMagicErr(err error) string {
	switch {
	case err == nil:
		return ""
	case errors.Is(err, magicdns.ErrInvalidName):
		return "invalid_name"
	case errors.Is(err, magicdns.ErrNotTailnet):
		return "not_tailnet"
	case errors.Is(err, magicdns.ErrNotFound):
		return "not_found"
	case errors.Is(err, context.DeadlineExceeded):
		return "timeout"
	}
	return "error"
}

// discoveryDNSAnswer builds a response with dnsmessage's builder (compression on): the question, then the answers as
// (name, body) pairs.
func discoveryDNSAnswer(qname string, qtype dnsmessage.Type, hdr dnsmessage.Header, answers ...any) []byte {
	hdr.Response = true
	b := dnsmessage.NewBuilder(nil, hdr)
	b.EnableCompression()
	must := func(err error) {
		if err != nil {
			panic(err)
		}
	}
	must(b.StartQuestions())
	must(b.Question(dnsmessage.Question{Name: dnsmessage.MustNewName(qname), Type: qtype, Class: dnsmessage.ClassINET}))
	must(b.StartAnswers())
	for i := 0; i+1 < len(answers); i += 2 {
		rh := dnsmessage.ResourceHeader{Name: dnsmessage.MustNewName(answers[i].(string)), Class: dnsmessage.ClassINET, TTL: 60}
		switch body := answers[i+1].(type) {
		case dnsmessage.AResource:
			must(b.AResource(rh, body))
		case dnsmessage.AAAAResource:
			must(b.AAAAResource(rh, body))
		case dnsmessage.CNAMEResource:
			must(b.CNAMEResource(rh, body))
		}
	}
	return discoveryMust(b.Finish())
}

func discoveryA(s string) dnsmessage.AResource {
	return dnsmessage.AResource{A: netip.MustParseAddr(s).As4()}
}

func discoveryAAAA(s string) dnsmessage.AAAAResource {
	return dnsmessage.AAAAResource{AAAA: netip.MustParseAddr(s).As16()}
}

// discoveryDNSServer answers each query by its type from plans, over UDP and TCP on the same loopback port.
func discoveryDNSServer(t *testing.T, plans map[string]discoveryDNSPlan) netip.AddrPort {
	t.Helper()
	var udp *net.UDPConn
	var tcp net.Listener
	for i := 0; ; i++ {
		u, err := net.ListenUDP("udp4", &net.UDPAddr{IP: net.IPv4(127, 0, 0, 1)})
		if err != nil {
			t.Fatal(err)
		}
		l, err := net.Listen("tcp4", u.LocalAddr().String())
		if err == nil {
			udp, tcp = u, l
			break
		}
		u.Close()
		if i > 20 {
			t.Fatal(err)
		}
	}
	t.Cleanup(func() { udp.Close(); tcp.Close() })
	reply := func(q []byte, r discoveryDNSReply) []byte {
		b, _ := hex.DecodeString(r.Hex)
		if len(b) >= 2 && len(q) >= 2 {
			copy(b, q[:2])
			if r.WrongID {
				// Every bit flipped, so the id never equals the query's whatever id the resolver drew.
				b[0], b[1] = ^q[0], ^q[1]
			}
		}
		return b
	}
	qtype := func(q []byte) string {
		var p dnsmessage.Parser
		if _, err := p.Start(q); err != nil {
			return ""
		}
		qq, err := p.Question()
		if err != nil {
			return ""
		}
		return strings.TrimPrefix(qq.Type.String(), "Type")
	}
	go func() {
		buf := make([]byte, 65535)
		for {
			n, from, err := udp.ReadFromUDP(buf)
			if err != nil {
				return
			}
			q := append([]byte(nil), buf[:n]...)
			for _, r := range plans[qtype(q)].UDP {
				udp.WriteToUDP(reply(q, r), from)
			}
		}
	}()
	go func() {
		for {
			c, err := tcp.Accept()
			if err != nil {
				return
			}
			go func() {
				defer c.Close()
				var lb [2]byte
				if _, err := io.ReadFull(c, lb[:]); err != nil {
					return
				}
				q := make([]byte, binary.BigEndian.Uint16(lb[:]))
				if _, err := io.ReadFull(c, q); err != nil {
					return
				}
				if r := plans[qtype(q)].TCP; r != nil {
					b := reply(q, *r)
					c.Write(append(binary.BigEndian.AppendUint16(nil, uint16(len(b))), b...))
				}
			}()
		}
	}()
	return netip.MustParseAddrPort(udp.LocalAddr().String())
}

type discoveryNameVector struct {
	In        string `json:"in"`
	ValidName string `json:"valid_name"`
	Valid     bool   `json:"valid"`
	SplitName string `json:"split_name"`
	SplitPort uint16 `json:"split_port"`
	SplitOK   bool   `json:"split_ok"`
}

type discoveryQueryVector struct {
	Name string `json:"name"`
	Type uint16 `json:"type"`
	ID   uint16 `json:"id"`
	Hex  string `json:"hex"`
}

type discoveryDialVector struct {
	Name      string   `json:"name"`
	Mode      string   `json:"mode"`
	Network   string   `json:"network"`
	Address   string   `json:"address"`
	Family    string   `json:"family"`
	PinName   string   `json:"pin_name"`
	PinPort   uint16   `json:"pin_port"`
	Lookup    []string `json:"lookup"`
	LookupErr string   `json:"lookup_err"`
	SucceedAt int      `json:"succeed_at"`
	Attempts  []string `json:"attempts"`
	Addrs     []string `json:"addrs"`
	Err       string   `json:"err"`
}

var discoveryFamilies = map[string]magicdns.Family{"any": magicdns.Any, "v4": magicdns.V4, "v6": magicdns.V6}

func discoveryAddrStrings(as []netip.Addr) []string {
	out := []string{}
	for _, a := range as {
		out = append(out, a.String())
	}
	return out
}

func TestDiscoveryMagicDNSVectors(t *testing.T) {
	var names []discoveryNameVector
	for _, s := range []string{"node.tailnet.ts.net", "Node.TailNet.TS.NET.", "node.tailnet.ts.net..", "tailnet.ts.net",
		"a.b.c.ts.net", "-a.t.ts.net", "a-.t.ts.net", "a_b.t.ts.net", "a..t.ts.net", "a.t.ts.net.x", "\u212Aelvin.t.ts.net",
		"\u0130.t.ts.net", "é.t.ts.net", strings.Repeat("a", 63) + ".t.ts.net", strings.Repeat("a", 64) + ".t.ts.net",
		strings.Repeat(strings.Repeat("a", 60)+".", 4) + "ts.net", "node.tailnet.ts.net:443", "[node.tailnet.ts.net]:443",
		"node.tailnet.ts.net:0443", "node.tailnet.ts.net:0", "node.tailnet.ts.net:65535", "node.tailnet.ts.net:65536",
		"node.tailnet.ts.net:+1", "node.tailnet.ts.net:", ":443", "[node.tailnet.ts.net:443", "a:b:443",
		"[node.tailnet.ts.net]x:443", "node.tailnet.ts.net]:443", "100.64.0.1:443", ""} {
		v := discoveryNameVector{In: s}
		v.ValidName, v.Valid = magicdns.ValidName(s)
		if n, p, err := magicdns.SplitHostPort(s); err == nil {
			v.SplitName, v.SplitPort, v.SplitOK = n, p, true
		}
		names = append(names, v)
	}
	var tailnet []discoveryBoolVector
	for _, s := range []string{"100.64.0.0", "100.127.255.255", "100.63.255.255", "100.128.0.0", "100.100.100.100",
		"10.0.0.1", "127.0.0.1", "::ffff:100.64.1.1", "fd7a:115c:a1e0::1", "fd7a:115c:a1e0:ffff::1", "fd7a:115c:a1e1::1", "::1"} {
		tailnet = append(tailnet, discoveryBoolVector{In: s, Prefixes: []string{}, Out: magicdns.Tailnet(netip.MustParseAddr(s))})
	}
	var queries []discoveryQueryVector
	for _, c := range []struct {
		name string
		t    dnsmessage.Type
		id   uint16
	}{{"node.tailnet.ts.net", dnsmessage.TypeA, 0}, {"node.tailnet.ts.net", dnsmessage.TypeAAAA, 0xFFFF},
		{"a-b.c-d.ts.net", dnsmessage.TypeA, 0x1234}, {strings.Repeat(strings.Repeat("a", 60)+".", 4) + "ts.net", dnsmessage.TypeAAAA, 7}} {
		// resolve.go buildQuery, with a fixed id.
		msg := dnsmessage.Message{
			Header:    dnsmessage.Header{ID: c.id, RecursionDesired: true},
			Questions: []dnsmessage.Question{{Name: dnsmessage.MustNewName(c.name + "."), Type: c.t, Class: dnsmessage.ClassINET}},
		}
		queries = append(queries, discoveryQueryVector{Name: c.name, Type: uint16(c.t), ID: c.id,
			Hex: hex.EncodeToString(discoveryMust(msg.Pack()))})
	}

	const n = "node.tailnet.ts.net."
	ok := dnsmessage.Header{RCode: dnsmessage.RCodeSuccess}
	r := func(b []byte) discoveryDNSReply { return discoveryDNSReply{Hex: hex.EncodeToString(b)} }
	rp := func(b []byte, wrong bool) *discoveryDNSReply { x := r(b); x.WrongID = wrong; return &x }
	udp := func(bs ...[]byte) discoveryDNSPlan {
		p := discoveryDNSPlan{UDP: []discoveryDNSReply{}}
		for _, b := range bs {
			p.UDP = append(p.UDP, r(b))
		}
		return p
	}
	a := func(ans ...any) []byte { return discoveryDNSAnswer(n, dnsmessage.TypeA, ok, ans...) }
	aaaa := func(ans ...any) []byte { return discoveryDNSAnswer(n, dnsmessage.TypeAAAA, ok, ans...) }
	emptyA, emptyAAAA := a(), aaaa()
	truncated := discoveryDNSAnswer(n, dnsmessage.TypeA, dnsmessage.Header{Truncated: true})
	rawA := func(length uint16, body []byte) []byte {
		b := a()
		binary.BigEndian.PutUint16(b[6:], 1)
		b = append(b, 0xC0, 12, 0, 1, 0, 1, 0, 0, 0, 60)
		b = binary.BigEndian.AppendUint16(b, length)
		return append(b, body...)
	}
	// An answer whose question (and, through compression, owner) spells the first label with U+212A (Kelvin sign):
	// strings.EqualFold folds it to "k", so it answers a query for kelvin.tailnet.ts.net.
	const kq = "kelvin.tailnet.ts.net."
	kelvin := bytes.Replace(discoveryDNSAnswer(kq, dnsmessage.TypeA, ok, kq, discoveryA("100.64.0.5")),
		[]byte("\x06kelvin"), []byte("\x08\xe2\x84\xaaelvin"), 1)
	strayID := r(a(n, discoveryA("100.64.0.9")))
	strayID.WrongID = true
	lookups := []discoveryLookupVector{
		{Name: "a and aaaa", Family: "any", Plans: map[string]discoveryDNSPlan{
			"A": udp(a(n, discoveryA("100.64.0.1"), n, discoveryA("100.100.1.2"))), "AAAA": udp(aaaa(n, discoveryAAAA("fd7a:115c:a1e0::1")))}},
		{Name: "v4 only", Family: "v4", Plans: map[string]discoveryDNSPlan{"A": udp(a(n, discoveryA("100.64.0.1")))}},
		{Name: "v6 only", Family: "v6", Plans: map[string]discoveryDNSPlan{"AAAA": udp(aaaa(n, discoveryAAAA("fd7a:115c:a1e0::2")))}},
		{Name: "rebinding to loopback", Family: "any", Plans: map[string]discoveryDNSPlan{
			"A": udp(a(n, discoveryA("100.64.0.1"), n, discoveryA("127.0.0.1"))), "AAAA": udp(emptyAAAA)}},
		{Name: "rebinding in aaaa", Family: "any", Plans: map[string]discoveryDNSPlan{
			"A": udp(a(n, discoveryA("100.64.0.1"))), "AAAA": udp(aaaa(n, discoveryAAAA("2001:db8::1")))}},
		{Name: "rebinding wins over a timeout", Family: "any", TimeoutMS: 400, Plans: map[string]discoveryDNSPlan{
			"A": udp(a(n, discoveryA("10.0.0.1")))}},
		{Name: "aaaa times out", Family: "any", TimeoutMS: 400, Plans: map[string]discoveryDNSPlan{"A": udp(a(n, discoveryA("100.64.0.1")))}},
		{Name: "no address", Family: "any", Plans: map[string]discoveryDNSPlan{"A": udp(emptyA), "AAAA": udp(emptyAAAA)}},
		{Name: "nxdomain", Family: "v4", Plans: map[string]discoveryDNSPlan{
			"A": udp(discoveryDNSAnswer(n, dnsmessage.TypeA, dnsmessage.Header{RCode: dnsmessage.RCodeNameError}))}},
		{Name: "servfail", Family: "v4", Plans: map[string]discoveryDNSPlan{
			"A": udp(discoveryDNSAnswer(n, dnsmessage.TypeA, dnsmessage.Header{RCode: dnsmessage.RCodeServerFailure}))}},
		{Name: "cname then a", Family: "v4", Plans: map[string]discoveryDNSPlan{
			"A": udp(a(n, dnsmessage.CNAMEResource{CNAME: dnsmessage.MustNewName("other.tailnet.ts.net.")}, "other.tailnet.ts.net.", discoveryA("100.64.0.7")))}},
		{Name: "outside address of another owner still refused", Family: "v4", Plans: map[string]discoveryDNSPlan{
			"A": udp(a("other.tailnet.ts.net.", discoveryA("8.8.8.8")))}},
		{Name: "aaaa answer in an a query", Family: "v4", Plans: map[string]discoveryDNSPlan{
			"A": udp(a(n, discoveryA("100.64.0.1"), n, discoveryAAAA("fd7a:115c:a1e0::3")))}},
		{Name: "mapped aaaa", Family: "v6", Plans: map[string]discoveryDNSPlan{"AAAA": udp(aaaa(n, discoveryAAAA("::ffff:100.64.0.8")))}},
		{Name: "upper case answer name", Family: "v4", Plans: map[string]discoveryDNSPlan{
			"A": udp(discoveryDNSAnswer("NODE.TAILNET.TS.NET.", dnsmessage.TypeA, ok, "NODE.TailNet.ts.net.", discoveryA("100.64.0.4")))}},
		{Name: "kelvin sign question", Query: "kelvin.tailnet.ts.net", Family: "v4", Plans: map[string]discoveryDNSPlan{"A": udp(kelvin)}},
		{Name: "stray then answer", Family: "v4", Plans: map[string]discoveryDNSPlan{"A": {UDP: []discoveryDNSReply{
			strayID, r(discoveryDNSAnswer("x.tailnet.ts.net.", dnsmessage.TypeA, ok)), r([]byte{1, 2, 3}), r(a(n, discoveryA("100.64.0.2")))}}}},
		{Name: "truncated then tcp", Family: "v4", Plans: map[string]discoveryDNSPlan{"A": {UDP: []discoveryDNSReply{r(truncated)},
			TCP: rp(a(n, discoveryA("100.64.0.3")), false)}}},
		{Name: "truncated over tcp", Family: "v4", Plans: map[string]discoveryDNSPlan{"A": {UDP: []discoveryDNSReply{r(truncated)},
			TCP: rp(truncated, false)}}},
		{Name: "tcp answer for another id", Family: "v4", Plans: map[string]discoveryDNSPlan{"A": {UDP: []discoveryDNSReply{r(truncated)},
			TCP: rp(a(n, discoveryA("100.64.0.3")), true)}}},
		{Name: "a record longer than 4", Family: "v4", Plans: map[string]discoveryDNSPlan{"A": udp(rawA(6, []byte{100, 64, 0, 1, 9, 9}))}},
		{Name: "a record shorter than 4", Family: "v4", Plans: map[string]discoveryDNSPlan{"A": udp(rawA(2, []byte{100, 64, 0, 1}))}},
		{Name: "a record past the end", Family: "v4", Plans: map[string]discoveryDNSPlan{"A": udp(rawA(4, []byte{100, 64}))}},
		{Name: "silent server", Family: "v4", TimeoutMS: 400, Plans: map[string]discoveryDNSPlan{}},
		{Name: "invalid name", Query: "node.example.com", Family: "any", Plans: map[string]discoveryDNSPlan{}},
		{Name: "trailing dot and case", Query: "Node.Tailnet.TS.net.", Family: "v4", Plans: map[string]discoveryDNSPlan{"A": udp(a(n, discoveryA("100.64.0.6")))}},
	}
	for i := range lookups {
		v := &lookups[i]
		if v.Query == "" {
			v.Query = "node.tailnet.ts.net"
		}
		if v.TimeoutMS == 0 {
			v.TimeoutMS = 3000
		}
		srv := discoveryDNSServer(t, v.Plans)
		res := &magicdns.Resolver{Server: srv, Timeout: time.Duration(v.TimeoutMS) * time.Millisecond, Retry: 100 * time.Millisecond}
		addrs, err := res.Lookup(context.Background(), v.Query, discoveryFamilies[v.Family])
		v.Addrs, v.Err = discoveryAddrStrings(addrs), discoveryMagicErr(err)
	}

	dials := []discoveryDialVector{
		{Name: "resolve checks again", Mode: "resolve", Address: "node.tailnet.ts.net", Family: "any", Lookup: []string{"100.64.0.1", "10.0.0.1"}},
		{Name: "resolve family", Mode: "resolve", Address: "node.tailnet.ts.net", Family: "v4", Lookup: []string{"fd7a:115c:a1e0::1"}},
		{Name: "resolve empty", Mode: "resolve", Address: "node.tailnet.ts.net", Family: "any", Lookup: []string{}},
		{Name: "resolve lookup error", Mode: "resolve", Address: "node.tailnet.ts.net", Family: "any", LookupErr: "not_found"},
		{Name: "resolve bad name", Mode: "resolve", Address: "node.example", Family: "any", Lookup: []string{"100.64.0.1"}},
		{Name: "resolve ok", Mode: "resolve", Address: "NODE.tailnet.ts.net.", Family: "v6", Lookup: []string{"fd7a:115c:a1e0::1"}},
		{Name: "dial first answers", Mode: "dial", Network: "tcp", Address: "node.tailnet.ts.net:443", Lookup: []string{"100.64.0.1", "fd7a:115c:a1e0::1"}, SucceedAt: 0},
		{Name: "dial falls through", Mode: "dial", Network: "tcp", Address: "node.tailnet.ts.net:443", Lookup: []string{"100.64.0.1", "fd7a:115c:a1e0::1"}, SucceedAt: 1},
		{Name: "dial all fail", Mode: "dial", Network: "tcp", Address: "node.tailnet.ts.net:443", Lookup: []string{"100.64.0.1", "::ffff:100.64.0.2"}, SucceedAt: -1},
		{Name: "dial tcp6", Mode: "dial", Network: "tcp6", Address: "[node.tailnet.ts.net]:8443", Lookup: []string{"fd7a:115c:a1e0::1"}, SucceedAt: 0},
		{Name: "dial udp refused", Mode: "dial", Network: "udp", Address: "node.tailnet.ts.net:443", Lookup: []string{"100.64.0.1"}, SucceedAt: 0},
		{Name: "dial bad port", Mode: "dial", Network: "tcp", Address: "node.tailnet.ts.net:00443", Lookup: []string{"100.64.0.1"}, SucceedAt: 0},
		{Name: "pinned same address", Mode: "pinned", PinName: "Node.Tailnet.ts.net.", PinPort: 443, Network: "tcp", Address: "node.tailnet.ts.net:443", Lookup: []string{"100.64.0.1", "fd7a:115c:a1e0::1"}, SucceedAt: 1},
		{Name: "pinned v6 filter", Mode: "pinned", PinName: "node.tailnet.ts.net", PinPort: 443, Network: "tcp6", Address: "node.tailnet.ts.net:443", Lookup: []string{"100.64.0.1", "fd7a:115c:a1e0::1"}, SucceedAt: 0},
		{Name: "pinned nothing of the family", Mode: "pinned", PinName: "node.tailnet.ts.net", PinPort: 443, Network: "tcp4", Address: "node.tailnet.ts.net:443", Lookup: []string{"fd7a:115c:a1e0::1"}, SucceedAt: 0},
		{Name: "pinned other port", Mode: "pinned", PinName: "node.tailnet.ts.net", PinPort: 443, Network: "tcp", Address: "node.tailnet.ts.net:80", Lookup: []string{"100.64.0.1"}, SucceedAt: 0},
		{Name: "pinned other name", Mode: "pinned", PinName: "node.tailnet.ts.net", PinPort: 443, Network: "tcp", Address: "evil.tailnet.ts.net:443", Lookup: []string{"100.64.0.1"}, SucceedAt: 0},
		{Name: "pinned invalid pin", Mode: "pinned", PinName: "node.example", PinPort: 443, Network: "tcp", Address: ":443", Lookup: []string{"100.64.0.1"}, SucceedAt: 0},
		{Name: "pinned outside address", Mode: "pinned", PinName: "node.tailnet.ts.net", PinPort: 443, Network: "tcp", Address: "node.tailnet.ts.net:443", Lookup: []string{"192.168.1.1"}, SucceedAt: 0},
	}
	for i := range dials {
		v := &dials[i]
		v.Attempts = []string{}
		d := &magicdns.Dialer{
			Lookup: func(ctx context.Context, name string, family magicdns.Family) ([]netip.Addr, error) {
				if v.LookupErr != "" {
					return nil, magicdns.ErrNotFound
				}
				var out []netip.Addr
				for _, s := range v.Lookup {
					out = append(out, netip.MustParseAddr(s))
				}
				return out, nil
			},
			Dial: func(ctx context.Context, network, address string) (net.Conn, error) {
				v.Attempts = append(v.Attempts, network+" "+address)
				if len(v.Attempts)-1 == v.SucceedAt {
					c1, c2 := net.Pipe()
					c2.Close()
					return c1, nil
				}
				return nil, errors.New("refused")
			},
		}
		var err error
		switch v.Mode {
		case "resolve":
			var addrs []netip.Addr
			addrs, err = d.Resolve(context.Background(), v.Address, discoveryFamilies[v.Family])
			v.Addrs = discoveryAddrStrings(addrs)
		case "dial":
			var c net.Conn
			if c, err = d.DialContext(context.Background(), v.Network, v.Address); err == nil {
				c.Close()
			}
		case "pinned":
			var pin []netip.Addr
			for _, s := range v.Lookup {
				pin = append(pin, netip.MustParseAddr(s))
			}
			var c net.Conn
			if c, err = d.Pinned(v.PinName, v.PinPort, pin)(context.Background(), v.Network, v.Address); err == nil {
				c.Close()
			}
		}
		if v.Addrs == nil {
			v.Addrs = []string{}
		}
		if v.Lookup == nil {
			v.Lookup = []string{}
		}
		v.Err = discoveryMagicErr(err)
	}
	discoveryCheckVector(t, "discovery-magicdns.json", map[string]any{
		"note": "Go magicdns: name rules, buildQuery bytes, Resolver.Lookup against a scripted loopback server (ids " +
			"set to the query's, or to its bitwise complement with wrong_id; retry 100 ms), and Dialer " +
			"resolve/dial/pinned with scripted lookups and dials; " +
			"written by discovery_test.go.",
		"names": names, "tailnet": tailnet, "queries": queries, "lookups": lookups, "dials": dials,
	})
}

// discoveryTLSMaterial is a fixed CA and a leaf for node.tailnet.ts.net, both Ed25519 from fixed seeds, so the vector
// file is stable.
func discoveryTLSMaterial() (caDER, leafDER, leafKey []byte, pool *x509.CertPool, cert tls.Certificate) {
	caKey := ed25519.NewKeyFromSeed(bytes.Repeat([]byte{1}, 32))
	lKey := ed25519.NewKeyFromSeed(bytes.Repeat([]byte{2}, 32))
	nb, na := time.Date(2025, 1, 1, 0, 0, 0, 0, time.UTC), time.Date(2125, 1, 1, 0, 0, 0, 0, time.UTC)
	ca := &x509.Certificate{SerialNumber: big.NewInt(1), Subject: pkix.Name{CommonName: "P1-E test CA"}, NotBefore: nb,
		NotAfter: na, IsCA: true, BasicConstraintsValid: true, KeyUsage: x509.KeyUsageCertSign}
	caDER = discoveryMust(x509.CreateCertificate(nil, ca, ca, caKey.Public(), caKey))
	caCert, err := x509.ParseCertificate(caDER)
	if err != nil {
		panic(err)
	}
	leaf := &x509.Certificate{SerialNumber: big.NewInt(2), Subject: pkix.Name{CommonName: "node.tailnet.ts.net"},
		DNSNames: []string{"node.tailnet.ts.net"}, NotBefore: nb, NotAfter: na, KeyUsage: x509.KeyUsageDigitalSignature,
		ExtKeyUsage: []x509.ExtKeyUsage{x509.ExtKeyUsageServerAuth}}
	leafDER = discoveryMust(x509.CreateCertificate(nil, leaf, caCert, lKey.Public(), caKey))
	leafKey = discoveryMust(x509.MarshalPKCS8PrivateKey(lKey))
	pool = x509.NewCertPool()
	pool.AddCert(caCert)
	cert = tls.Certificate{Certificate: [][]byte{leafDER}, PrivateKey: lKey}
	return
}

func TestDiscoveryTLSVectors(t *testing.T) {
	caDER, leafDER, leafKey, pool, cert := discoveryTLSMaterial()
	l, err := tls.Listen("tcp4", "127.0.0.1:0", &tls.Config{Certificates: []tls.Certificate{cert}})
	if err != nil {
		t.Fatal(err)
	}
	defer l.Close()
	go func() {
		for {
			c, err := l.Accept()
			if err != nil {
				return
			}
			go func() { c.(*tls.Conn).Handshake(); c.Close() }()
		}
	}()
	d := &magicdns.Dialer{
		Lookup: func(context.Context, string, magicdns.Family) ([]netip.Addr, error) {
			return []netip.Addr{netip.MustParseAddr("100.64.0.9")}, nil
		},
		Dial: func(ctx context.Context, network, address string) (net.Conn, error) {
			var nd net.Dialer
			return nd.DialContext(ctx, "tcp4", l.Addr().String())
		},
	}
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	results := map[string]string{}
	for name, cfg := range map[string]*tls.Config{
		"test_ca":          {RootCAs: pool},
		"test_ca_same_sni": {RootCAs: pool, ServerName: "NODE.tailnet.ts.net."},
		"test_ca_other":    {RootCAs: pool, ServerName: "other.tailnet.ts.net"},
		"default_roots":    nil,
	} {
		c, err := d.DialTLSContext(ctx, "tcp", "node.tailnet.ts.net:443", cfg)
		if err == nil {
			c.Close()
			results[name] = "ok"
		} else {
			results[name] = "error"
		}
	}
	if results["test_ca"] != "ok" || results["test_ca_same_sni"] != "ok" || results["test_ca_other"] != "error" ||
		results["default_roots"] != "error" {
		t.Fatalf("Go TLS dial results %v", results)
	}
	discoveryCheckVector(t, "discovery-tls.json", map[string]any{
		"note": "Fixed Ed25519 test CA and leaf for node.tailnet.ts.net (DER, PKCS#8 key; test material only) and Go " +
			"DialTLSContext outcomes for each client config; written by discovery_test.go.",
		"name": "node.tailnet.ts.net", "ca_der": hex.EncodeToString(caDER), "leaf_der": hex.EncodeToString(leafDER),
		"leaf_pkcs8": hex.EncodeToString(leafKey), "results": results,
	})
}

// ---- directaddrs ----

type discoveryEncodeVector struct {
	Addrs  []string `json:"addrs"`
	Relays []string `json:"relays"`
	Hex    string   `json:"hex"`
	Err    string   `json:"err"`
}

type discoveryDecodeVector struct {
	Hex    string   `json:"hex"`
	Addrs  []string `json:"addrs"`
	Relays []string `json:"relays"`
	Err    string   `json:"err"`
}

func discoveryAddrsErr(err error) string {
	if err == nil {
		return ""
	}
	s := err.Error()
	for _, c := range []struct{ frag, name string }{{"over the record bound", "over_bound"}, {"not one line", "not_one_line"},
		{"answer version", "version"}, {"no addrs list", "no_addrs"}, {"addresses, at most", "too_many"},
		{"bad address", "bad_addr"}, {"is not canonical", "not_canonical"}, {"directaddrs: answer: ", "json"}} {
		if strings.Contains(s, c.frag) {
			return c.name
		}
	}
	return "other: " + s
}

func TestDiscoveryDirectAddrsVectors(t *testing.T) {
	var valid []discoveryBoolVector
	for _, s := range []string{"1.2.3.4:1", "1.2.3.4:65535", "1.2.3.4:0", "1.2.3.4:65536", "1.2.3.4:080", "1.2.3.4:+80",
		"1.2.3.4", "01.2.3.4:80", "1.2.3:80", "[::1]:80", "[::1]", "::1:80", "[::ffff:1.2.3.4]:80", "[fe80::1%eth0]:80",
		"[2001:DB8::1]:80", "[2001:db8:0:0:0:0:0:1]:80", "[2001:db8::1]:80", "[::1.2.3.4]:80", "[1:0:0:1:0:0:0:1]:9",
		"[1::1:0:0:0:1]:9", "[1:0:0:1::1]:9", "[0:0::]:5", "[::]:5", "0.0.0.0:5", " 1.2.3.4:5", "1.2.3.4:5 ", ""} {
		valid = append(valid, discoveryBoolVector{In: s, Prefixes: []string{}, Out: directaddrs.ValidAddr(s)})
	}
	var addrs17 []string
	for i := 0; i < 17; i++ {
		addrs17 = append(addrs17, fmt.Sprintf("[2001:db8:aaaa:bbbb:cccc:dddd:eeee:%x]:65535", i+1))
	}
	longRelay := "wss://" + strings.Repeat("r", 200) + "/v1"
	var enc []discoveryEncodeVector
	for _, c := range []struct{ addrs, relays []string }{
		{nil, nil}, {[]string{}, []string{}}, {[]string{"10.0.0.2:7000", "[fd00::2]:7000"}, nil},
		{[]string{"10.0.0.2:7000"}, []string{"wss://a.example/v1", "<&>\u2028\u0001\"\\\u007fé\b\f\t"}},
		{addrs17[:16], nil}, {addrs17, nil}, {addrs17[:16], []string{longRelay}},
		{addrs17[:4], []string{longRelay, longRelay, longRelay, longRelay, longRelay}},
		{[]string{"10.0.0.2:070"}, nil}, {[]string{"10.0.0.2:7000", "10.0.0.2:7000"}, nil},
	} {
		v := discoveryEncodeVector{Addrs: append([]string{}, c.addrs...), Relays: append([]string{}, c.relays...)}
		if b, err := directaddrs.EncodeWithRelays(c.addrs, c.relays); err != nil {
			v.Err = discoveryAddrsErr(err)
		} else {
			v.Hex = hex.EncodeToString(b)
		}
		enc = append(enc, v)
	}
	base := []string{
		"{\"v\":1,\"addrs\":[\"10.0.0.2:7000\",\"[fd00::2]:7000\"],\"relays\":[\"wss://a.example/v1\"]}\n",
		"{\"v\":1,\"addrs\":[]}\n", " {\"V\":1, \"ADDRS\":[\"1.2.3.4:5\"], \"x\":{\"y\":[1,2,null]}}\r\n",
		"{\"v\":1,\"addrs\":[\"1.2.3.4:5\"],\"addrs\":null}\n", "{\"v\":1,\"v\":null,\"addrs\":[\"1.2.3.4:5\"]}\n",
		"{\"v\":2,\"addrs\":[]}\n", "{\"v\":1.0,\"addrs\":[]}\n", "{\"v\":1e0,\"addrs\":[]}\n", "{\"v\":\"1\",\"addrs\":[]}\n",
		"{\"v\":1}\n", "{\"v\":1,\"addrs\":null}\n", "{\"v\":1,\"addrs\":[null]}\n", "{\"v\":1,\"addrs\":[\"1.2.3.4:5\",\"1.2.3.4:5\"]}\n",
		"{\"v\":1,\"addrs\":[\"1.2.3.4:5\"]}", "{\"v\":1,\"addrs\":[]}\n\n", "\n", "null\n", "[]\n", "{\"v\":1,\"addrs\":[]} x\n",
		"{\"v\":1,\"addrs\":[],\"relays\":[\"a\",null]}\n", "{\"v\":1,\"addrs\":[],\"relays\":[\"a\",1]}\n",
		"{\"v\":1,\"addrs\":[],\"relays\":null}\n", "{\"v\":1,\"addrs\":[],\"relays\":\"a\"}\n",
		"{\"v\":1,\"addrs\":[],\"RELAYS\":[\"b\"],\"relays\":[\"c\"]}\n", "{\"v\":1,\"addrs\":[],\"relays\":[]}\n",
		"{\"v\":1,\"addr\u017fs\":[]}\n", "{\"v\":1,\"addrs\":[],\"relays\":[\"\\ud800x\\udc00\\ud83d\\ude00\\u00e9\\/\"]}\n",
		"{\"v\":1,\"addrs\":[],\"relays\":[\"\xff\xe2\x82\"]}\n", "{\"v\":1,\"addrs\":[],\"k\":\"\\'\"}\n", "{\"v\":1,\"addrs\":[],\"k\":\"\x01\"}\n",
		"{\"v\":9223372036854775807,\"addrs\":[]}\n", "{\"v\":9223372036854775808,\"addrs\":[]}\n", "{\"v\":-1,\"addrs\":[]}\n",
		"{\"v\":01,\"addrs\":[]}\n", "{\"v\":1,\"addrs\":[],}\n", "{\"v\":1 \"addrs\":[]}\n", "{\"v\":true,\"addrs\":[]}\n",
		"{\"v\":1,\"addrs\":{}}\n", "{\"v\":1,\"addrs\":\"1.2.3.4:5\"}\n", "{\"v\":-0,\"addrs\":[]}\n",
		"{\"v\":1,\"addrs\":[\"" + strings.Join(addrs17[:16], "\",\"") + "\"]}\n",
		"{\"v\":1,\"addrs\":[\"" + strings.Join(addrs17, "\",\"") + "\"]}\n",
		"{\"v\":1,\"addrs\":[],\"pad\":\"" + strings.Repeat("p", 1000) + "\"}\n",
		"{\"v\":1,\"addrs\":[\"1.2.3.4:5\",\"1.2.3.4:6\"],\"addrs\":[\"1.2.3.4:7\"],\"addrs\":[null,null]}\n",
		"{\"v\":1,\"addrs\":[\"1.2.3.4:5\"],\"addrs\":[],\"addrs\":[null]}\n",
		"{\"v\":1,\"addrs\":[\"1.2.3.4:5\",\"1.2.3.4:6\",\"1.2.3.4:8\"],\"addrs\":[null,null,null]}\n",
		"{\"v\":1,\"addrs\":[\"1.2.3.4:5\",\"1.2.3.4:6\",\"1.2.3.4:8\"],\"addrs\":[null,null,null,null,null]}\n",
		"{\"v\":1,\"addrs\":[\"1.2.3.4:5\"],\"ADDRS\":null,\"addrs\":[null]}\n",
	}
	rnd := rand.New(rand.NewPCG(3, 5))
	inputs := append([]string(nil), base...)
	alphabet := []byte("{}[]\":,\\ \n\rvaddrsrelaysnul0123456789.eE+-tfu\xff\xc3")
	for i := 0; i < 500; i++ {
		b := []byte(base[rnd.IntN(len(base))])
		switch rnd.IntN(4) {
		case 0:
			b[rnd.IntN(len(b))] = alphabet[rnd.IntN(len(alphabet))]
		case 1:
			at := rnd.IntN(len(b))
			b = append(b[:at], append([]byte{alphabet[rnd.IntN(len(alphabet))]}, b[at:]...)...)
		case 2:
			if len(b) > 1 {
				at := rnd.IntN(len(b) - 1)
				b = append(b[:at], b[at+1:]...)
			}
		case 3:
			b = bytes.ToUpper(b)
		}
		inputs = append(inputs, string(b))
	}
	var dec []discoveryDecodeVector
	for _, s := range inputs {
		v := discoveryDecodeVector{Hex: hex.EncodeToString([]byte(s)), Addrs: []string{}}
		addrs, relays, err := directaddrs.DecodeWithRelays([]byte(s))
		if err != nil {
			v.Err = discoveryAddrsErr(err)
		} else {
			v.Addrs = append(v.Addrs, addrs...)
			v.Relays = relays
		}
		dec = append(dec, v)
	}
	discoveryCheckVector(t, "discovery-directaddrs.json", map[string]any{
		"note": "Go directaddrs: ValidAddr, EncodeWithRelays (hex of the record) and DecodeWithRelays (relays null " +
			"is nil) over hand cases and a seeded mutation corpus; written by discovery_test.go.",
		"valid_addr": valid, "encode": enc, "decode": dec,
	})
}

// ---- live helper for tests/discovery_live.rs ----

// TestDiscoveryLiveHelper is the Go side of the crate's live multicast test. GOAT2_PEN_DISCOVERY_HELPER selects
// "advertise" (announce GOAT2_PEN_DISCOVERY_RECORD until stdin closes, then say goodbye) or "browse" (browse until
// the record of GOAT2_PEN_DISCOVERY_NODE is found, print it, then wait for its goodbye). Both use Go's own
// mdns.ListenMulticastV4(nil) socket with multicast loopback turned on, so a peer on the same host hears them.
func TestDiscoveryLiveHelper(t *testing.T) {
	mode := os.Getenv("GOAT2_PEN_DISCOVERY_HELPER")
	if mode == "" {
		t.Skip("helper for crates/goat2-pen-discovery/tests/discovery_live.rs; runs only as its child")
	}
	conn, group, err := mdns.ListenMulticastV4(nil)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	if err := ipv4.NewPacketConn(conn).SetMulticastLoopback(true); err != nil {
		t.Fatal(err)
	}
	out := bufio.NewWriter(os.Stdout)
	say := func(format string, args ...any) { fmt.Fprintf(out, format+"\n", args...); out.Flush() }
	switch mode {
	case "advertise":
		var d discoveryRecord
		if err := json.Unmarshal([]byte(os.Getenv("GOAT2_PEN_DISCOVERY_RECORD")), &d); err != nil {
			t.Fatal(err)
		}
		a, err := mdns.NewAdvertiser(discoveryRecordIn(d), conn, group)
		if err != nil {
			t.Fatal(err)
		}
		if err := a.Start(context.Background()); err != nil {
			t.Fatal(err)
		}
		say("ready")
		io.Copy(io.Discard, os.Stdin)
		if err := a.Stop(); err != nil {
			t.Fatal(err)
		}
		say("stopped")
	case "browse":
		node, mesh := os.Getenv("GOAT2_PEN_DISCOVERY_NODE"), os.Getenv("GOAT2_PEN_DISCOVERY_MESH")
		b := &mdns.Browser{Transport: conn, TargetAddr: group, Cache: mdns.NewCacheWithMeshFilter(mesh)}
		say("ready")
		find := func() *mdns.Record {
			for _, p := range b.Cache.Peers(time.Now(), mesh) {
				if p.NodeID == node {
					return &p
				}
			}
			return nil
		}
		deadline := time.Now().Add(30 * time.Second)
		for find() == nil {
			if time.Now().After(deadline) {
				t.Fatal("browse: record not found")
			}
			b.Browse(context.Background(), time.Second, mesh)
		}
		rec, err := json.Marshal(discoveryRecordOut(*find()))
		if err != nil {
			t.Fatal(err)
		}
		say("found %s", rec)
		for find() != nil {
			if time.Now().After(deadline) {
				t.Fatal("browse: no goodbye")
			}
			b.Browse(context.Background(), 500*time.Millisecond, mesh)
		}
		say("gone")
	default:
		t.Fatalf("unknown helper mode %q", mode)
	}
}
