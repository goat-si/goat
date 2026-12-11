package cli

import (
	"bytes"
	"context"
	"crypto/ecdsa"
	"crypto/ed25519"
	"crypto/elliptic"
	"crypto/rand"
	"crypto/tls"
	"crypto/x509"
	"crypto/x509/pkix"
	"encoding/json"
	"encoding/pem"
	"math/big"
	"net"
	"net/http"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/coder/websocket"
	"github.com/goat-si/goat/apps/pen/internal/daemon"
	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/relayserver"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
	"github.com/goat-si/goat/apps/pen/internal/state"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

func TestRelayServeFlagsAreValidatedWithoutACME(t *testing.T) {
	bad := map[string][]string{
		"no mode":                 {"--listen", ":0"},
		"two modes":               {"--plain", "--cert", "c", "--key", "k"},
		"autocert without cache":  {"--autocert", "1-2-3-4.sslip.io"},
		"autocert with an IP":     {"--autocert", "1.2.3.4", "--cache", "/tmp/x"},
		"cache without autocert":  {"--plain", "--cache", "/tmp/x"},
		"cert without key":        {"--cert", "c"},
		"origin with a path":      {"--plain", "--public-origin", "wss://relay.example/x"},
		"origin not normalized":   {"--plain", "--public-origin", "wss://Relay.example:443"},
		"cert without an origin":  {"--cert", "c", "--key", "k", "--listen", ":8443"},
		"plain on every address":  {"--plain", "--listen", ":8080"},
		"autocert origin differs": {"--autocert", "a.sslip.io", "--cache", "/tmp/x", "--public-origin", "wss://b.sslip.io"},
		"autocert off port 443":   {"--autocert", "a.sslip.io", "--cache", "/tmp/x", "--listen", ":8443"},
		"zero socket cap":         {"--plain", "--listen", "127.0.0.1:0", "--max-sockets", "0"},
		"negative per-IP cap":     {"--plain", "--listen", "127.0.0.1:0", "--max-per-ip", "-1"},
		"zero queue budget":       {"--plain", "--listen", "127.0.0.1:0", "--max-queued-mib", "0"},
		"zero source share":       {"--plain", "--listen", "127.0.0.1:0", "--max-queued-per-source-mib", "0"},
		"zero unauth cap":         {"--plain", "--listen", "127.0.0.1:0", "--max-unauth-per-node", "0"},
		"negative metered cap":    {"--plain", "--listen", "127.0.0.1:0", "--metered-cap-mib", "-1"},
		"zero control rate":       {"--plain", "--listen", "127.0.0.1:0", "--control-rate-kib", "0"},
		"zero control burst":      {"--plain", "--listen", "127.0.0.1:0", "--control-burst-mib", "0"},
		"zero active per node":    {"--plain", "--listen", "127.0.0.1:0", "--max-active-per-node", "0"},
		"zero pending per node":   {"--plain", "--listen", "127.0.0.1:0", "--max-pending-per-node", "0"},
	}
	for name, args := range bad {
		if _, err := parseServe(args, &bytes.Buffer{}); err == nil {
			t.Fatalf("%s: accepted %v", name, args)
		}
	}
	good := [][]string{
		{"--autocert", "203-0-113-7.sslip.io", "--cache", "/tmp/pen-acme"},
		{"--cert", "c.pem", "--key", "k.pem", "--listen", ":8443", "--public-origin", "wss://relay.example:8443"},
		{"--plain", "--listen", ":8080", "--public-origin", "wss://relay.example"},
		{"--plain", "--listen", "127.0.0.1:0"},
		{"--plain", "--listen", "127.0.0.1:0", "--enable-v2-tunnel", "--max-active-per-node", "512", "--max-pending-per-node", "128"},
	}
	for _, args := range good {
		if _, err := parseServe(args, &bytes.Buffer{}); err != nil {
			t.Fatalf("%v: %v", args, err)
		}
	}
	c, err := parseServe([]string{"--plain", "--listen", "127.0.0.1:0"}, &bytes.Buffer{})
	if err != nil || c.meter.Cap != 0 {
		t.Fatalf("metering is on by default: %+v (%v)", c.meter, err)
	}
	c, err = parseServe([]string{"--plain", "--listen", "127.0.0.1:0", "--metered-cap-mib", "4768", "--control-rate-kib", "16", "--control-burst-mib", "8"}, &bytes.Buffer{})
	if want := (relayserver.Meter{Cap: 4768 << 20, ControlRate: 16 << 10, ControlBurst: 8 << 20}); err != nil || c.meter != want {
		t.Fatalf("meter %+v (%v), want %+v", c.meter, err, want)
	}
}

func TestAutocertIssuesForItsOneHostOnly(t *testing.T) {
	c, err := parseServe([]string{"--autocert", "203-0-113-7.sslip.io", "--cache", t.TempDir()}, &bytes.Buffer{})
	if err != nil {
		t.Fatal(err)
	}
	m := autocertManager(c)
	if err := m.HostPolicy(context.Background(), "203-0-113-7.sslip.io"); err != nil {
		t.Fatalf("own host refused: %v", err)
	}
	if err := m.HostPolicy(context.Background(), "attacker.example"); err == nil {
		t.Fatal("another host would get a certificate")
	}
}

// selfSigned writes a certificate for 127.0.0.1 and returns its pool.
func selfSigned(t *testing.T, dir string) (certFile, keyFile string, pool *x509.CertPool) {
	t.Helper()
	key, _ := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	tmpl := &x509.Certificate{
		SerialNumber: big.NewInt(1), Subject: pkix.Name{CommonName: "pen test"},
		NotBefore: time.Now().Add(-time.Hour), NotAfter: time.Now().Add(time.Hour),
		IPAddresses: []net.IP{net.ParseIP("127.0.0.1")}, KeyUsage: x509.KeyUsageDigitalSignature,
		ExtKeyUsage: []x509.ExtKeyUsage{x509.ExtKeyUsageServerAuth},
	}
	der, err := x509.CreateCertificate(rand.Reader, tmpl, tmpl, &key.PublicKey, key)
	if err != nil {
		t.Fatal(err)
	}
	kder, _ := x509.MarshalECPrivateKey(key)
	certFile, keyFile = filepath.Join(dir, "cert.pem"), filepath.Join(dir, "key.pem")
	os.WriteFile(certFile, pem.EncodeToMemory(&pem.Block{Type: "CERTIFICATE", Bytes: der}), 0o600)
	os.WriteFile(keyFile, pem.EncodeToMemory(&pem.Block{Type: "EC PRIVATE KEY", Bytes: kder}), 0o600)
	cert, _ := x509.ParseCertificate(der)
	pool = x509.NewCertPool()
	pool.AddCert(cert)
	return certFile, keyFile, pool
}

func TestRelayServeWithCertAndKeyBindsUplinksToItsPublicOrigin(t *testing.T) {
	certFile, keyFile, pool := selfSigned(t, t.TempDir())
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	addr := ln.Addr().String()
	origin := "wss://" + addr
	c, err := parseServe([]string{"--cert", certFile, "--key", keyFile, "--listen", addr, "--public-origin", origin}, &bytes.Buffer{})
	if err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	online := make(chan string, 4)
	go serveOn(ctx, c, ln, nil, relayserver.Hooks{OnUplink: func(id string) { online <- id }})
	url := "https://" + addr
	tlsConf := &tls.Config{RootCAs: pool}
	relay.TLSConfig = tlsConf
	defer func() { relay.TLSConfig = nil }()
	id, _ := ident.Generate(nil)
	up := relay.NewUplink(url, id)
	go up.Run(ctx)
	if got := <-online; got != id.NodeID() {
		t.Fatalf("online %s", got)
	}
	conn, err := relay.Dial(ctx, url, id.NodeID())
	if err != nil {
		t.Fatal(err)
	}
	n, err := up.Accept(ctx)
	if err != nil {
		t.Fatal(err)
	}
	conn.Send([]byte("over tls"))
	if p, err := n.Recv(ctx); err != nil || string(p) != "over tls" {
		t.Fatalf("node got %q, %v", p, err)
	}

	client := &http.Client{Transport: &http.Transport{TLSClientConfig: tlsConf}}
	other, _ := ident.Generate(nil)
	wsURL := "wss://" + addr + "/v1/node/" + other.NodeID()
	// Another Host on the same TLS listener is refused before any upgrade.
	_, res, err := websocket.Dial(ctx, wsURL, &websocket.DialOptions{HTTPClient: client, Host: "other.example"})
	if err == nil || res == nil || res.StatusCode != http.StatusMisdirectedRequest {
		t.Fatalf("Host other.example: %v, want 421", err)
	}
	// A signature over another origin does not authenticate.
	ws, _, err := websocket.Dial(ctx, wsURL, &websocket.DialOptions{HTTPClient: client})
	if err != nil {
		t.Fatal(err)
	}
	_, challenge, err := ws.Read(ctx)
	if err != nil {
		t.Fatal(err)
	}
	sig := ed25519.Sign(other.SignPriv, wire.ChallengeMessage("wss://other.example", other.NodeID(), challenge))
	ws.Write(ctx, websocket.MessageBinary, append(append([]byte(nil), other.SignPub...), sig...))
	if _, _, err := ws.Read(ctx); websocket.CloseStatus(err) != websocket.StatusCode(wire.CodeRelayAuth) {
		t.Fatalf("signature over wss://other.example: %v, want 4403", err)
	}
}

func TestRelayAddKeepsConcurrentOfflineAdd(t *testing.T) {
	dir := t.TempDir()
	t.Setenv("GOAT2_PEN_HOME", dir)
	st, err := state.OpenDir(dir)
	if err != nil {
		t.Fatal(err)
	}
	c := state.Config{Name: "a"}
	c.SetRelays([]string{"https://a.example"})
	if err := st.SaveConfig(c); err != nil {
		t.Fatal(err)
	}
	afterRelayConfigRead = func() {
		afterRelayConfigRead = nil
		var out, errOut bytes.Buffer
		if code := RunRelay([]string{"add", "https://c.example"}, &out, &errOut); code != 0 {
			t.Fatalf("second add: %d %s", code, errOut.String())
		}
	}
	t.Cleanup(func() { afterRelayConfigRead = nil })
	var out, errOut bytes.Buffer
	if code := RunRelay([]string{"add", "https://b.example"}, &out, &errOut); code != 0 {
		t.Fatalf("first add: %d %s", code, errOut.String())
	}
	got, err := st.LoadConfig()
	if err != nil {
		t.Fatal(err)
	}
	if list := strings.Join(got.RelayList(), ","); list != "https://a.example,https://c.example,https://b.example" {
		t.Fatalf("relays after both adds: %s", list)
	}
}

func TestRelayEditChecksLockedConfig(t *testing.T) {
	for _, tt := range []struct {
		name, verb, url, message string
		initial, updated, want   []string
		code                     int
	}{
		{"already added", "add", "https://b.example", "already a relay", []string{"https://a.example"}, []string{"https://a.example", "https://b.example"}, []string{"https://a.example", "https://b.example"}, 0},
		{"already removed", "rm", "https://b.example", "not one of this node's relays", []string{"https://a.example", "https://b.example"}, []string{"https://a.example"}, []string{"https://a.example"}, 1},
		{"last relay", "rm", "https://b.example", "direct / Tailscale mode", []string{"https://a.example", "https://b.example"}, []string{"https://b.example"}, nil, 0},
		{"invalid duplicate origin", "add", "wss://B.example:443", "", []string{"https://a.example"}, []string{"https://a.example", "https://b.example"}, []string{"https://a.example", "https://b.example"}, 1},
	} {
		t.Run(tt.name, func(t *testing.T) {
			dir := t.TempDir()
			t.Setenv("GOAT2_PEN_HOME", dir)
			st, err := state.OpenDir(dir)
			if err != nil {
				t.Fatal(err)
			}
			c := state.Config{Name: "a"}
			c.SetRelays(tt.initial)
			if err := st.SaveConfig(c); err != nil {
				t.Fatal(err)
			}
			afterRelayConfigRead = func() {
				if err := st.UpdateConfig(func(c *state.Config) { c.SetRelays(tt.updated) }); err != nil {
					t.Fatal(err)
				}
			}
			t.Cleanup(func() { afterRelayConfigRead = nil })
			var out, errOut bytes.Buffer
			if code := RunRelay([]string{tt.verb, tt.url}, &out, &errOut); code != tt.code {
				t.Fatalf("exit %d, want %d: %s", code, tt.code, errOut.String())
			}
			if !strings.Contains(out.String()+errOut.String(), tt.message) {
				t.Fatalf("output: %s %s", &out, &errOut)
			}
			got, err := st.LoadConfig()
			if err != nil {
				t.Fatal(err)
			}
			if strings.Join(got.RelayList(), ",") != strings.Join(tt.want, ",") {
				t.Fatalf("relays: %v, want %v", got.RelayList(), tt.want)
			}
		})
	}
}

// An offline edit that changes nothing (already a relay, not a relay, invalid) leaves
// config.json exactly as it was, including fields this binary does not know.
func TestARefusedOfflineRelayEditLeavesTheConfigUntouched(t *testing.T) {
	for _, args := range [][]string{
		{"add", "https://a.example"},
		{"rm", "https://x.example"},
		{"add", "wss://A.example:443"},
	} {
		t.Run(strings.Join(args, " "), func(t *testing.T) {
			dir := t.TempDir()
			t.Setenv("GOAT2_PEN_HOME", dir)
			st, err := state.OpenDir(dir)
			if err != nil {
				t.Fatal(err)
			}
			raw := []byte(`{"name":"a","relays":["https://a.example"],"relay":"https://a.example","future":1}`)
			if err := os.WriteFile(st.Path("config.json"), raw, 0o600); err != nil {
				t.Fatal(err)
			}
			var out, errOut bytes.Buffer
			RunRelay(args, &out, &errOut)
			got, err := os.ReadFile(st.Path("config.json"))
			if err != nil {
				t.Fatal(err)
			}
			if !bytes.Equal(got, raw) {
				t.Fatalf("config.json rewritten: %s", got)
			}
		})
	}
}

func TestRelayAddRmEditTheConfigAndAllowZeroRelay(t *testing.T) {
	dir := t.TempDir()
	t.Setenv("GOAT2_PEN_HOME", dir)
	st, _ := state.OpenDir(dir)
	c := state.Config{Name: "a"}
	c.SetRelays([]string{"https://a.example"})
	st.SaveConfig(c)
	var out, errOut bytes.Buffer
	if code := RunRelay([]string{"add", "https://b.example/"}, &out, &errOut); code != 0 {
		t.Fatalf("add: %d %s", code, errOut.String())
	}
	if code := RunRelay([]string{"add", "http://c.example"}, &out, &errOut); code == 0 {
		t.Fatal("plain http to a public host accepted in a relay list")
	}
	if code := RunRelay([]string{"add", "wss://B.example:443"}, &out, &errOut); code == 0 {
		t.Fatal("the same relay under another spelling was added")
	}
	if code := RunRelay([]string{"rm", "https://a.example"}, &out, &errOut); code != 0 {
		t.Fatalf("rm: %d %s", code, errOut.String())
	}
	out.Reset()
	errOut.Reset()
	if code := RunRelay([]string{"rm", "https://b.example"}, &out, &errOut); code != 0 {
		t.Fatalf("rm last relay: %d %s", code, errOut.String())
	}
	if !strings.Contains(out.String(), "direct / Tailscale mode") {
		t.Fatalf("rm last relay stdout = %q, want direct / Tailscale mode note", out.String())
	}
	got, _ := st.LoadConfig()
	if len(got.RelayList()) != 0 || got.Relay != "" {
		t.Fatalf("config after removing last relay: %+v, want empty relays", got)
	}
	// The removal was on purpose: a host start (goat2-pen up --default-relays) keeps it (P0 2026-12-09).
	if !got.RelaysOff {
		t.Fatalf("config after removing last relay: %+v, want relaysOff", got)
	}
	if code := RunRelay([]string{"add", "https://a.example"}, &out, &errOut); code != 0 {
		t.Fatalf("add after rm: %d %s", code, errOut.String())
	}
	if got, _ = st.LoadConfig(); got.RelaysOff || !slices.Equal(got.RelayList(), []string{"https://a.example"}) {
		t.Fatalf("config after adding a relay again: %+v, want the relay and no relaysOff", got)
	}
}

func TestRelayRmLastRelaySwitchesRunningDaemonToZeroRelayMode(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()

	dir, err := os.MkdirTemp(tmpRoot(), "penrelayrm")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { os.RemoveAll(dir) })
	t.Setenv("GOAT2_PEN_HOME", dir)

	st, err := state.OpenDir(dir)
	if err != nil {
		t.Fatal(err)
	}
	id, _, err := st.EnsureIdentity()
	if err != nil {
		t.Fatal(err)
	}
	cfg := state.Config{Name: "a"}
	cfg.SetRelays([]string{rs.URL})
	if err := st.SaveConfig(cfg); err != nil {
		t.Fatal(err)
	}
	if _, err := mesh.FoundWithOwner(st, id, "a", "Owner", time.Now().UnixMilli()); err != nil {
		t.Fatal(err)
	}

	ready := make(chan struct{})
	d, err := daemon.New(daemon.Options{
		Store:       st,
		Logf:        t.Logf,
		HostKeyGlob: "none",
		KnownHosts:  "none",
		SSHUser:     "none",
		Ready:       func() { close(ready) },
	})
	if err != nil {
		t.Fatal(err)
	}
	done := make(chan error, 1)
	go func() { done <- d.Run(ctx) }()
	select {
	case <-ready:
	case err := <-done:
		t.Fatalf("daemon exited before ready: %v", err)
	}
	t.Cleanup(func() {
		d.Stop()
		<-done
	})

	if err := rs.WaitOnline(ctx, d.NodeID()); err != nil {
		t.Fatal(err)
	}

	var out, errOut bytes.Buffer
	if code := RunRelay([]string{"rm", rs.URL}, &out, &errOut); code != 0 {
		t.Fatalf("relay rm last relay on running daemon: %d %s", code, errOut.String())
	}
	var status daemon.Status
	if err := daemon.Call(st, daemon.Request{Op: "status"}, &status); err != nil {
		t.Fatal(err)
	}
	if status.Relay != "" || len(status.Relays) != 0 {
		t.Fatalf("running daemon status after rm last relay: %+v, want empty relays", status)
	}
	saved, err := st.LoadConfig()
	if err != nil {
		t.Fatal(err)
	}
	if len(saved.RelayList()) != 0 || saved.Relay != "" {
		t.Fatalf("saved config after rm last relay: %+v, want empty relays", saved)
	}
	if !saved.RelaysOff {
		t.Fatalf("saved config after rm last relay on a running daemon: %+v, want relaysOff (P0 2026-12-09)", saved)
	}
}

