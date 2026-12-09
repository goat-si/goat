package magicdns

import (
	"context"
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/rand"
	"crypto/tls"
	"crypto/x509"
	"crypto/x509/pkix"
	"errors"
	"math/big"
	"net"
	"net/netip"
	"sync"
	"sync/atomic"
	"testing"
	"time"
)

// redirect is a Dial that records the pinned address it was asked for and connects to a loopback listener instead.
type redirect struct {
	to     string
	mu     sync.Mutex
	dialed []string
	closed atomic.Int32
}

func (r *redirect) dial(ctx context.Context, network, address string) (net.Conn, error) {
	r.mu.Lock()
	r.dialed = append(r.dialed, network+" "+address)
	r.mu.Unlock()
	var d net.Dialer
	c, err := d.DialContext(ctx, "tcp", r.to)
	if err != nil {
		return nil, err
	}
	return &trackedConn{Conn: c, closed: &r.closed}, nil
}

type trackedConn struct {
	net.Conn
	closed *atomic.Int32
	once   sync.Once
}

func (c *trackedConn) Close() error {
	c.once.Do(func() { c.closed.Add(1) })
	return c.Conn.Close()
}

func fixed(addrs ...string) (func(context.Context, string, Family) ([]netip.Addr, error), *atomic.Int32) {
	var n atomic.Int32
	return func(_ context.Context, name string, _ Family) ([]netip.Addr, error) {
		n.Add(1)
		if name != node {
			return nil, ErrNotFound
		}
		var out []netip.Addr
		for _, a := range addrs {
			out = append(out, netip.MustParseAddr(a))
		}
		return out, nil
	}, &n
}

func TestDialerChecksAnyLookupAndPinsTheIP(t *testing.T) {
	ctx := context.Background()
	for _, bad := range []string{"127.0.0.1", "192.168.1.5", "8.8.8.8", "::1"} {
		var called atomic.Int32
		lookup, _ := fixed("100.64.1.2", bad)
		d := &Dialer{Lookup: lookup, Dial: func(context.Context, string, string) (net.Conn, error) {
			called.Add(1)
			return nil, errors.New("dialed")
		}}
		if _, err := d.DialContext(ctx, "tcp", node+":47021"); !errors.Is(err, ErrNotTailnet) {
			t.Fatalf("%s: %v", bad, err)
		}
		if called.Load() != 0 {
			t.Fatalf("%s: dialed after a rebinding answer", bad)
		}
	}

	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer ln.Close()
	go func() {
		for {
			c, err := ln.Accept()
			if err != nil {
				return
			}
			c.Close()
		}
	}()
	for _, tc := range []struct{ answer, network, want string }{
		{"100.101.1.2", "tcp", "tcp 100.101.1.2:47021"},
		{"fd7a:115c:a1e0::5", "tcp", "tcp [fd7a:115c:a1e0::5]:47021"},
		{"100.101.1.2", "tcp4", "tcp4 100.101.1.2:47021"},
	} {
		r := &redirect{to: ln.Addr().String()}
		lookup, _ := fixed(tc.answer)
		d := &Dialer{Lookup: lookup, Dial: r.dial}
		c, err := d.DialContext(ctx, tc.network, "Studio.tail1234.ts.net:47021")
		if err != nil {
			t.Fatal(err)
		}
		c.Close()
		if len(r.dialed) != 1 || r.dialed[0] != tc.want {
			t.Fatalf("dialed %v, want %q", r.dialed, tc.want)
		}
	}
	// A family the answer does not hold is refused.
	lookup, _ := fixed("fd7a:115c:a1e0::5")
	if _, err := (&Dialer{Lookup: lookup}).DialContext(ctx, "tcp4", node+":1"); err == nil {
		t.Fatal("tcp4 took an IPv6 answer")
	}
	// Names and networks outside the contract are refused before any lookup.
	lookup, n := fixed("100.64.1.2")
	d := &Dialer{Lookup: lookup}
	for _, a := range []string{"example.com:443", "100.64.1.2:443", node} {
		if _, err := d.DialContext(ctx, "tcp", a); !errors.Is(err, ErrInvalidName) {
			t.Fatalf("%q: %v", a, err)
		}
	}
	if _, err := d.DialContext(ctx, "udp", node+":53"); err == nil {
		t.Fatal("udp was dialed")
	}
	if n.Load() != 0 {
		t.Fatal("a refused address was looked up")
	}
}

