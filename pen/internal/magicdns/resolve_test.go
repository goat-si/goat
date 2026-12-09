package magicdns

import (
	"context"
	"encoding/binary"
	"errors"
	"io"
	"net"
	"net/netip"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"golang.org/x/net/dns/dnsmessage"
)

func TestValidName(t *testing.T) {
	good := map[string]string{
		"studio.tail1234.ts.net":      "studio.tail1234.ts.net",
		"Studio.Tail1234.TS.NET.":     "studio.tail1234.ts.net",
		"win.box.tail1234.ts.net":     "win.box.tail1234.ts.net",
		"mac-mini-2.tail-a1b2.ts.net": "mac-mini-2.tail-a1b2.ts.net",
	}
	for in, want := range good {
		if got, ok := ValidName(in); !ok || got != want {
			t.Errorf("ValidName(%q) = %q, %v; want %q", in, got, ok, want)
		}
	}
	for _, bad := range []string{
		"", "ts.net", "tail1234.ts.net", ".tail1234.ts.net", "studio..ts.net", "studio.tail1234.ts.net.evil.com",
		"studio.evilts.net", "studio.tail1234.ts.net..", "-studio.tail1234.ts.net", "studio-.tail1234.ts.net",
		"stu dio.tail1234.ts.net", "stu_dio.tail1234.ts.net", "localhost", "example.com", "100.64.0.1",
		strings.Repeat("a", 64) + ".tail1234.ts.net", strings.Repeat("a.", 125) + "x.ts.net",
	} {
		if got, ok := ValidName(bad); ok {
			t.Errorf("ValidName(%q) = %q, want refused", bad, got)
		}
	}
}

func TestTailnet(t *testing.T) {
	for _, s := range []string{"100.64.0.0", "100.64.0.1", "100.101.1.2", "100.127.255.255", "fd7a:115c:a1e0::1", "fd7a:115c:a1e0:ffff::1", "::ffff:100.64.1.2"} {
		if !Tailnet(netip.MustParseAddr(s)) {
			t.Errorf("Tailnet(%s) = false", s)
		}
	}
	for _, s := range []string{"100.63.255.255", "100.128.0.0", "127.0.0.1", "192.168.1.5", "10.0.0.1", "8.8.8.8", "::1", "fe80::1", "fd7a:115c:a1e1::1", "fd00::1", "2001:4860:4860::8888", "fd7a:115c:a1e0::1%en0"} {
		if Tailnet(netip.MustParseAddr(s)) {
			t.Errorf("Tailnet(%s) = true", s)
		}
	}
	if Tailnet(netip.Addr{}) {
		t.Error("the zero address is a tailnet address")
	}
}

func TestSplitHostPort(t *testing.T) {
	n, p, err := SplitHostPort("Studio.Tail1234.ts.net.:47021")
	if err != nil || n != "studio.tail1234.ts.net" || p != 47021 {
		t.Fatalf("got %q %d %v", n, p, err)
	}
	for _, bad := range []string{"studio.tail1234.ts.net", "studio.tail1234.ts.net:0", "studio.tail1234.ts.net:65536", "studio.tail1234.ts.net:047021", "studio.tail1234.ts.net:+1", "example.com:443", "100.64.0.1:47021", "[fd7a:115c:a1e0::1]:47021"} {
		if _, _, err := SplitHostPort(bad); !errors.Is(err, ErrInvalidName) {
			t.Errorf("SplitHostPort(%q) = %v, want ErrInvalidName", bad, err)
		}
	}
}

// fakeDNS is a DNS server on loopback, UDP and TCP on one port.
type fakeDNS struct {
	addr netip.AddrPort
	udp  net.PacketConn
	tcp  net.Listener
	// answer builds the reply for one question; nil drops it.
	answer    func(q dnsmessage.Question, overTCP bool) *reply
	mu        sync.Mutex
	questions []string
	udpSeen   atomic.Int32
	tcpSeen   atomic.Int32
	// drop drops the first n UDP queries; stray sends a datagram with a wrong id first.
	drop  atomic.Int32
	stray bool
	wg    sync.WaitGroup
}

type reply struct {
	rcode     dnsmessage.RCode
	addrs     []string
	truncated bool
	cname     bool
}