// lockProbe is command output that, on every write, checks whether another holder could take the
// state lock right then.
type lockProbe struct {
	path         string
	writes, held int
}

func (p *lockProbe) Write(b []byte) (int, error) {
	p.writes++
	if unlock, err := state.TryLock(p.path); err != nil {
		p.held++
	} else {
		unlock()
	}
	return len(b), nil
}

// Regression #2934: an offline relay edit releases the state lock before it writes its result, so
// output nobody reads cannot hold up every other config writer.
func TestAnOfflineRelayEditReleasesTheStateLockBeforeItPrints(t *testing.T) {
	for _, args := range [][]string{
		{"add", "https://b.example"},
		{"add", "https://a.example"},
		{"rm", "https://x.example"},
	} {
		t.Run(strings.Join(args, " "), func(t *testing.T) {
			dir := t.TempDir()
			t.Setenv("GOAT2_PEN_HOME", dir)
			st, err := state.OpenDir(dir)
			if err != nil {
				t.Fatal(err)
			}
			c := state.Config{Name: "a"}
			c.SetRelays([]string{"https://a.example"})
			if err := st.SaveConfig(c); err != nil {
				t.Fatal(err)
			}
			out := &lockProbe{path: st.Path("state.lock")}
			RunRelay(args, out, out)
			if out.writes == 0 || out.held != 0 {
				t.Fatalf("%d of %d writes ran while the state lock was held", out.held, out.writes)
			}
		})
	}
}

