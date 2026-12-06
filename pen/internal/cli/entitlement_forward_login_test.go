package cli

import (
	"bytes"
	"context"
	"crypto/ed25519"
	"crypto/rand"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"os"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/daemon"
	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/login"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/relayserver"
	"github.com/goat-si/goat/apps/pen/internal/state"
)

func TestLoginRunRelayContextAttachesEntitlementAndFallsBackToStore(t *testing.T) {
	st := tmpStore(t)
	if err := os.WriteFile(st.Path("entitlement.token"), []byte("stored-jwt-1\n"), 0o600); err != nil {
		t.Fatal(err)
	}

	// Token from login.Token takes precedence when present.
	lr := &loginRun{st: st, tok: &login.Token{Entitlement: "fresh-login-jwt"}}
	if got := relay.EntitlementOf(lr.relayContext(context.Background())); got != "fresh-login-jwt" {
		t.Fatalf("relayContext with tok.Entitlement = %q, want %q", got, "fresh-login-jwt")
	}

	// Falls back to persisted entitlement.token when tok.Entitlement is empty.
	lr2 := &loginRun{st: st, tok: &login.Token{}}
	if got := relay.EntitlementOf(lr2.relayContext(context.Background())); got != "stored-jwt-1" {
		t.Fatalf("relayContext fallback = %q, want %q", got, "stored-jwt-1")
	}
}

func TestForwardAttachesClientEntitlementBearerHeader(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
	defer cancel()

	pub, priv, err := ed25519.GenerateKey(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}

	rs := relayserver.New(relayserver.Limits{})
	var mu sync.Mutex
	var clientAuths []string
	httpSrv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if strings.HasPrefix(r.URL.Path, "/v1/client/") || strings.HasPrefix(r.URL.Path, "/v2/tunnel/") {
			mu.Lock()
			clientAuths = append(clientAuths, r.Header.Get("Authorization"))
			mu.Unlock()
		}
		rs.ServeHTTP(w, r)
	}))
	defer httpSrv.Close()

	// Target TCP echo server on the host node.
	echoLn, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer echoLn.Close()
	echoPort := echoLn.Addr().(*net.TCPAddr).Port
	go func() {
		for {
			c, err := echoLn.Accept()
			if err != nil {
				return
			}
			go func(conn net.Conn) {
				defer conn.Close()
				_, _ = io.Copy(conn, conn)
			}(c)
		}
	}()

	hostSt := tmpStore(t)
	clientSt := tmpStore(t)
	hostID, _, err := hostSt.EnsureIdentity()
	if err != nil {
		t.Fatal(err)
	}
	clientID, _, err := clientSt.EnsureIdentity()
	if err != nil {
		t.Fatal(err)
	}

	ms, err := mesh.Found(hostSt, hostID, "srv", 1)
	if err != nil {
		t.Fatal(err)
	}
	meshID := ms.View().MeshID
	if err := hostSt.SaveConfig(state.Config{Relay: httpSrv.URL, Name: "srv"}); err != nil {
		t.Fatal(err)
	}
	if err := clientSt.SaveConfig(state.Config{Relay: httpSrv.URL, Name: "cli"}); err != nil {
		t.Fatal(err)
	}

	rs.Entitlements = &relayserver.EntitlementVerifier{
		Keys:         map[string]ed25519.PublicKey{"k1": pub},
		Issuer:       "https://auth.trygoat.ai",
		ExpectedRoom: meshID,
	}
	rs.RequireEntitlement = true

	signTok := func(id *ident.Identity) string {
		tok, err := relayserver.SignEntitlement(priv, "k1", relayserver.Entitlement{
			AccountID:    "acct_fwd_1",
			Room:         meshID,
			Tier:         "free",
			RelayAllowed: true,
			NodeID:       id.NodeID(),
			ExpiresAt:    time.Now().Add(time.Hour).Unix(),
			Issuer:       "https://auth.trygoat.ai",
		})
		if err != nil {
			t.Fatal(err)
		}
		return tok
	}

	ready := make(chan struct{})
	d, err := daemon.New(daemon.Options{
		Store:              hostSt,
		HostKeyGlob:        "none",
		KnownHosts:         "none",
		ZeroRelayAnonymous: true,
		Ready:              func() { close(ready) },
		Logf:               t.Logf,
	})
	if err != nil {
		t.Fatal(err)
	}
	done := make(chan error, 1)
	go func() { done <- d.Run(ctx) }()
	<-ready
	t.Cleanup(func() { d.Stop(); <-done })
	d.SetEntitlementToken(signTok(hostID))

	deadline := time.Now().Add(5 * time.Second)
	for !rs.Online(hostID.NodeID()) && time.Now().Before(deadline) {
		time.Sleep(20 * time.Millisecond)
	}
	if !rs.Online(hostID.NodeID()) {
		t.Fatal("host uplink did not come online")
	}

	// Join client into the mesh through the running host daemon.
	var inv struct{ Token string }
	if err := daemon.Call(hostSt, daemon.Request{Op: "invite", TTLMs: 60000}, &inv); err != nil {
		t.Fatalf("host invite: %v", err)
	}
	tok, err := mesh.ParseToken(inv.Token)
	if err != nil {
		t.Fatal(err)
	}
	clientTok := signTok(clientID)
	s, err := daemon.Join(relay.WithEntitlement(ctx, clientTok), clientSt, clientID, tok, "cli")
	if err != nil {
		t.Fatalf("client join: %v", err)
	}
	if err := s.Save(); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(clientSt.Path("entitlement.token"), []byte(clientTok), 0o600); err != nil {
		t.Fatal(err)
	}

	// Clear captured headers from join so we strictly observe runForward's own dial.
	mu.Lock()
	clientAuths = nil
	mu.Unlock()

	p, err := loadPeer(clientSt)
	if err != nil {
		t.Fatal(err)
	}
	m, err := Resolve(p.view.SortedMembers(), "srv")
	if err != nil {
		t.Fatal(err)
	}
	fwdLn, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}

	fwdCtx, fwdCancel := context.WithCancel(ctx)
	defer fwdCancel()
	var stdout, stderr bytes.Buffer
	exitCh := make(chan int, 1)
	go func() {
		exitCh <- runForward(fwdCtx, fwdLn, clientSt, p, m, echoPort, &stdout, &stderr, nil)
	}()

	conn, err := net.DialTimeout("tcp", fwdLn.Addr().String(), 5*time.Second)
	if err != nil {
		t.Fatalf("dial forward listener: %v (stderr=%s)", err, stderr.String())
	}
	defer conn.Close()
	_ = conn.SetDeadline(time.Now().Add(5 * time.Second))
	const msg = "hello-over-authenticated-relay"
	if _, err := conn.Write([]byte(msg)); err != nil {
		t.Fatalf("write through forward: %v", err)
	}
	buf := make([]byte, len(msg))
	if _, err := io.ReadFull(conn, buf); err != nil {
		t.Fatalf("read echoed bytes through forward: %v (stderr=%s)", err, stderr.String())
	}
	if string(buf) != msg {
		t.Fatalf("echo = %q, want %q", string(buf), msg)
	}
	fwdCancel()
	<-exitCh

	mu.Lock()
	gotAuths := append([]string(nil), clientAuths...)
	mu.Unlock()
	if len(gotAuths) == 0 {
		t.Fatal("no relay client/tunnel dials captured for forward")
	}
	wantHeader := "Bearer " + clientTok
	for i, got := range gotAuths {
		if got != wantHeader {
			t.Fatalf("forward dial %d Authorization = %q, want %q", i, got, wantHeader)
		}
	}
}