func newFakeDNS(t *testing.T, answer func(q dnsmessage.Question, overTCP bool) *reply) *fakeDNS {
	t.Helper()
	f := &fakeDNS{answer: answer}
	for i := 0; ; i++ {
		u, err := net.ListenPacket("udp4", "127.0.0.1:0")
		if err != nil {
			t.Fatal(err)
		}
		l, err := net.Listen("tcp4", u.LocalAddr().String())
		if err != nil {
			u.Close()
			if i > 20 {
				t.Fatal(err)
			}
			continue
		}
		f.udp, f.tcp = u, l
		f.addr = netip.MustParseAddrPort(u.LocalAddr().String())
		break
	}
	f.wg.Add(2)
	go f.serveUDP()
	go f.serveTCP()
	t.Cleanup(func() {
		f.udp.Close()
		f.tcp.Close()
		f.wg.Wait()
	})
	return f
}

func (f *fakeDNS) resolver() *Resolver {
	return &Resolver{Server: f.addr, Timeout: 2 * time.Second, Retry: 50 * time.Millisecond}
}

func (f *fakeDNS) build(req []byte, overTCP bool) []byte {
	var p dnsmessage.Parser
	h, err := p.Start(req)
	if err != nil {
		return nil
	}
	q, err := p.Question()
	if err != nil {
		return nil
	}
	f.mu.Lock()
	f.questions = append(f.questions, q.Name.String()+"/"+q.Type.String())
	f.mu.Unlock()
	r := f.answer(q, overTCP)
	if r == nil {
		return nil
	}
	b := dnsmessage.NewBuilder(nil, dnsmessage.Header{ID: h.ID, Response: true, RCode: r.rcode, Truncated: r.truncated, RecursionAvailable: true})
	b.EnableCompression()
	b.StartQuestions()
	b.Question(q)
	b.StartAnswers()
	if r.cname {
		target, _ := dnsmessage.NewName("other.tail1234.ts.net.")
		b.CNAMEResource(dnsmessage.ResourceHeader{Name: q.Name, Class: dnsmessage.ClassINET, TTL: 60}, dnsmessage.CNAMEResource{CNAME: target})
	}
	for _, s := range r.addrs {
		a := netip.MustParseAddr(s)
		hdr := dnsmessage.ResourceHeader{Name: q.Name, Class: dnsmessage.ClassINET, TTL: 60}
		if a.Is4() {
			b.AResource(hdr, dnsmessage.AResource{A: a.As4()})
		} else {
			b.AAAAResource(hdr, dnsmessage.AAAAResource{AAAA: a.As16()})
		}
	}
	out, _ := b.Finish()
	return out
}

func (f *fakeDNS) serveUDP() {
	defer f.wg.Done()
	buf := make([]byte, 4096)
	for {
		n, from, err := f.udp.ReadFrom(buf)
		if err != nil {
			return
		}
		f.udpSeen.Add(1)
		if f.drop.Load() > 0 {
			f.drop.Add(-1)
			continue
		}
		out := f.build(buf[:n], false)
		if out == nil {
			continue
		}
		if f.stray {
			bad := append([]byte(nil), out...)
			binary.BigEndian.PutUint16(bad, binary.BigEndian.Uint16(bad)+1)
			// A stray answer naming a loopback address under the wrong id must be ignored.
			f.udp.WriteTo(bad, from)
		}
		f.udp.WriteTo(out, from)
	}
}

func (f *fakeDNS) serveTCP() {
	defer f.wg.Done()
	for {
		c, err := f.tcp.Accept()
		if err != nil {
			return
		}
		f.tcpSeen.Add(1)
		f.wg.Add(1)
		go func() {
			defer f.wg.Done()
			defer c.Close()
			c.SetDeadline(time.Now().Add(5 * time.Second))
			var lb [2]byte
			if _, err := io.ReadFull(c, lb[:]); err != nil {
				return
			}
			req := make([]byte, binary.BigEndian.Uint16(lb[:]))
			if _, err := io.ReadFull(c, req); err != nil {
				return
			}
			out := f.build(req, true)
			if out == nil {
				return
			}
			framed := make([]byte, 2+len(out))
			binary.BigEndian.PutUint16(framed, uint16(len(out)))
			copy(framed[2:], out)
			c.Write(framed)
		}()
	}
}

// byType answers A with v4 and AAAA with v6.
func byType(v4, v6 []string) func(dnsmessage.Question, bool) *reply {
	return func(q dnsmessage.Question, _ bool) *reply {
		if q.Type == dnsmessage.TypeA {
			return &reply{addrs: v4}
		}
		return &reply{addrs: v6}
	}
}

const node = "studio.tail1234.ts.net"