func TestRelayServeCapFlagsReachTheRelay(t *testing.T) {
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { ln.Close() })
	c, err := parseServe([]string{"--plain", "--listen", ln.Addr().String(), "--max-per-ip", "1"}, &bytes.Buffer{})
	if err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	go serveOn(ctx, c, ln, nil, relayserver.Hooks{})
	dialUplink := func() int {
		id, _ := ident.Generate(nil)
		ws, res, err := websocket.Dial(ctx, "ws://"+ln.Addr().String()+"/v1/node/"+id.NodeID(), nil)
		if err != nil {
			if res == nil {
				t.Fatal(err)
			}
			return res.StatusCode
		}
		t.Cleanup(func() { ws.CloseNow() })
		return http.StatusSwitchingProtocols
	}
	if got := dialUplink(); got != http.StatusSwitchingProtocols {
		t.Fatalf("first socket got %d", got)
	}
	id, _ := ident.Generate(nil)
	if ws, _, err := websocket.Dial(ctx, "ws://"+ln.Addr().String()+"/v1/node/"+id.NodeID(), nil); err == nil {
		ws.CloseNow()
		t.Fatal("a second socket from 127.0.0.1 with --max-per-ip 1 was served")
	}
}

// A connection holds memory from accept on, while it sends its TLS handshake and headers, so the
// caps count it from there: a source whose connections have sent nothing yet still uses its share.
func TestConnectionsCountTowardTheCapsBeforeTheirRequestArrives(t *testing.T) {
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { ln.Close() })
	c, err := parseServe([]string{"--plain", "--listen", ln.Addr().String(), "--max-per-ip", "1"}, &bytes.Buffer{})
	if err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	go serveOn(ctx, c, ln, nil, relayserver.Hooks{})
	silent, err := net.Dial("tcp", ln.Addr().String())
	if err != nil {
		t.Fatal(err)
	}
	defer silent.Close()
	id, _ := ident.Generate(nil)
	ws, _, err := websocket.Dial(ctx, "ws://"+ln.Addr().String()+"/v1/node/"+id.NodeID(), nil)
	if err == nil {
		ws.CloseNow()
		t.Fatal("a second connection from 127.0.0.1 with --max-per-ip 1 was served while the first had sent nothing")
	}
}