func TestDialerTriesTheNextAddressAndHonoursTimeoutAndCancel(t *testing.T) {
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer ln.Close()
	go func() {
		for {
			c, err := ln.Accept()
			if err != nil {
				return
			}
			c.Close()
		}
	}()
	var mu sync.Mutex
	var tried []string
	hang := func(ctx context.Context, network, address string) (net.Conn, error) {
		mu.Lock()
		tried = append(tried, address)
		mu.Unlock()
		if address == "100.64.0.1:9" {
			<-ctx.Done()
			return nil, ctx.Err()
		}
		var d net.Dialer
		return d.DialContext(ctx, "tcp", ln.Addr().String())
	}
	lookup, _ := fixed("100.64.0.1", "100.64.0.2")
	d := &Dialer{Lookup: lookup, Dial: hang, ConnectTimeout: 100 * time.Millisecond}
	start := time.Now()
	c, err := d.DialContext(context.Background(), "tcp", node+":9")
	if err != nil {
		t.Fatal(err)
	}
	c.Close()
	if len(tried) != 2 || time.Since(start) > 3*time.Second {
		t.Fatalf("tried %v in %v", tried, time.Since(start))
	}

	// A cancelled dial ends with ctx's error, promptly, and tries nothing more.
	lookup, _ = fixed("100.64.0.1", "100.64.0.2")
	tried = nil
	d = &Dialer{Lookup: lookup, Dial: hang, ConnectTimeout: 10 * time.Second}
	ctx, cancel := context.WithCancel(context.Background())
	time.AfterFunc(100*time.Millisecond, cancel)
	start = time.Now()
	if _, err := d.DialContext(ctx, "tcp", node+":9"); !errors.Is(err, context.Canceled) {
		t.Fatalf("cancelled dial: %v", err)
	}
	if time.Since(start) > 3*time.Second || len(tried) != 1 {
		t.Fatalf("cancel took %v, tried %v", time.Since(start), tried)
	}
}

func TestPinnedReusesOneResolution(t *testing.T) {
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer ln.Close()
	go func() {
		for {
			c, err := ln.Accept()
			if err != nil {
				return
			}
			c.Close()
		}
	}()
	lookup, n := fixed("100.64.3.4")
	r := &redirect{to: ln.Addr().String()}
	d := &Dialer{Lookup: lookup, Dial: r.dial}
	addrs, err := d.Resolve(context.Background(), node, Any)
	if err != nil {
		t.Fatal(err)
	}
	pin := d.Pinned(node, 47021, addrs)
	for range 2 {
		c, err := pin(context.Background(), "tcp", "STUDIO.tail1234.ts.net:47021")
		if err != nil {
			t.Fatal(err)
		}
		c.Close()
	}
	if n.Load() != 1 {
		t.Fatalf("looked up %d times", n.Load())
	}
	for _, other := range []string{"other.tail1234.ts.net:47021", node + ":47022", "100.64.3.4:47021", "127.0.0.1:47021"} {
		if _, err := pin(context.Background(), "tcp", other); err == nil {
			t.Fatalf("pinned dial took %q", other)
		}
	}
	// Pinned addresses are checked again.
	bad := d.Pinned(node, 47021, []netip.Addr{netip.MustParseAddr("127.0.0.1")})
	if _, err := bad(context.Background(), "tcp", node+":47021"); !errors.Is(err, ErrNotTailnet) {
		t.Fatalf("pinned loopback: %v", err)
	}
	for _, d := range r.dialed {
		if d != "tcp 100.64.3.4:47021" {
			t.Fatalf("dialed %q", d)
		}
	}
}

// selfSigned makes a certificate for names.
func selfSigned(t *testing.T, names ...string) (tls.Certificate, *x509.CertPool) {
	t.Helper()
	key, err := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	tmpl := &x509.Certificate{
		SerialNumber: big.NewInt(1), Subject: pkix.Name{CommonName: names[0]}, DNSNames: names,
		NotBefore: time.Now().Add(-time.Hour), NotAfter: time.Now().Add(time.Hour),
		KeyUsage: x509.KeyUsageDigitalSignature, ExtKeyUsage: []x509.ExtKeyUsage{x509.ExtKeyUsageServerAuth},
		BasicConstraintsValid: true, IsCA: true,
	}
	der, err := x509.CreateCertificate(rand.Reader, tmpl, tmpl, &key.PublicKey, key)
	if err != nil {
		t.Fatal(err)
	}
	leaf, _ := x509.ParseCertificate(der)
	pool := x509.NewCertPool()
	pool.AddCert(leaf)
	return tls.Certificate{Certificate: [][]byte{der}, PrivateKey: key, Leaf: leaf}, pool
}