func TestLookupTailnetAnswers(t *testing.T) {
	f := newFakeDNS(t, byType([]string{"100.101.1.2"}, []string{"fd7a:115c:a1e0::1:2"}))
	ctx := context.Background()
	got, err := f.resolver().Lookup(ctx, "Studio.Tail1234.ts.net.", Any)
	if err != nil {
		t.Fatal(err)
	}
	if len(got) != 2 || got[0].String() != "100.101.1.2" || got[1].String() != "fd7a:115c:a1e0::1:2" {
		t.Fatalf("Any = %v", got)
	}
	if got, err := f.resolver().Lookup(ctx, node, V4); err != nil || len(got) != 1 || !got[0].Is4() {
		t.Fatalf("V4 = %v, %v", got, err)
	}
	if got, err := f.resolver().Lookup(ctx, node, V6); err != nil || len(got) != 1 || !got[0].Is6() {
		t.Fatalf("V6 = %v, %v", got, err)
	}
	// Every query is the absolute name: no search list, no suffix.
	f.mu.Lock()
	defer f.mu.Unlock()
	for _, q := range f.questions {
		if !strings.HasPrefix(q, node+"./") {
			t.Fatalf("asked %q", q)
		}
	}
}

func TestLookupRefusesRebinding(t *testing.T) {
	cases := map[string][2][]string{
		"loopback":          {{"127.0.0.1"}, nil},
		"lan":               {{"192.168.1.5"}, nil},
		"public":            {{"8.8.8.8"}, nil},
		"rfc1918":           {{"10.0.0.7"}, nil},
		"mixed v4":          {{"100.64.1.2", "8.8.8.8"}, nil},
		"v6 loopback":       {{"100.64.1.2"}, {"::1"}},
		"v6 link-local":     {nil, {"fe80::1"}},
		"v6 public":         {nil, {"2001:4860:4860::8888"}},
		"v6 other ula":      {nil, {"fd00::1"}},
		"outside cgnat end": {{"100.128.0.1"}, nil},
	}
	for name, c := range cases {
		t.Run(name, func(t *testing.T) {
			f := newFakeDNS(t, byType(c[0], c[1]))
			got, err := f.resolver().Lookup(context.Background(), node, Any)
			if !errors.Is(err, ErrNotTailnet) {
				t.Fatalf("got %v, %v; want ErrNotTailnet", got, err)
			}
		})
	}
	// An outside address in the other family's answer fails a one-family lookup too when it is in its own answer.
	f := newFakeDNS(t, func(q dnsmessage.Question, _ bool) *reply { return &reply{addrs: []string{"100.64.1.2", "::1"}} })
	if _, err := f.resolver().Lookup(context.Background(), node, V4); !errors.Is(err, ErrNotTailnet) {
		t.Fatalf("an A answer carrying an outside AAAA record: %v", err)
	}
}

func TestLookupErrors(t *testing.T) {
	ctx := context.Background()
	nx := newFakeDNS(t, func(dnsmessage.Question, bool) *reply { return &reply{rcode: dnsmessage.RCodeNameError} })
	if _, err := nx.resolver().Lookup(ctx, node, Any); !errors.Is(err, ErrNotFound) {
		t.Fatalf("NXDOMAIN: %v", err)
	}
	empty := newFakeDNS(t, byType(nil, nil))
	if _, err := empty.resolver().Lookup(ctx, node, Any); !errors.Is(err, ErrNotFound) {
		t.Fatalf("no records: %v", err)
	}
	cname := newFakeDNS(t, func(dnsmessage.Question, bool) *reply { return &reply{cname: true} })
	if _, err := cname.resolver().Lookup(ctx, node, V4); !errors.Is(err, ErrNotFound) {
		t.Fatalf("a CNAME only: %v", err)
	}
	// One family failing fails the lookup (no partial answers).
	partial := newFakeDNS(t, func(q dnsmessage.Question, _ bool) *reply {
		if q.Type == dnsmessage.TypeA {
			return &reply{addrs: []string{"100.64.1.2"}}
		}
		return &reply{rcode: dnsmessage.RCodeServerFailure}
	})
	if got, err := partial.resolver().Lookup(ctx, node, Any); err == nil {
		t.Fatalf("SERVFAIL on AAAA answered %v", got)
	}
	// An outside address wins over the other family's failure, whichever query ends first.
	for _, failType := range []dnsmessage.Type{dnsmessage.TypeA, dnsmessage.TypeAAAA} {
		rebind := newFakeDNS(t, func(q dnsmessage.Question, _ bool) *reply {
			if q.Type == failType {
				return &reply{rcode: dnsmessage.RCodeServerFailure}
			}
			return &reply{addrs: []string{"127.0.0.1", "::1"}}
		})
		if _, err := rebind.resolver().Lookup(ctx, node, Any); !errors.Is(err, ErrNotTailnet) {
			t.Fatalf("%v failing beside a rebinding answer: %v, want ErrNotTailnet", failType, err)
		}
	}
	// A name that is not a MagicDNS name is never asked for.
	f := newFakeDNS(t, byType([]string{"100.64.1.2"}, nil))
	for _, bad := range []string{"localhost", "example.com", "studio.tail1234.ts.net.evil.com"} {
		if _, err := f.resolver().Lookup(ctx, bad, Any); !errors.Is(err, ErrInvalidName) {
			t.Fatalf("%q: %v", bad, err)
		}
	}
	if n := f.udpSeen.Load(); n != 0 {
		t.Fatalf("invalid names sent %d queries", n)
	}
}