func TestUpgradedSocketsOutliveTheHTTPServersReadTimeout(t *testing.T) {
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	c, err := parseServe([]string{"--plain", "--listen", ln.Addr().String()}, &bytes.Buffer{})
	if err != nil {
		t.Fatal(err)
	}
	c.readTimeout = 200 * time.Millisecond
	l := relayserver.DefaultLimits()
	l.PendingTimeout = 600 * time.Millisecond
	c.limits = &l
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	online := make(chan string, 1)
	go serveOn(ctx, c, ln, nil, relayserver.Hooks{OnUplink: func(id string) { online <- id }})
	url := "http://" + ln.Addr().String()
	id, _ := ident.Generate(nil)
	up := relay.NewUplink(url, id)
	go up.Run(ctx)
	<-online
	conn, err := relay.Dial(ctx, url, id.NodeID())
	if err != nil {
		t.Fatal(err)
	}
	// The node never answers, so the relay ends the session 4408 at 600 ms, past the 200 ms read
	// timeout; 4404 or 1006 would mean the uplink or the client died at the HTTP deadline.
	if _, err := conn.Recv(ctx); relay.CodeOf(err) != wire.CodeTimeout {
		t.Fatalf("pending session ended with %v, want 4408", err)
	}
}

func TestAutocertCacheIsAPrivateDirectory(t *testing.T) {
	loose := filepath.Join(t.TempDir(), "acme")
	if err := os.Mkdir(loose, 0o755); err != nil {
		t.Fatal(err)
	}
	if err := prepareCache(loose); err != nil {
		t.Fatal(err)
	}
	if private, err := state.OwnerOnly(loose); err != nil || !private {
		t.Fatalf("cache is not private to its owner: %v", err)
	}
	fresh := filepath.Join(t.TempDir(), "new", "acme")
	if err := prepareCache(fresh); err != nil {
		t.Fatal(err)
	}
	if private, err := state.OwnerOnly(fresh); err != nil || !private {
		t.Fatalf("new cache is not private to its owner: %v", err)
	}
	file := filepath.Join(t.TempDir(), "file")
	os.WriteFile(file, nil, 0o600)
	if err := prepareCache(file); err == nil {
		t.Fatal("a file was accepted as the cache directory")
	}
}