// tlsServer serves TLS with cert on loopback and reports each ClientHello's SNI.
func tlsServer(t *testing.T, cert tls.Certificate) (string, <-chan string) {
	t.Helper()
	sni := make(chan string, 8)
	ln, err := tls.Listen("tcp", "127.0.0.1:0", &tls.Config{
		Certificates: []tls.Certificate{cert},
		GetConfigForClient: func(h *tls.ClientHelloInfo) (*tls.Config, error) {
			sni <- h.ServerName
			return nil, nil
		},
	})
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { ln.Close() })
	go func() {
		for {
			c, err := ln.Accept()
			if err != nil {
				return
			}
			go func() {
				defer c.Close()
				c.SetDeadline(time.Now().Add(5 * time.Second))
				if tc, ok := c.(*tls.Conn); ok && tc.Handshake() == nil {
					tc.Write([]byte("ok"))
				}
			}()
		}
	}()
	return ln.Addr().String(), sni
}

func TestDialTLSKeepsTheNameAsSNI(t *testing.T) {
	cert, pool := selfSigned(t, node)
	addr, sni := tlsServer(t, cert)
	lookup, _ := fixed("100.101.1.2")
	r := &redirect{to: addr}
	d := &Dialer{Lookup: lookup, Dial: r.dial}
	c, err := d.DialTLSContext(context.Background(), "tcp", "Studio.Tail1234.ts.net:443", &tls.Config{RootCAs: pool})
	if err != nil {
		t.Fatal(err)
	}
	defer c.Close()
	if got := <-sni; got != node {
		t.Fatalf("SNI %q, want %q", got, node)
	}
	if st := c.ConnectionState(); st.ServerName != node || len(st.VerifiedChains) == 0 {
		t.Fatalf("state: server name %q, %d verified chains", st.ServerName, len(st.VerifiedChains))
	}
	if len(r.dialed) != 1 || r.dialed[0] != "tcp 100.101.1.2:443" {
		t.Fatalf("dialed %v, want the pinned tailnet IP", r.dialed)
	}

	// A config naming another server is refused before any dial.
	if _, err := d.DialTLSContext(context.Background(), "tcp", node+":443", &tls.Config{RootCAs: pool, ServerName: "evil.example.com"}); err == nil {
		t.Fatal("took another ServerName")
	}
	if len(r.dialed) != 1 {
		t.Fatal("dialed for a refused ServerName")
	}
}

func TestDialTLSClosesOnAFailedHandshake(t *testing.T) {
	// The server's certificate names another machine: verification on the MagicDNS name fails.
	cert, pool := selfSigned(t, "other.tail1234.ts.net")
	addr, sni := tlsServer(t, cert)
	lookup, _ := fixed("100.101.1.2")
	r := &redirect{to: addr}
	d := &Dialer{Lookup: lookup, Dial: r.dial}
	if _, err := d.DialTLSContext(context.Background(), "tcp", node+":443", &tls.Config{RootCAs: pool}); err == nil {
		t.Fatal("handshake with a certificate for another name succeeded")
	}
	if got := <-sni; got != node {
		t.Fatalf("SNI %q", got)
	}
	if r.closed.Load() != 1 {
		t.Fatalf("closed %d connections, want 1", r.closed.Load())
	}

	// A handshake that never ends is cut by ctx, and its connection closed.
	silent, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer silent.Close()
	held := make(chan net.Conn, 1)
	go func() {
		if c, err := silent.Accept(); err == nil {
			held <- c
		}
	}()
	r2 := &redirect{to: silent.Addr().String()}
	d2 := &Dialer{Lookup: lookup, Dial: r2.dial}
	ctx, cancel := context.WithTimeout(context.Background(), 150*time.Millisecond)
	defer cancel()
	if _, err := d2.DialTLSContext(ctx, "tcp", node+":443", &tls.Config{RootCAs: pool}); err == nil {
		t.Fatal("silent server handshake succeeded")
	}
	if r2.closed.Load() != 1 {
		t.Fatalf("closed %d connections after a cut handshake, want 1", r2.closed.Load())
	}
	select {
	case c := <-held:
		c.Close()
	case <-time.After(time.Second):
	}
}