func TestLookupTruncatedFallsBackToTCP(t *testing.T) {
	f := newFakeDNS(t, func(q dnsmessage.Question, overTCP bool) *reply {
		if !overTCP {
			return &reply{truncated: true}
		}
		return &reply{addrs: []string{"100.64.9.9"}}
	})
	got, err := f.resolver().Lookup(context.Background(), node, V4)
	if err != nil || len(got) != 1 || got[0].String() != "100.64.9.9" {
		t.Fatalf("got %v, %v", got, err)
	}
	if f.tcpSeen.Load() != 1 {
		t.Fatalf("TCP queries: %d", f.tcpSeen.Load())
	}
	// The TCP answer is checked like a UDP one.
	bad := newFakeDNS(t, func(q dnsmessage.Question, overTCP bool) *reply {
		if !overTCP {
			return &reply{truncated: true}
		}
		return &reply{addrs: []string{"127.0.0.1"}}
	})
	if _, err := bad.resolver().Lookup(context.Background(), node, V4); !errors.Is(err, ErrNotTailnet) {
		t.Fatalf("TCP rebinding: %v", err)
	}
	// A truncated TCP answer is incomplete and refused.
	trunc := newFakeDNS(t, func(q dnsmessage.Question, overTCP bool) *reply {
		return &reply{truncated: true, addrs: []string{"100.64.9.9"}}
	})
	if got, err := trunc.resolver().Lookup(context.Background(), node, V4); err == nil {
		t.Fatalf("a truncated TCP answer was taken: %v", got)
	}
}

func TestLookupResendsAndIgnoresStrays(t *testing.T) {
	f := newFakeDNS(t, byType([]string{"100.64.1.2"}, nil))
	f.drop.Store(2)
	f.stray = true
	got, err := f.resolver().Lookup(context.Background(), node, V4)
	if err != nil || len(got) != 1 {
		t.Fatalf("got %v, %v", got, err)
	}
	if f.udpSeen.Load() < 3 {
		t.Fatalf("sent %d queries, want a resend after each drop", f.udpSeen.Load())
	}
}

func TestLookupTimeoutAndCancel(t *testing.T) {
	f := newFakeDNS(t, func(dnsmessage.Question, bool) *reply { return nil })
	r := f.resolver()
	r.Timeout = 200 * time.Millisecond
	start := time.Now()
	if _, err := r.Lookup(context.Background(), node, Any); !errors.Is(err, context.DeadlineExceeded) {
		t.Fatalf("silent resolver: %v", err)
	}
	if d := time.Since(start); d > 2*time.Second {
		t.Fatalf("lookup took %v past its 200ms bound", d)
	}
	ctx, cancel := context.WithCancel(context.Background())
	r.Timeout = 10 * time.Second
	time.AfterFunc(100*time.Millisecond, cancel)
	start = time.Now()
	if _, err := r.Lookup(ctx, node, Any); !errors.Is(err, context.Canceled) {
		t.Fatalf("cancelled lookup: %v", err)
	}
	if d := time.Since(start); d > 2*time.Second {
		t.Fatalf("cancel took %v", d)
	}
}

func TestDefaultResolverIsQuad100(t *testing.T) {
	if (&Resolver{}).server() != netip.MustParseAddrPort("100.100.100.100:53") {
		t.Fatal("the default resolver is not Tailscale's")
	}
}