func TestRelayDownloadTakesOnlyAnHTTPSOriginOrALoopbackHTTPOne(t *testing.T) {
	t.Setenv("GOAT2_PEN_HOME", t.TempDir())
	for _, bad := range []string{
		"http://relay.example", "wss://relay.example", "https://relay.example/dl", "https://relay.example?x=1",
		"https://relay.example#top", "https://user@relay.example", "relay.example", "https://",
		// Invites print it into a curl | sh line, so a host must not carry shell syntax.
		"https://a;b", "https://a$(id)", "https://a&b", "https://a'b", "https://a%20b", "https://a`id`",
	} {
		var out, errOut bytes.Buffer
		if code := RunRelay([]string{"download", bad}, &out, &errOut); code == 0 {
			t.Errorf("goat2-pen relay download %s was accepted", bad)
		}
	}
	for url, want := range map[string]string{
		"https://relay.example/": "https://relay.example",
		"http://127.0.0.1:8787":  "http://127.0.0.1:8787",
	} {
		var out, errOut bytes.Buffer
		if code := RunRelay([]string{"download", url}, &out, &errOut); code != 0 {
			t.Fatalf("goat2-pen relay download %s: exit %d: %s", url, code, errOut.String())
		}
		out.Reset()
		RunRelay([]string{"download"}, &out, &errOut)
		if got := strings.TrimSpace(out.String()); got != want {
			t.Fatalf("after setting %s the download relay is %q, want %q", url, got, want)
		}
	}
}

// The node list is operator input: full node ids, comma-separated (the unit passes an empty one
// when none is set); anything else is refused, so a typo never silently tracks nothing.
func TestTrafficNodesTakeFullNodeIDsOnly(t *testing.T) {
	a, _ := ident.Generate(rand.Reader)
	b, _ := ident.Generate(rand.Reader)
	base := []string{"--plain", "--listen", "127.0.0.1:0"}
	c, err := parseServe(append(base, "--traffic-nodes="+a.NodeID()+", "+b.NodeID()), &bytes.Buffer{})
	if err != nil {
		t.Fatal(err)
	}
	if len(c.trafficNodes) != 2 || !c.trafficNodes[a.NodeID()] || !c.trafficNodes[b.NodeID()] {
		t.Fatalf("traffic nodes %v", c.trafficNodes)
	}
	if c, err := parseServe(append(base, "--traffic-nodes="), &bytes.Buffer{}); err != nil || len(c.trafficNodes) != 0 {
		t.Fatalf("an empty list: %v %v", c.trafficNodes, err)
	}
	for _, bad := range []string{a.NodeID()[:8], strings.ToUpper(a.NodeID()), a.NodeID() + ";" + b.NodeID()} {
		if _, err := parseServe(append(base, "--traffic-nodes="+bad), &bytes.Buffer{}); err == nil {
			t.Fatalf("accepted --traffic-nodes=%s", bad)
		}
	}
}

func TestRelayServeIssuerRoomIsolation(t *testing.T) {
	pub, priv, err := ed25519.GenerateKey(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	const roomA = "aaaaaaaaaaaaaaaaaaaaaaaaaa"
	const roomB = "bbbbbbbbbbbbbbbbbbbbbbbbbb"
	base := []string{"--plain", "--listen", "127.0.0.1:0", "--entitlement-key", "k=" + ident.B64.EncodeToString(pub), "--require-entitlement"}
	// Multi-tenant mode: --require-entitlement without --entitlement-room is permitted.
	mtCfg, err := parseServe(base, &bytes.Buffer{})
	if err != nil {
		t.Fatalf("multi-tenant --require-entitlement without --entitlement-room should parse: %v", err)
	}
	if !mtCfg.requireEntitlement || mtCfg.entitlementRoom != "" {
		t.Fatalf("unexpected multi-tenant config: require=%v room=%q", mtCfg.requireEntitlement, mtCfg.entitlementRoom)
	}
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { ln.Close() })
	c, err := parseServe(append(base, "--entitlement-room", roomA), &bytes.Buffer{})
	if err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	go serveOn(ctx, c, ln, nil, relayserver.Hooks{})
	id, err := ident.Generate(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	for _, tc := range []struct {
		room string
		want int
	}{{roomA, http.StatusSwitchingProtocols}, {roomB, http.StatusForbidden}} {
		tok, err := relayserver.SignEntitlement(priv, "k", relayserver.Entitlement{AccountID: "account", NodeID: id.NodeID(), Room: tc.room, RelayAllowed: true, ExpiresAt: time.Now().Add(time.Hour).Unix()})
		if err != nil {
			t.Fatal(err)
		}
		ws, resp, err := websocket.Dial(ctx, "ws://"+ln.Addr().String()+"/v1/node/"+id.NodeID(), &websocket.DialOptions{HTTPHeader: http.Header{"Authorization": []string{"Bearer " + tok}}})
		if ws != nil {
			ws.CloseNow()
		}
		if resp == nil || resp.StatusCode != tc.want {
			t.Fatalf("room %s: response=%v error=%v, want %d", tc.room, resp, err, tc.want)
		}
	}
}

func TestRelayServeEntitlementFlagsWireVerifierAndEnforceUplinks(t *testing.T) {
	pub1, priv1, err := ed25519.GenerateKey(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	pub2, _, err := ed25519.GenerateKey(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	pub1B64 := ident.B64.EncodeToString(pub1)
	pub2B64 := ident.B64.EncodeToString(pub2)
	const meshID = "mmmmmmmmmmmmmmmmmmmmmmmmmm"

	// --require-entitlement without any keys is refused.
	if _, err := parseServe([]string{"--plain", "--listen", "127.0.0.1:0", "--require-entitlement"}, &bytes.Buffer{}); err == nil {
		t.Fatal("--require-entitlement accepted without keys")
	}
	if _, err := parseServe([]string{"--plain", "--listen", "127.0.0.1:0", "--entitlement-room", "mesh"}, &bytes.Buffer{}); err == nil {
		t.Fatal("room without keys accepted")
	}
	if _, err := parseServe([]string{"--plain", "--listen", "127.0.0.1:0", "--entitlement-room", "invalid room", "--entitlement-key", "k=" + pub1B64}, &bytes.Buffer{}); err == nil {
		t.Fatal("invalid room accepted")
	}
	if _, err := parseServe([]string{"--plain", "--listen", "127.0.0.1:0", "--entitlement-room", "mesh_cli_01", "--entitlement-key", "k=" + pub1B64}, &bytes.Buffer{}); err == nil {
		t.Fatal("non-mesh room accepted in spec-enforcing mode")
	}
	// Malformed --entitlement-key is refused.
	if _, err := parseServe([]string{"--plain", "--listen", "127.0.0.1:0", "--entitlement-key", "bad"}, &bytes.Buffer{}); err == nil {
		t.Fatal("malformed --entitlement-key accepted")
	}

	// Keys file (JSON format) + repeatable --entitlement-key both parse cleanly.
	keysPath := filepath.Join(t.TempDir(), "keys.json")
	if err := os.WriteFile(keysPath, []byte(`{"keys":[{"kid":"k2","pub":"`+pub2B64+`"}]}`), 0o600); err != nil {
		t.Fatal(err)
	}
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { ln.Close() })
	c, err := parseServe([]string{
		"--plain", "--listen", ln.Addr().String(),
		"--entitlement-key", "k1=" + pub1B64,
		"--entitlement-keys-file", keysPath,
		"--entitlement-issuer", "https://auth.example",
		"--entitlement-room", meshID,
		"--require-entitlement",
	}, &bytes.Buffer{})
	if err != nil {
		t.Fatalf("parseServe with entitlement flags: %v", err)
	}
	if len(c.entitlementKeys) != 2 || !c.requireEntitlement {
		t.Fatalf("parsed keys=%d require=%v", len(c.entitlementKeys), c.requireEntitlement)
	}

	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	go serveOn(ctx, c, ln, nil, relayserver.Hooks{})

	id, _ := ident.Generate(rand.Reader)
	wsURL := "ws://" + ln.Addr().String() + "/v1/node/" + id.NodeID()

	// Missing token -> 403.
	if ws, resp, err := websocket.Dial(ctx, wsURL, nil); err == nil {
		ws.CloseNow()
		t.Fatal("unauthenticated uplink accepted despite --require-entitlement")
	} else if resp == nil || resp.StatusCode != http.StatusForbidden {
		t.Fatalf("unauthenticated uplink: err=%v resp=%v, want 403", err, resp)
	}

	// Valid signed entitlement -> 101 Switching Protocols.
	tok, err := relayserver.SignEntitlement(priv1, "k1", relayserver.Entitlement{
		AccountID:    "acct_cli_01",
		Room:         meshID,
		Tier:         "pro",
		RelayAllowed: true,
		NodeID:       id.NodeID(),
		ExpiresAt:    time.Now().Add(time.Hour).Unix(),
		Issuer:       "https://auth.example",
	})
	if err != nil {
		t.Fatal(err)
	}
	ws, _, err := websocket.Dial(ctx, wsURL, &websocket.DialOptions{
		HTTPHeader: http.Header{"Authorization": []string{"Bearer " + tok}},
	})
	if err != nil {
		t.Fatalf("authorized uplink failed: %v", err)
	}
	ws.CloseNow()
	for _, room := range []string{"", "wrong_mesh"} {
		bad, _ := relayserver.SignEntitlement(priv1, "k1", relayserver.Entitlement{AccountID: "acct_cli_01", NodeID: id.NodeID(), Room: room, RelayAllowed: true, ExpiresAt: time.Now().Add(time.Hour).Unix(), Issuer: "https://auth.example"})
		for _, path := range []string{"/v1/node/" + id.NodeID(), "/v1/account-room/acct_cli_01"} {
			w, resp, err := websocket.Dial(ctx, "ws://"+ln.Addr().String()+path, &websocket.DialOptions{HTTPHeader: http.Header{"Authorization": []string{"Bearer " + bad}}})
			if err == nil {
				w.CloseNow()
				t.Fatalf("room %q accepted on %s", room, path)
			}
			if resp == nil || resp.StatusCode != http.StatusForbidden {
				t.Fatalf("room %q on %s: %v", room, path, err)
			}
		}
	}
	account, _ := relayserver.SignEntitlement(priv1, "k1", relayserver.Entitlement{AccountID: "acct_cli_01", Room: meshID, RelayAllowed: true, ExpiresAt: time.Now().Add(time.Hour).Unix(), Issuer: "https://auth.example"})
	w, _, err := websocket.Dial(ctx, "ws://"+ln.Addr().String()+"/v1/account-room/acct_cli_01", &websocket.DialOptions{HTTPHeader: http.Header{"Authorization": []string{"Bearer " + account}}})
	if err != nil {
		t.Fatal(err)
	}
	w.CloseNow()
}

func TestRelayServeWiresV2TunnelAndPerNodeCapFlags(t *testing.T) {
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { ln.Close() })
	c, err := parseServe([]string{
		"--plain", "--listen", ln.Addr().String(),
		"--enable-v2-tunnel",
		"--max-active-per-node", "1",
		"--max-pending-per-node", "2",
	}, &bytes.Buffer{})
	if err != nil {
		t.Fatalf("parseServe: %v", err)
	}
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	online := make(chan string, 2)
	go serveOn(ctx, c, ln, nil, relayserver.Hooks{OnUplink: func(id string) { online <- id }})

	id, _ := ident.Generate(rand.Reader)
	up := relay.NewUplink("http://"+ln.Addr().String(), id)
	go up.Run(ctx)
	if got := <-online; got != id.NodeID() {
		t.Fatalf("online %s", got)
	}

	// --enable-v2-tunnel opens /v2/tunnel/<nodeId>.
	tun, _, err := websocket.Dial(ctx, "ws://"+ln.Addr().String()+"/v2/tunnel/"+id.NodeID(), nil)
	if err != nil {
		t.Fatalf("/v2/tunnel dial failed despite --enable-v2-tunnel: %v", err)
	}
	defer tun.CloseNow()

	// --max-pending-per-node 2: opening 3 pending streams evicts stream 1 with CLOSE 4429.
	for csid := uint32(1); csid <= 3; csid++ {
		if err := tun.Write(ctx, websocket.MessageBinary, wire.Frame{Type: wire.FrameOpen, SID: csid}.Encode()); err != nil {
			t.Fatalf("open %d: %v", csid, err)
		}
	}
	_, raw, err := tun.Read(ctx)
	if err != nil {
		t.Fatalf("read eviction close: %v", err)
	}
	f, err := wire.DecodeFrame(raw)
	if err != nil || f.Type != wire.FrameClose || f.SID != 1 || f.CloseCode() != wire.CodeCaps {
		t.Fatalf("got frame %+v (err=%v), want CLOSE sid=1 code=4429 from --max-pending-per-node=2", f, err)
	}

	// --max-active-per-node 1: up.Accept preserves OPEN order (sid 1 evicted, sid 2 & 3 pending).
	// Activate sid 2 and wait for tun to receive its DATA frame (proving activeCount == 1 on the
	// relay), then answering sid 3 must fail promotion with CLOSE 4429 on both tun and uplink.
	if _, err := up.Accept(ctx); err != nil { // sid 1 (evicted above)
		t.Fatal(err)
	}
	c2, err := up.Accept(ctx) // sid 2
	if err != nil {
		t.Fatal(err)
	}
	c3, err := up.Accept(ctx) // sid 3
	if err != nil {
		t.Fatal(err)
	}
	if err := c2.Send([]byte("hi")); err != nil {
		t.Fatalf("activate sid 2: %v", err)
	}
	readCtx, readCancel := context.WithTimeout(ctx, 5*time.Second)
	defer readCancel()
	_, raw, err = tun.Read(readCtx)
	if err != nil {
		t.Fatalf("read sid 2 activation data: %v", err)
	}
	if f, err := wire.DecodeFrame(raw); err != nil || f.Type != wire.FrameData || f.SID != 2 || string(f.Payload) != "hi" {
		t.Fatalf("got frame %+v (err=%v), want DATA sid=2 payload=hi", f, err)
	}
	// sid 2 is now confirmed active (activeCount == 1); answering sid 3 must close 4429.
	if err := c3.Send([]byte("overflow")); err != nil {
		t.Fatalf("send sid 3 answer: %v", err)
	}
	_, raw, err = tun.Read(readCtx)
	if err != nil {
		t.Fatalf("read sid 3 promotion rejection: %v", err)
	}
	if f, err := wire.DecodeFrame(raw); err != nil || f.Type != wire.FrameClose || f.SID != 3 || f.CloseCode() != wire.CodeCaps {
		t.Fatalf("got frame %+v (err=%v), want CLOSE sid=3 code=4429 from --max-active-per-node=1", f, err)
	}
	if _, err := c3.Recv(readCtx); relay.CodeOf(err) != wire.CodeCaps {
		t.Fatalf("uplink sid 3 recv err=%v (code=%d), want 4429", err, relay.CodeOf(err))
	}
}

func TestEntitlementModeExplicit(t *testing.T) {
	pub, _, err := ed25519.GenerateKey(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	base := []string{"--plain", "--listen", "127.0.0.1:0"}
	key := "k=" + ident.B64.EncodeToString(pub)
	id, err := ident.Generate(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	cases := []struct {
		name string
		args []string
		ok   bool
	}{
		{"keys_neither", []string{"--entitlement-key", key}, false},
		{"keys_both", []string{"--entitlement-key", key, "--require-entitlement", "--allow-anonymous-uplink"}, false},
		{"room_allow", []string{"--entitlement-key", key, "--entitlement-room", id.NodeID(), "--allow-anonymous-uplink"}, false},
		{"allow_without_keys", []string{"--allow-anonymous-uplink"}, false},
		{"keys_require", []string{"--entitlement-key", key, "--require-entitlement"}, true},
		{"keys_allow", []string{"--entitlement-key", key, "--allow-anonymous-uplink"}, true},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			_, err := parseServe(append(append([]string{}, base...), tc.args...), &bytes.Buffer{})
			if (err == nil) != tc.ok {
				t.Fatalf("parseServe error=%v, want success=%v", err, tc.ok)
			}
			if !tc.ok && err != nil && (!strings.Contains(err.Error(), "--require-entitlement") || !strings.Contains(err.Error(), "--allow-anonymous-uplink")) {
				t.Fatalf("mode error must name both flags: %v", err)
			}
		})
	}
}

func TestRelayServiceEntitlementMode(t *testing.T) {
	b, err := os.ReadFile("../../install/goat2-pen-relay.service")
	if err != nil {
		t.Fatal(err)
	}
	service := string(b)
	for _, want := range []string{"Environment=GOAT2_PEN_RELAY_ENTITLEMENT_MODE=--require-entitlement", "$GOAT2_PEN_RELAY_ENTITLEMENT_MODE", "--allow-anonymous-uplink", "--entitlement-keys-file"} {
		if !strings.Contains(service, want) {
			t.Errorf("service missing %q", want)
		}
	}
}

func TestRelayServeObserveMode(t *testing.T) {
	pub, _, err := ed25519.GenerateKey(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer ln.Close()
	c, err := parseServe([]string{"--plain", "--listen", ln.Addr().String(), "--entitlement-key", "k=" + ident.B64.EncodeToString(pub), "--allow-anonymous-uplink", "--admin-listen", "127.0.0.1:0", "--admin-token", "test-secret"}, &bytes.Buffer{})
	if err != nil {
		t.Fatal(err)
	}
	var log bytes.Buffer
	c.trafficLog = &log
	ready := make(chan string, 1)
	c.adminReady = func(addr string) { ready <- addr }
	ctx, cancel := context.WithCancel(context.Background())
	done := make(chan error, 1)
	go func() { done <- serveOn(ctx, c, ln, nil, relayserver.Hooks{}) }()
	defer func() { cancel(); <-done }()
	var admin string
	select {
	case admin = <-ready:
	case err := <-done:
		done <- err
		t.Fatalf("serve stopped: %v", err)
	case <-time.After(10 * time.Second):
		t.Fatal("admin did not start")
	}
	id, err := ident.Generate(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	ws, _, err := websocket.Dial(ctx, "ws://"+ln.Addr().String()+"/v1/node/"+id.NodeID(), nil)
	if err != nil {
		t.Fatalf("anonymous uplink: %v", err)
	}
	defer ws.CloseNow()
	deadline := time.Now().Add(10 * time.Second)
	for {
		req, _ := http.NewRequest("GET", "http://"+admin+"/entitlement/observe", nil)
		req.Header.Set("Authorization", "Bearer test-secret")
		resp, err := http.DefaultClient.Do(req)
		if err != nil {
			t.Fatal(err)
		}
		var counts map[string]uint64
		err = json.NewDecoder(resp.Body).Decode(&counts)
		resp.Body.Close()
		if err != nil || resp.StatusCode != 200 {
			t.Fatalf("observe status=%d err=%v", resp.StatusCode, err)
		}
		if counts["admittedUplinks"] == 1 {
			break
		}
		if time.Now().After(deadline) {
			t.Fatalf("observe counts=%v", counts)
		}
		time.Sleep(time.Millisecond) // discipline-allow: test-fixed-sleep poll interval inside a bounded deadline loop
	}
	cancel()
	if err := <-done; err != nil {
		t.Fatal(err)
	}
	done <- nil
	if !strings.Contains(log.String(), "entitlement mode observe") {
		t.Fatalf("missing mode log: %s", log.String())
	}
}
