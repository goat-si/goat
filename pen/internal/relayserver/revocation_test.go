package relayserver_test

import (
	"bufio"
	"bytes"
	"context"
	"crypto/ed25519"
	"crypto/hmac"
	"crypto/sha256"
	"encoding/base64"
	"encoding/json"
	"errors"
	"io"
	"net/http"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/coder/websocket"
	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/relayserver"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

type testClock struct {
	mu sync.Mutex
	t  time.Time
}

func newTestClock(t time.Time) *testClock { return &testClock{t: t.UTC()} }
func (c *testClock) Now() time.Time {
	c.mu.Lock()
	defer c.mu.Unlock()
	return c.t
}
func (c *testClock) Advance(d time.Duration) {
	c.mu.Lock()
	c.t = c.t.Add(d)
	c.mu.Unlock()
}

func dialWithHeader(t *testing.T, url string, hdr http.Header) (*peer, *http.Response, error) {
	t.Helper()
	ws, res, err := websocket.Dial(context.Background(), url, &websocket.DialOptions{
		CompressionMode: websocket.CompressionDisabled,
		HTTPHeader:      hdr,
	})
	if err != nil {
		return nil, res, err
	}
	ws.SetReadLimit(4 << 20)
	p := &peer{ws: ws, msgs: make(chan []byte, 256), texts: make(chan string, 64), closed: make(chan int, 1)}
	t.Cleanup(func() { ws.CloseNow() })
	return p, res, nil
}

func authHeader(token string) http.Header {
	return http.Header{relayserver.RevocationAuthorizationHeader: {"Bearer " + token}}
}

func nodeWithJWT(t *testing.T, rs *relaytest.Server, id *ident.Identity, jwt string) *fakeNode {
	t.Helper()
	u, err := wire.WebSocketURL(rs.URL, "/v1/node/"+id.NodeID())
	if err != nil {
		t.Fatal(err)
	}
	var hdr http.Header
	if jwt != "" {
		hdr = authHeader(jwt)
	}
	p, res, err := dialWithHeader(t, u, hdr)
	if err != nil {
		status := 0
		if res != nil {
			status = res.StatusCode
		}
		t.Fatalf("node dial failed (status=%d): %v", status, err)
	}
	_, challenge, err := p.ws.Read(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	p.received.Store(uint64(len(challenge)))
	origin, _ := wire.RelayOrigin(rs.URL)
	sig := ed25519.Sign(id.SignPriv, wire.ChallengeMessage(origin, id.NodeID(), challenge))
	ans := append(append([]byte(nil), id.SignPub...), sig...)
	p.send(ans)
	go p.run(true)
	if err := rs.WaitOnline(context.Background(), id.NodeID()); err != nil {
		t.Fatal(err)
	}
	return &fakeNode{peer: p, id: id, nodeID: id.NodeID()}
}

func clientWithJWT(t *testing.T, rs *relaytest.Server, nodeID, jwt string) *peer {
	t.Helper()
	u, err := wire.WebSocketURL(rs.URL, "/v1/client/"+nodeID)
	if err != nil {
		t.Fatal(err)
	}
	var hdr http.Header
	if jwt != "" {
		hdr = authHeader(jwt)
	}
	p, res, err := dialWithHeader(t, u, hdr)
	if err != nil {
		status := 0
		if res != nil {
			status = res.StatusCode
		}
		t.Fatalf("client dial failed (status=%d): %v", status, err)
	}
	go p.run(true)
	return p
}

func waitCloseCode(t *testing.T, ch <-chan int, want int) {
	t.Helper()
	select {
	case got := <-ch:
		if got != want {
			t.Fatalf("closed with code %d, want %d", got, want)
		}
	case <-time.After(5 * time.Second):
		t.Fatalf("timed out waiting for close code %d", want)
	}
}

func TestRevocationStoreMatchesTTLEvictionAndSubjectIAT(t *testing.T) {
	base := time.Date(2026, 12, 1, 12, 0, 0, 0, time.UTC)
	st := relayserver.NewRevocationStore(3, time.Hour)

	if _, err := st.Record(relayserver.RevocationEvent{}, base); err != relayserver.ErrEmptyRevocationTarget {
		t.Fatalf("empty target err = %v, want ErrEmptyRevocationTarget", err)
	}
	if _, err := st.Record(relayserver.RevocationEvent{JTI: "past", ExpiresAt: base}, base); err != relayserver.ErrRevocationExpired {
		t.Fatalf("expired event err = %v, want ErrRevocationExpired", err)
	}

	// TTL clamping to MaxRevocationTTL and reason sanitization.
	ev, err := st.Record(relayserver.RevocationEvent{
		JTI:       "jti-1",
		Reason:    "stolen\r\ndevice\x00" + strings.Repeat("x", 200),
		ExpiresAt: base.Add(30 * 24 * time.Hour),
	}, base)
	if err != nil {
		t.Fatal(err)
	}
	if wantExp := base.Add(relayserver.MaxRevocationTTL); !ev.ExpiresAt.Equal(wantExp) {
		t.Fatalf("clamped ExpiresAt = %v, want %v", ev.ExpiresAt, wantExp)
	}
	if strings.ContainsAny(ev.Reason, "\r\n\x00") || len(ev.Reason) > relayserver.MaxRevocationReasonLen {
		t.Fatalf("unsanitized reason %q (len=%d)", ev.Reason, len(ev.Reason))
	}
	if !st.IsRevoked("jti-1", "", "", base) {
		t.Fatal("jti-1 should be revoked")
	}

	// Future RevokedAt is capped at now (P3-1).
	futureEv, err := st.Record(relayserver.RevocationEvent{
		Subject:   "sub-1",
		RevokedAt: base.Add(2 * time.Hour),
		ExpiresAt: base.Add(10 * time.Minute),
	}, base)
	if err != nil {
		t.Fatal(err)
	}
	if !futureEv.RevokedAt.Equal(base) {
		t.Fatalf("future RevokedAt = %v, want capped at %v", futureEv.RevokedAt, base)
	}
	if !st.IsRevoked("", "sub-1", "", base) {
		t.Fatal("sub-1 with unknown iat must fail closed")
	}
	if !st.IsRevokedAt("", "sub-1", "", base.Add(-time.Minute), base) {
		t.Fatal("token issued before RevokedAt must be revoked")
	}
	if !st.IsRevokedAt("", "sub-1", "", base, base) {
		t.Fatal("token issued at RevokedAt must be revoked")
	}
	if st.IsRevokedAt("", "sub-1", "", base.Add(time.Second), base) {
		t.Fatal("token issued strictly after RevokedAt must be allowed")
	}

	// Node revocation with shorter TTL.
	if _, err := st.Record(relayserver.RevocationEvent{
		NodeID:    "node-a",
		ExpiresAt: base.Add(5 * time.Minute),
	}, base); err != nil {
		t.Fatal(err)
	}
	if !st.IsRevoked("", "", "node-a", base) {
		t.Fatal("node-a should be revoked")
	}

	// Store is now at capacity (3 live entries: jti-1 @ +7d, sub-1 @ +10m, node-a @ +5m).
	// Inserting a 4th new entry MUST fail closed with ErrRevocationStoreFull and NEVER evict unexpired entries.
	if _, err := st.Record(relayserver.RevocationEvent{
		JTI:       "jti-2",
		ExpiresAt: base.Add(20 * time.Minute),
	}, base); !errors.Is(err, relayserver.ErrRevocationStoreFull) {
		t.Fatalf("full store err = %v, want ErrRevocationStoreFull", err)
	}
	if st.Len() != 3 {
		t.Fatalf("Len() = %d, want 3 (strictly bounded)", st.Len())
	}
	if st.Evicted() != 0 {
		t.Fatalf("Evicted() = %d, want 0 (never evict unexpired revocations)", st.Evicted())
	}
	if st.RejectedFull() != 1 {
		t.Fatalf("RejectedFull() = %d, want 1", st.RejectedFull())
	}
	if !st.IsRevoked("", "", "node-a", base) || !st.IsRevoked("jti-1", "", "", base) || !st.IsRevoked("", "sub-1", "", base) {
		t.Fatal("all 3 unexpired entries must remain revoked when store is full")
	}

	// Updating an existing key in-place is still permitted at capacity.
	if _, err := st.Record(relayserver.RevocationEvent{
		JTI:       "jti-1",
		Reason:    "refreshed",
		ExpiresAt: base.Add(30 * 24 * time.Hour),
	}, base); err != nil {
		t.Fatalf("in-place update at capacity failed: %v", err)
	}

	// Once node-a expires (+5m), inserting jti-2 prunes node-a and succeeds.
	after5m := base.Add(5 * time.Minute)
	if _, err := st.Record(relayserver.RevocationEvent{
		JTI:       "jti-2",
		ExpiresAt: base.Add(20 * time.Minute),
	}, after5m); err != nil {
		t.Fatalf("insert after expiry failed: %v", err)
	}
	if st.IsRevoked("", "", "node-a", after5m) {
		t.Fatal("node-a should be expired at +5m")
	}

	// Advance past sub-1 expiration (+10m): lookup prunes it and returns false.
	after10m := base.Add(10 * time.Minute)
	if st.IsRevoked("", "sub-1", "", after10m) {
		t.Fatal("sub-1 should be expired at +10m")
	}
	if !st.IsRevoked("jti-2", "", "", after10m) {
		t.Fatal("jti-2 should still be active at +10m")
	}
	if pruned := st.Prune(base.Add(30 * time.Minute)); pruned != 1 {
		t.Fatalf("Prune(+30m) = %d, want 1 (jti-2)", pruned)
	}
	if st.Len() != 1 {
		t.Fatalf("Len() after prune = %d, want 1 (jti-1)", st.Len())
	}
}

func TestRevocationStoreConcurrentRace(t *testing.T) {
	base := time.Date(2026, 12, 1, 12, 0, 0, 0, time.UTC)
	st := relayserver.NewRevocationStore(64, time.Hour)
	var wg sync.WaitGroup
	for g := range 8 {
		wg.Add(1)
		go func(id int) {
			defer wg.Done()
			for i := range 200 {
				now := base.Add(time.Duration(i) * time.Second)
				jti := "jti-" + string(rune('a'+id)) + "-" + string(rune('0'+(i%10)))
				_, _ = st.Record(relayserver.RevocationEvent{
					JTI:       jti,
					ExpiresAt: now.Add(30 * time.Second),
				}, now)
				_ = st.IsRevoked(jti, "sub-x", "", now)
				if i%25 == 0 {
					_ = st.Prune(now)
				}
				if got := st.Len(); got > 64 {
					t.Errorf("store exceeded cap: %d > 64", got)
				}
			}
		}(g)
	}
	wg.Wait()
}

func TestInstantJWTRevocationKicksActiveSocketsAndRejectsReconnect(t *testing.T) {
	secret := []byte("super-secret-test-signing-key-32b")
	clk := newTestClock(time.Date(2026, 12, 1, 12, 0, 0, 0, time.UTC))

	rs := relaytest.NewWithLimits(relayserver.DefaultLimits())
	rs.Relay.Now = clk.Now
	rs.Relay.JWTVerifier = relayserver.NewHMACJWTVerifier(secret)
	rs.Relay.JWTRequired = true
	rs.Relay.RevocationAdminToken = "admin-secret-token"
	rs.Start()
	t.Cleanup(rs.Close)

	now := clk.Now()
	nodeIDObj, _ := ident.Generate(nil)
	nodeID := nodeIDObj.NodeID()

	// Invalid / missing JWT fails closed with HTTP 401.
	uClient, _ := wire.WebSocketURL(rs.URL, "/v1/client/"+nodeID)
	if _, res, err := dialWithHeader(t, uClient, nil); err == nil || res == nil || res.StatusCode != http.StatusUnauthorized {
		t.Fatalf("missing JWT: err=%v res=%v, want 401", err, res)
	}
	badTok, _ := relayserver.SignHMACJWT([]byte("wrong-key"), relayserver.JWTClaims{JTI: "bad", ExpiresAt: now.Add(time.Hour)})
	if _, res, err := dialWithHeader(t, uClient, authHeader(badTok)); err == nil || res == nil || res.StatusCode != http.StatusUnauthorized {
		t.Fatalf("bad signature JWT: err=%v res=%v, want 401", err, res)
	}

	// Connect uplink + two clients (one to revoke by JTI, one unrelated).
	uplinkTok, err := relayserver.SignHMACJWT(secret, relayserver.JWTClaims{
		JTI: "jti-uplink", Subject: "sub-node", IssuedAt: now, ExpiresAt: now.Add(time.Hour), NodeID: nodeID,
	})
	if err != nil {
		t.Fatal(err)
	}
	up := nodeWithJWT(t, rs, nodeIDObj, uplinkTok)

	tokTarget, _ := relayserver.SignHMACJWT(secret, relayserver.JWTClaims{
		JTI: "jti-client-1", Subject: "sub-alice", IssuedAt: now, ExpiresAt: now.Add(time.Hour),
	})
	tokKeep, _ := relayserver.SignHMACJWT(secret, relayserver.JWTClaims{
		JTI: "jti-client-2", Subject: "sub-bob", IssuedAt: now, ExpiresAt: now.Add(time.Hour),
	})

	cTarget := clientWithJWT(t, rs, nodeID, tokTarget)
	sidTarget := up.expect(t, wire.FrameOpen, 0).SID
	up.frameOut(wire.FrameData, sidTarget, []byte("hello-target"))
	if got := string(<-cTarget.msgs); got != "hello-target" {
		t.Fatalf("got %q", got)
	}

	cKeep := clientWithJWT(t, rs, nodeID, tokKeep)
	sidKeep := up.expect(t, wire.FrameOpen, 0).SID
	up.frameOut(wire.FrameData, sidKeep, []byte("hello-keep"))
	if got := string(<-cKeep.msgs); got != "hello-keep" {
		t.Fatalf("got %q", got)
	}

	// Instant revocation of jti-client-1 via RevokeJWT kicks only cTarget with CodeRevoked (4401).
	if kicked := rs.Relay.RevokeJWT(relayserver.RevocationEvent{JTI: "jti-client-1", Reason: "logout"}); kicked != 1 {
		t.Fatalf("RevokeJWT kicked %d, want 1", kicked)
	}
	waitCloseCode(t, cTarget.closed, int(relayserver.CodeRevoked))
	if code := up.closeOf(t, sidTarget); code != relayserver.CodeRevoked {
		t.Fatalf("uplink CLOSE code = %d, want %d", code, relayserver.CodeRevoked)
	}

	// Unrelated client stays alive and keeps exchanging data.
	cKeep.send([]byte("still-alive"))
	if f := up.expect(t, wire.FrameData, sidKeep); string(f.Payload) != "still-alive" {
		t.Fatalf("cKeep payload = %q, want still-alive", f.Payload)
	}

	// Reconnecting with revoked JWT fails immediately with HTTP 401.
	if _, res, err := dialWithHeader(t, uClient, authHeader(tokTarget)); err == nil || res == nil || res.StatusCode != http.StatusUnauthorized {
		t.Fatalf("revoked JWT reconnect: err=%v res=%v, want 401", err, res)
	}

	// Subject-wide revocation via POST /revocations/push kicks cKeep (sub-bob, iat <= RevokedAt).
	pushBody, _ := json.Marshal(relayserver.RevocationEvent{Subject: "sub-bob", Reason: "compromised"})
	req, _ := http.NewRequest(http.MethodPost, rs.URL+"/revocations/push", bytes.NewReader(pushBody))
	req.Header.Set("Authorization", "Bearer admin-secret-token")
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	defer resp.Body.Close()
	if resp.StatusCode != http.StatusOK {
		t.Fatalf("POST /revocations/push status = %d, want 200", resp.StatusCode)
	}
	var pushReply struct {
		OK     bool `json:"ok"`
		Kicked int  `json:"kicked"`
	}
	if err := json.NewDecoder(resp.Body).Decode(&pushReply); err != nil {
		t.Fatal(err)
	}
	if !pushReply.OK || pushReply.Kicked != 1 {
		t.Fatalf("push reply = %+v, want ok=true kicked=1", pushReply)
	}
	waitCloseCode(t, cKeep.closed, int(relayserver.CodeRevoked))
	if code := up.closeOf(t, sidKeep); code != relayserver.CodeRevoked {
		t.Fatalf("uplink CLOSE code for cKeep = %d, want %d", code, relayserver.CodeRevoked)
	}

	// A newer token for sub-bob with iat strictly after RevokedAt is allowed!
	tokBobNew, _ := relayserver.SignHMACJWT(secret, relayserver.JWTClaims{
		JTI:       "jti-bob-new",
		Subject:   "sub-bob",
		IssuedAt:  now.Add(2 * time.Second),
		ExpiresAt: now.Add(time.Hour),
	})
	cBobNew := clientWithJWT(t, rs, nodeID, tokBobNew)
	sidBobNew := up.expect(t, wire.FrameOpen, 0).SID
	up.frameOut(wire.FrameData, sidBobNew, []byte("welcome-back"))
	if got := string(<-cBobNew.msgs); got != "welcome-back" {
		t.Fatalf("got %q", got)
	}

	// Revoking by NodeID kicks BOTH remaining client and uplink with CodeRevoked (clients first!).
	if kicked := rs.Relay.RevokeJWT(relayserver.RevocationEvent{NodeID: nodeID, Reason: "node-revoked"}); kicked != 2 {
		t.Fatalf("node revocation kicked %d, want 2 (client + uplink)", kicked)
	}
	waitCloseCode(t, cBobNew.closed, int(relayserver.CodeRevoked))
	waitCloseCode(t, up.closed, int(relayserver.CodeRevoked))
}

func TestRevocationEndpointsAuthAndStreamBroadcast(t *testing.T) {
	pub, priv, err := ed25519.GenerateKey(nil)
	if err != nil {
		t.Fatal(err)
	}
	// Unconfigured admin token returns 404.
	rsNoAdmin := defaults(t)
	res, err := http.Post(rsNoAdmin.URL+"/revocations/push", "application/json", strings.NewReader(`{"jti":"x"}`))
	if err != nil {
		t.Fatal(err)
	}
	res.Body.Close()
	if res.StatusCode != http.StatusNotFound {
		t.Fatalf("unconfigured /revocations/push = %d, want 404", res.StatusCode)
	}
	res, err = http.Get(rsNoAdmin.URL + "/revocations/stream")
	if err != nil {
		t.Fatal(err)
	}
	res.Body.Close()
	if res.StatusCode != http.StatusNotFound {
		t.Fatalf("unconfigured /revocations/stream = %d, want 404", res.StatusCode)
	}

	// Configured separate admin token and stream token + Ed25519 JWT verifier.
	rs := relaytest.NewWithLimits(relayserver.DefaultLimits())
	rs.Relay.JWTVerifier = relayserver.NewEd25519JWTVerifier(pub)
	rs.Relay.RevocationAdminToken = "top-secret-admin-key"
	rs.Relay.RevocationStreamToken = "read-only-stream-key"
	rs.Start()
	t.Cleanup(rs.Close)

	// Missing auth -> 401; wrong token or admin token on stream -> 403.
	for _, tc := range []struct {
		hdr  string
		want int
	}{
		{"", http.StatusUnauthorized},
		{"Basic abc", http.StatusUnauthorized},
		{"Bearer wrong-token", http.StatusForbidden},
		{"Bearer top-secret-admin-key", http.StatusForbidden},
	} {
		req, _ := http.NewRequest(http.MethodGet, rs.URL+"/revocations/stream", nil)
		if tc.hdr != "" {
			req.Header.Set("Authorization", tc.hdr)
		}
		resp, err := http.DefaultClient.Do(req)
		if err != nil {
			t.Fatal(err)
		}
		resp.Body.Close()
		if resp.StatusCode != tc.want {
			t.Fatalf("auth %q -> %d, want %d", tc.hdr, resp.StatusCode, tc.want)
		}
	}

	// Connect NDJSON stream subscriber and SSE stream subscriber using RevocationStreamToken.
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()

	ndReq, _ := http.NewRequestWithContext(ctx, http.MethodGet, rs.URL+"/revocations/stream", nil)
	ndReq.Header.Set("Authorization", "Bearer read-only-stream-key")
	ndResp, err := http.DefaultClient.Do(ndReq)
	if err != nil {
		t.Fatal(err)
	}
	defer ndResp.Body.Close()
	if ndResp.StatusCode != http.StatusOK {
		t.Fatalf("ndjson stream status = %d", ndResp.StatusCode)
	}

	sseReq, _ := http.NewRequestWithContext(ctx, http.MethodGet, rs.URL+"/revocations/stream", nil)
	sseReq.Header.Set("Authorization", "Bearer read-only-stream-key")
	sseReq.Header.Set("Accept", "text/event-stream")
	sseResp, err := http.DefaultClient.Do(sseReq)
	if err != nil {
		t.Fatal(err)
	}
	defer sseResp.Body.Close()
	if sseResp.StatusCode != http.StatusOK {
		t.Fatalf("sse stream status = %d", sseResp.StatusCode)
	}

	// Also attach a slow in-process subscriber (buffer 1, never drained) to verify it NEVER delays kicks or fast subscribers.
	_, resyncCh, unsubSlow := rs.Relay.SubscribeRevocationsWithResync(1)
	defer unsubSlow()

	// Connect an active Ed25519-authenticated client.
	nodeIDObj, _ := ident.Generate(nil)
	up := nodeWithJWT(t, rs, nodeIDObj, "")
	tok, err := relayserver.SignEd25519JWT(priv, relayserver.JWTClaims{
		JTI: "jti-ed25519-1", Subject: "sub-ed", IssuedAt: time.Now().UTC(), ExpiresAt: time.Now().UTC().Add(time.Hour),
	})
	if err != nil {
		t.Fatal(err)
	}
	c := clientWithJWT(t, rs, up.nodeID, tok)
	up.expect(t, wire.FrameOpen, 0)

	// Push 2 revocations: slow subscriber fills after 1 and signals resync; active socket is kicked immediately.
	rs.Relay.RevokeJWT(relayserver.RevocationEvent{JTI: "jti-fill-1"})
	rs.Relay.RevokeJWT(relayserver.RevocationEvent{JTI: "jti-ed25519-1", Reason: "instant-kick"})
	waitCloseCode(t, c.closed, int(relayserver.CodeRevoked))

	select {
	case <-resyncCh:
	case <-time.After(2 * time.Second):
		t.Fatal("slow subscriber did not receive resync signal")
	}

	// Read NDJSON lines from stream: initial synced marker followed by the 2 revocation events.
	ndScan := bufio.NewScanner(ndResp.Body)
	if !ndScan.Scan() {
		t.Fatalf("ndjson missing synced marker: %v", ndScan.Err())
	}
	var syncedFrame struct {
		Type          string `json:"type"`
		LatestEventID uint64 `json:"latestEventId"`
	}
	if err := json.Unmarshal(ndScan.Bytes(), &syncedFrame); err != nil || syncedFrame.Type != "synced" {
		t.Fatalf("first ndjson frame = %q err=%v, want type=synced", ndScan.Text(), err)
	}
	var gotND []string
	for range 2 {
		if !ndScan.Scan() {
			t.Fatalf("ndjson scan ended early: %v", ndScan.Err())
		}
		var ev relayserver.RevocationEvent
		if err := json.Unmarshal(ndScan.Bytes(), &ev); err != nil {
			t.Fatalf("ndjson unmarshal: %v", err)
		}
		if ev.EventID == 0 {
			t.Fatalf("expected non-zero EventID on %+v", ev)
		}
		gotND = append(gotND, ev.JTI)
	}
	if gotND[0] != "jti-fill-1" || gotND[1] != "jti-ed25519-1" {
		t.Fatalf("ndjson events = %v", gotND)
	}

	// Read SSE data lines from stream: initial synced marker followed by the 2 revocation events.
	sseReader := bufio.NewReader(sseResp.Body)
	gotSSESynced := false
	var gotSSE []string
	for len(gotSSE) < 2 {
		line, err := sseReader.ReadString('\n')
		if err != nil && err != io.EOF {
			t.Fatal(err)
		}
		if data, ok := strings.CutPrefix(strings.TrimSpace(line), "data: "); ok {
			var probe struct {
				Type string `json:"type"`
			}
			_ = json.Unmarshal([]byte(data), &probe)
			if probe.Type == "synced" {
				gotSSESynced = true
				continue
			}
			var ev relayserver.RevocationEvent
			if err := json.Unmarshal([]byte(data), &ev); err != nil {
				t.Fatalf("sse unmarshal %q: %v", data, err)
			}
			gotSSE = append(gotSSE, ev.JTI)
		}
	}
	if !gotSSESynced {
		t.Fatal("SSE stream did not emit initial synced marker")
	}
	if gotSSE[0] != "jti-fill-1" || gotSSE[1] != "jti-ed25519-1" {
		t.Fatalf("sse events = %v", gotSSE)
	}
}

func TestRevocationSubscriberUnsubscribeClean(t *testing.T) {
	rs := defaults(t)
	ch, unsub := rs.Relay.SubscribeRevocations(4)
	rs.Relay.RevokeJWT(relayserver.RevocationEvent{JTI: "jti-before"})
	select {
	case ev := <-ch:
		if ev.JTI != "jti-before" {
			t.Fatalf("got %q, want jti-before", ev.JTI)
		}
	case <-time.After(2 * time.Second):
		t.Fatal("did not receive event")
	}
	unsub()
	unsub() // idempotent
	var count atomic.Int64
	rs.Relay.RevokeJWT(relayserver.RevocationEvent{JTI: "jti-after"})
	select {
	case <-ch:
		count.Add(1)
	default:
	}
	if count.Load() != 0 {
		t.Fatal("received event after unsubscribe")
	}
}

func makeRawHMACJWT(secret []byte, hdr map[string]any, payload map[string]any) string {
	hb, _ := json.Marshal(hdr)
	pb, _ := json.Marshal(payload)
	enc := base64.RawURLEncoding
	input := enc.EncodeToString(hb) + "." + enc.EncodeToString(pb)
	mac := hmac.New(sha256.New, secret)
	mac.Write([]byte(input))
	return input + "." + enc.EncodeToString(mac.Sum(nil))
}

func TestJWTBoundedExpTypAndActiveSocketCloseOnExpiry(t *testing.T) {
	secret := []byte("bounded-jwt-expiry-test-secret-32b")
	base := time.Unix(1800000000, 750_000_000).UTC()
	clk := newTestClock(base)

	rs := relaytest.NewWithLimits(relayserver.DefaultLimits())
	rs.Relay.Now = clk.Now
	rs.Relay.JWTVerifier = relayserver.NewHMACJWTVerifier(secret)
	rs.Relay.JWTRequired = true
	rs.Start()
	t.Cleanup(rs.Close)

	nodeIDObj, _ := ident.Generate(nil)
	nodeID := nodeIDObj.NodeID()
	uClient, _ := wire.WebSocketURL(rs.URL, "/v1/client/"+nodeID)

	// 1. Missing exp MUST be rejected (HTTP 401).
	noExpTok, err := relayserver.SignHMACJWT(secret, relayserver.JWTClaims{
		JTI: "jti-no-exp", Subject: "sub-a", IssuedAt: base,
	})
	if err != nil {
		t.Fatal(err)
	}
	if _, res, err := dialWithHeader(t, uClient, authHeader(noExpTok)); err == nil || res == nil || res.StatusCode != http.StatusUnauthorized {
		t.Fatalf("missing exp: err=%v res=%v, want 401", err, res)
	}

	// 2. Over-long exp (> 24h default) MUST be rejected (HTTP 401).
	overLongTok, err := relayserver.SignHMACJWT(secret, relayserver.JWTClaims{
		JTI: "jti-too-long", Subject: "sub-a", IssuedAt: base, ExpiresAt: base.Add(24*time.Hour + 10*time.Second),
	})
	if err != nil {
		t.Fatal(err)
	}
	if _, res, err := dialWithHeader(t, uClient, authHeader(overLongTok)); err == nil || res == nil || res.StatusCode != http.StatusUnauthorized {
		t.Fatalf("over-long exp: err=%v res=%v, want 401", err, res)
	}

	// 3. Unexpected header typ MUST be rejected (HTTP 401), while case-insensitive "jwt" is accepted.
	badTypTok := makeRawHMACJWT(secret, map[string]any{"alg": "HS256", "typ": "at+jwt"}, map[string]any{
		"jti": "jti-bad-typ", "sub": "sub-a", "exp": base.Add(time.Hour).Unix(),
	})
	if _, res, err := dialWithHeader(t, uClient, authHeader(badTypTok)); err == nil || res == nil || res.StatusCode != http.StatusUnauthorized {
		t.Fatalf("unexpected typ: err=%v res=%v, want 401", err, res)
	}

	// 4. Custom max lifetime verifier clamps to MaxRevocationTTL (7d).
	vCustom := relayserver.NewHMACJWTVerifierWithMaxLifetime(secret, 30*24*time.Hour)
	tok3d, _ := relayserver.SignHMACJWT(secret, relayserver.JWTClaims{JTI: "jti-3d", ExpiresAt: base.Add(3 * 24 * time.Hour)})
	req3d, _ := http.NewRequest(http.MethodGet, "http://localhost/", nil)
	req3d.Header.Set(relayserver.RevocationAuthorizationHeader, "Bearer "+tok3d)
	if _, err := vCustom.VerifyRequest(req3d, base); err != nil {
		t.Fatalf("3d token should pass clamped 7d verifier: %v", err)
	}
	tok8d, _ := relayserver.SignHMACJWT(secret, relayserver.JWTClaims{JTI: "jti-8d", ExpiresAt: base.Add(8 * 24 * time.Hour)})
	req8d, _ := http.NewRequest(http.MethodGet, "http://localhost/", nil)
	req8d.Header.Set(relayserver.RevocationAuthorizationHeader, "Bearer "+tok8d)
	if _, err := vCustom.VerifyRequest(req8d, base); !errors.Is(err, relayserver.ErrInvalidJWT) {
		t.Fatalf("8d token err = %v, want ErrInvalidJWT (clamped to MaxRevocationTTL)", err)
	}

	// 5. Connect uplink (1h exp) and short-lived client (remaining = 250ms because base is .750s and exp is +1s).
	upTok, _ := relayserver.SignHMACJWT(secret, relayserver.JWTClaims{
		JTI: "jti-up-exp", Subject: "sub-up", IssuedAt: base, ExpiresAt: base.Add(time.Hour), NodeID: nodeID,
	})
	up := nodeWithJWT(t, rs, nodeIDObj, upTok)

	shortTok := makeRawHMACJWT(secret, map[string]any{"alg": "HS256", "typ": "jwt"}, map[string]any{
		"jti": "jti-short-exp", "sub": "sub-short", "exp": base.Truncate(time.Second).Add(time.Second).Unix(),
	})
	cShort := clientWithJWT(t, rs, nodeID, shortTok)
	sidShort := up.expect(t, wire.FrameOpen, 0).SID

	// Active socket MUST close automatically with CodeRevoked (4401) when JWT exp arrives!
	waitCloseCode(t, cShort.closed, int(relayserver.CodeRevoked))
	if code := up.closeOf(t, sidShort); code != relayserver.CodeRevoked {
		t.Fatalf("uplink CLOSE code on JWT expiry = %d, want %d", code, relayserver.CodeRevoked)
	}
}

func TestRevocationStreamTokenSeparation(t *testing.T) {
	// Admin configured without stream token -> stream returns 404.
	rsAdminOnly := relaytest.NewWithLimits(relayserver.DefaultLimits())
	rsAdminOnly.Relay.RevocationAdminToken = "admin-only-token"
	rsAdminOnly.Start()
	t.Cleanup(rsAdminOnly.Close)

	req, _ := http.NewRequest(http.MethodGet, rsAdminOnly.URL+"/revocations/stream", nil)
	req.Header.Set("Authorization", "Bearer admin-only-token")
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	resp.Body.Close()
	if resp.StatusCode != http.StatusNotFound {
		t.Fatalf("unconfigured stream token status = %d, want 404", resp.StatusCode)
	}

	// Both configured with distinct tokens.
	rs := relaytest.NewWithLimits(relayserver.DefaultLimits())
	rs.Relay.RevocationAdminToken = "admin-write-token"
	rs.Relay.RevocationStreamToken = "stream-readonly-token"
	rs.Start()
	t.Cleanup(rs.Close)

	// Stream token can watch /revocations/stream (200 OK).
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	sReq, _ := http.NewRequestWithContext(ctx, http.MethodGet, rs.URL+"/revocations/stream", nil)
	sReq.Header.Set("Authorization", "Bearer stream-readonly-token")
	sResp, err := http.DefaultClient.Do(sReq)
	if err != nil {
		t.Fatal(err)
	}
	sResp.Body.Close()
	if sResp.StatusCode != http.StatusOK {
		t.Fatalf("stream token on /revocations/stream = %d, want 200", sResp.StatusCode)
	}

	// Admin token is rejected on /revocations/stream (403).
	aStreamReq, _ := http.NewRequest(http.MethodGet, rs.URL+"/revocations/stream", nil)
	aStreamReq.Header.Set("Authorization", "Bearer admin-write-token")
	aStreamResp, err := http.DefaultClient.Do(aStreamReq)
	if err != nil {
		t.Fatal(err)
	}
	aStreamResp.Body.Close()
	if aStreamResp.StatusCode != http.StatusForbidden {
		t.Fatalf("admin token on /revocations/stream = %d, want 403", aStreamResp.StatusCode)
	}

	// Stream token is rejected with 403 on ALL admin endpoints.
	adminEndpoints := []struct {
		method string
		path   string
		body   string
	}{
		{http.MethodPost, "/revocations/push", `{"jti":"x"}`},
		{http.MethodGet, "/owner-slot?accountId=acct-1", ""},
		{http.MethodPost, "/owner-slot/claim", `{"accountId":"acct-1","lineageId":"l1","generation":1}`},
		{http.MethodPost, "/owner-slot/transfer", `{"accountId":"acct-1","fromLineageId":"l1","next":{"accountId":"acct-1","lineageId":"l2","generation":2}}`},
	}
	for _, ep := range adminEndpoints {
		var bodyReader io.Reader
		if ep.body != "" {
			bodyReader = strings.NewReader(ep.body)
		}
		r, _ := http.NewRequest(ep.method, rs.URL+ep.path, bodyReader)
		r.Header.Set("Authorization", "Bearer stream-readonly-token")
		res, err := http.DefaultClient.Do(r)
		if err != nil {
			t.Fatal(err)
		}
		res.Body.Close()
		if res.StatusCode != http.StatusForbidden {
			t.Fatalf("stream token on %s %s = %d, want 403", ep.method, ep.path, res.StatusCode)
		}
	}
}

func TestRevocationStreamSnapshotResumeResyncKeepaliveAndSubscriberCap(t *testing.T) {
	rs := relaytest.NewWithLimits(relayserver.DefaultLimits())
	rs.Relay.RevocationStreamToken = "stream-tok"
	rs.Relay.RevocationKeepalive = 40 * time.Millisecond
	rs.Start()
	t.Cleanup(rs.Close)

	// Record 2 revocations BEFORE any stream subscriber connects.
	rs.Relay.RevokeJWT(relayserver.RevocationEvent{JTI: "jti-snap-1"})
	rs.Relay.RevokeJWT(relayserver.RevocationEvent{JTI: "jti-snap-2"})

	// 1. Fresh subscriber receives full initial snapshot [jti-snap-1, jti-snap-2] + synced + keepalive.
	ctx1, cancel1 := context.WithCancel(context.Background())
	defer cancel1()
	req1, _ := http.NewRequestWithContext(ctx1, http.MethodGet, rs.URL+"/revocations/stream", nil)
	req1.Header.Set("Authorization", "Bearer stream-tok")
	resp1, err := http.DefaultClient.Do(req1)
	if err != nil {
		t.Fatal(err)
	}
	defer resp1.Body.Close()
	if resp1.StatusCode != http.StatusOK {
		t.Fatalf("stream status = %d", resp1.StatusCode)
	}
	scan1 := bufio.NewScanner(resp1.Body)
	var snapJTIs []string
	var snapIDs []uint64
	gotSynced := false
	gotKeepalive := false
	for !gotKeepalive && scan1.Scan() {
		var frame struct {
			Type          string `json:"type"`
			LatestEventID uint64 `json:"latestEventId"`
			EventID       uint64 `json:"eventId"`
			JTI           string `json:"jti"`
		}
		if err := json.Unmarshal(scan1.Bytes(), &frame); err != nil {
			t.Fatalf("unmarshal %q: %v", scan1.Text(), err)
		}
		switch frame.Type {
		case "synced":
			gotSynced = true
			if frame.LatestEventID != 2 {
				t.Fatalf("synced latestEventId = %d, want 2", frame.LatestEventID)
			}
		case "keepalive":
			gotKeepalive = true
		default:
			snapJTIs = append(snapJTIs, frame.JTI)
			snapIDs = append(snapIDs, frame.EventID)
		}
	}
	if !gotSynced || !gotKeepalive {
		t.Fatalf("gotSynced=%v gotKeepalive=%v, want both true", gotSynced, gotKeepalive)
	}
	if len(snapJTIs) != 2 || snapJTIs[0] != "jti-snap-1" || snapJTIs[1] != "jti-snap-2" || snapIDs[0] != 1 || snapIDs[1] != 2 {
		t.Fatalf("initial snapshot = %v ids=%v, want [jti-snap-1 jti-snap-2] [1 2]", snapJTIs, snapIDs)
	}
	cancel1()

	// 2. Resume with Last-Event-ID: 1 receives ONLY jti-snap-2 (EventID 2) + synced!
	ctx2, cancel2 := context.WithCancel(context.Background())
	defer cancel2()
	req2, _ := http.NewRequestWithContext(ctx2, http.MethodGet, rs.URL+"/revocations/stream", nil)
	req2.Header.Set("Authorization", "Bearer stream-tok")
	req2.Header.Set("Last-Event-ID", "1")
	resp2, err := http.DefaultClient.Do(req2)
	if err != nil {
		t.Fatal(err)
	}
	defer resp2.Body.Close()
	scan2 := bufio.NewScanner(resp2.Body)
	var resumeJTIs []string
	for scan2.Scan() {
		var frame struct {
			Type          string `json:"type"`
			LatestEventID uint64 `json:"latestEventId"`
			EventID       uint64 `json:"eventId"`
			JTI           string `json:"jti"`
		}
		if err := json.Unmarshal(scan2.Bytes(), &frame); err != nil {
			t.Fatal(err)
		}
		if frame.Type == "synced" {
			break
		}
		if frame.JTI != "" {
			resumeJTIs = append(resumeJTIs, frame.JTI)
		}
	}
	if len(resumeJTIs) != 1 || resumeJTIs[0] != "jti-snap-2" {
		t.Fatalf("resume snapshot = %v, want [jti-snap-2]", resumeJTIs)
	}
	cancel2()

	// 3. Lagged subscriber triggers resync and receives full live snapshot.
	ctx3, cancel3 := context.WithCancel(context.Background())
	defer cancel3()
	req3, _ := http.NewRequestWithContext(ctx3, http.MethodGet, rs.URL+"/revocations/stream?after=2", nil)
	req3.Header.Set("Authorization", "Bearer stream-tok")
	resp3, err := http.DefaultClient.Do(req3)
	if err != nil {
		t.Fatal(err)
	}
	defer resp3.Body.Close()
	// Overflow the subscriber buffer (> DefaultRevocationSubBuf = 64) before reading from resp3.
	const burst = relayserver.DefaultRevocationSubBuf + 20
	for i := range burst {
		rs.Relay.RevokeJWT(relayserver.RevocationEvent{JTI: "jti-burst-" + strconv.Itoa(i)})
	}
	// Read until we have seen the final burst JTI (either directly or recovered via resync snapshot).
	scan3 := bufio.NewScanner(resp3.Body)
	seenJTIs := make(map[string]bool)
	seenResync := false
	deadline := time.After(5 * time.Second)
	doneRead := make(chan struct{})
	go func() {
		defer close(doneRead)
		for scan3.Scan() {
			var frame struct {
				Type string `json:"type"`
				JTI  string `json:"jti"`
			}
			if err := json.Unmarshal(scan3.Bytes(), &frame); err != nil {
				continue
			}
			if frame.Type == "resync" {
				seenResync = true
			}
			if frame.JTI != "" {
				seenJTIs[frame.JTI] = true
			}
			if seenJTIs["jti-burst-"+strconv.Itoa(burst-1)] && len(seenJTIs) >= burst {
				return
			}
		}
	}()
	select {
	case <-doneRead:
	case <-deadline:
		t.Fatalf("timed out waiting for resync recovery: seenResync=%v seenCount=%d", seenResync, len(seenJTIs))
	}
	if !seenResync {
		// It is possible Go's HTTP buffer drained fast enough on fast machines; verify zero missing JTIs regardless.
		for i := range burst {
			if !seenJTIs["jti-burst-"+strconv.Itoa(i)] {
				t.Fatalf("missing jti-burst-%d without resync", i)
			}
		}
	}
	cancel3()

	// 4. Atomic subscriber cap enforcement (HTTP 429 when MaxRevocationSubscribers active).
	unsubs := make([]func(), 0, relayserver.MaxRevocationSubscribers)
	for range relayserver.MaxRevocationSubscribers {
		_, unsub := rs.Relay.SubscribeRevocations(1)
		unsubs = append(unsubs, unsub)
	}
	capReq, _ := http.NewRequest(http.MethodGet, rs.URL+"/revocations/stream", nil)
	capReq.Header.Set("Authorization", "Bearer stream-tok")
	capResp, err := http.DefaultClient.Do(capReq)
	if err != nil {
		t.Fatal(err)
	}
	capResp.Body.Close()
	if capResp.StatusCode != http.StatusTooManyRequests {
		t.Fatalf("over subscriber cap status = %d, want 429", capResp.StatusCode)
	}
	for _, u := range unsubs {
		u()
	}
}

func TestRevocationStoreFullReturns507AndPreservesUnexpired(t *testing.T) {
	secret := []byte("store-full-507-test-secret-key!!")
	var fullHookCount atomic.Int32

	rs := relaytest.NewWithLimits(relayserver.DefaultLimits())
	rs.Relay.JWTVerifier = relayserver.NewHMACJWTVerifier(secret)
	rs.Relay.RevocationAdminToken = "admin-507-token"
	rs.Relay.MaxRevocations = 2
	rs.Relay.OnRevocationStoreFull = func(relayserver.RevocationEvent) {
		fullHookCount.Add(1)
	}
	rs.Start()
	t.Cleanup(rs.Close)

	now := time.Now().UTC()
	nodeIDObj, _ := ident.Generate(nil)
	upTok, _ := relayserver.SignHMACJWT(secret, relayserver.JWTClaims{
		JTI: "jti-up", IssuedAt: now, ExpiresAt: now.Add(time.Hour), NodeID: nodeIDObj.NodeID(),
	})
	up := nodeWithJWT(t, rs, nodeIDObj, upTok)
	cTok, _ := relayserver.SignHMACJWT(secret, relayserver.JWTClaims{
		JTI: "jti-live-3", IssuedAt: now, ExpiresAt: now.Add(time.Hour),
	})
	cLive := clientWithJWT(t, rs, up.nodeID, cTok)
	up.expect(t, wire.FrameOpen, 0)

	postRev := func(ev relayserver.RevocationEvent) int {
		b, _ := json.Marshal(ev)
		req, _ := http.NewRequest(http.MethodPost, rs.URL+"/revocations/push", bytes.NewReader(b))
		req.Header.Set("Authorization", "Bearer admin-507-token")
		resp, err := http.DefaultClient.Do(req)
		if err != nil {
			t.Fatal(err)
		}
		defer resp.Body.Close()
		return resp.StatusCode
	}

	if status := postRev(relayserver.RevocationEvent{JTI: "jti-1"}); status != http.StatusOK {
		t.Fatalf("push 1 status = %d, want 200", status)
	}
	if status := postRev(relayserver.RevocationEvent{JTI: "jti-2"}); status != http.StatusOK {
		t.Fatalf("push 2 status = %d, want 200", status)
	}
	// In-place update of existing key at capacity succeeds (200 OK).
	if status := postRev(relayserver.RevocationEvent{JTI: "jti-1", Reason: "updated"}); status != http.StatusOK {
		t.Fatalf("in-place update status = %d, want 200", status)
	}
	// 3rd distinct key MUST return 507 Insufficient Storage, NOT evict jti-1 or jti-2,
	// invoke OnRevocationStoreFull, AND still kick the active socket matching jti-live-3!
	if status := postRev(relayserver.RevocationEvent{JTI: "jti-live-3"}); status != http.StatusInsufficientStorage {
		t.Fatalf("full store push status = %d, want 507", status)
	}
	waitCloseCode(t, cLive.closed, int(relayserver.CodeRevoked))
	if fullHookCount.Load() != 1 {
		t.Fatalf("OnRevocationStoreFull count = %d, want 1", fullHookCount.Load())
	}
	if !rs.Relay.IsJWTRevoked("jti-1", "", "") || !rs.Relay.IsJWTRevoked("jti-2", "", "") {
		t.Fatal("existing unexpired revocations must never be evicted")
	}
	if rs.Relay.RevocationStore().Evicted() != 0 || rs.Relay.RevocationStore().RejectedFull() != 1 {
		t.Fatalf("evicted=%d rejectedFull=%d, want 0 and 1", rs.Relay.RevocationStore().Evicted(), rs.Relay.RevocationStore().RejectedFull())
	}
}

func TestRevocationStreamResetsStaleCursorAfterRelayRestart(t *testing.T) {
	// Also verify misconfigured identical admin & stream tokens fail closed on /revocations/stream.
	rsSame := relaytest.NewWithLimits(relayserver.DefaultLimits())
	rsSame.Relay.RevocationAdminToken = "same-tok"
	rsSame.Relay.RevocationStreamToken = "same-tok"
	rsSame.Start()
	t.Cleanup(rsSame.Close)
	reqSame, _ := http.NewRequest(http.MethodGet, rsSame.URL+"/revocations/stream", nil)
	reqSame.Header.Set("Authorization", "Bearer same-tok")
	respSame, err := http.DefaultClient.Do(reqSame)
	if err != nil {
		t.Fatal(err)
	}
	respSame.Body.Close()
	if respSame.StatusCode != http.StatusInternalServerError {
		t.Fatalf("identical stream/admin token status = %d, want 500", respSame.StatusCode)
	}

	// Fresh relay (simulating post-restart state with nextEventID=0 and a new random epoch).
	rs := relaytest.NewWithLimits(relayserver.DefaultLimits())
	rs.Relay.RevocationAdminToken = "admin-restart-tok"
	rs.Relay.RevocationStreamToken = "stream-restart-tok"
	rs.Start()
	t.Cleanup(rs.Close)

	for _, tc := range []struct {
		name        string
		lastEventID string
		revokedJTI  string
		wantEventID uint64
	}{
		{name: "stale_numeric_cursor", lastEventID: "5", revokedJTI: "after-restart-1", wantEventID: 1},
		{name: "stale_old_epoch_cursor", lastEventID: "old-epoch-deadbeef:5", revokedJTI: "after-restart-2", wantEventID: 2},
	} {
		t.Run(tc.name, func(t *testing.T) {
			ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
			defer cancel()
			req, _ := http.NewRequestWithContext(ctx, http.MethodGet, rs.URL+"/revocations/stream", nil)
			req.Header.Set("Authorization", "Bearer stream-restart-tok")
			req.Header.Set("Last-Event-ID", tc.lastEventID)
			resp, err := http.DefaultClient.Do(req)
			if err != nil {
				t.Fatal(err)
			}
			defer resp.Body.Close()
			if resp.StatusCode != http.StatusOK {
				t.Fatalf("stream status = %d, want 200", resp.StatusCode)
			}

			lines := make(chan string, 16)
			go func() {
				sc := bufio.NewScanner(resp.Body)
				for sc.Scan() {
					lines <- sc.Text()
				}
				close(lines)
			}()

			// Consume initial snapshot (any prior events from earlier subtests) until synced marker.
			var synced struct {
				Type          string `json:"type"`
				Epoch         string `json:"epoch"`
				LatestEventID uint64 `json:"latestEventId"`
			}
			for {
				select {
				case line, ok := <-lines:
					if !ok {
						t.Fatal("stream closed before synced marker")
					}
					var probe struct {
						Type          string `json:"type"`
						Epoch         string `json:"epoch"`
						LatestEventID uint64 `json:"latestEventId"`
					}
					if err := json.Unmarshal([]byte(line), &probe); err != nil {
						t.Fatalf("unmarshal stream line %q: %v", line, err)
					}
					if probe.Type == "synced" {
						synced = probe
						goto gotSynced
					}
				case <-ctx.Done():
					t.Fatal("timed out waiting for synced marker")
				}
			}
		gotSynced:
			if synced.Epoch == "" || synced.Epoch != rs.Relay.RevocationStore().Epoch() {
				t.Fatalf("synced epoch = %q, want %q", synced.Epoch, rs.Relay.RevocationStore().Epoch())
			}

			if _, err := rs.Relay.RevokeJWTWithErr(relayserver.RevocationEvent{JTI: tc.revokedJTI}); err != nil {
				t.Fatalf("RevokeJWTWithErr: %v", err)
			}

			select {
			case line, ok := <-lines:
				if !ok {
					t.Fatal("stream closed before receiving post-restart revocation")
				}
				var got relayserver.RevocationEvent
				if err := json.Unmarshal([]byte(line), &got); err != nil {
					t.Fatalf("unmarshal post-restart event %q: %v", line, err)
				}
				if got.JTI != tc.revokedJTI || got.EventID != tc.wantEventID || got.Epoch != synced.Epoch {
					t.Fatalf("post-restart event = %+v, want JTI=%q EventID=%d Epoch=%q", got, tc.revokedJTI, tc.wantEventID, synced.Epoch)
				}
			case <-ctx.Done():
				t.Fatalf("timed out waiting for post-restart revocation %q (stale cursor dropped live event)", tc.revokedJTI)
			}
		})
	}
}

func TestEntitlementAndRevocationHeaderSeparation(t *testing.T) {
	base := time.Date(2026, 12, 2, 9, 0, 0, 0, time.UTC)
	clk := newTestClock(base)

	entPub, entPriv, err := ed25519.GenerateKey(nil)
	if err != nil {
		t.Fatal(err)
	}
	revSecret := []byte("revocation-header-split-secret-32b!")

	rs := relaytest.NewWithLimits(relayserver.DefaultLimits())
	rs.Relay.Now = clk.Now
	rs.Relay.Entitlements = &relayserver.EntitlementVerifier{
		ExpectedRoom: "mesh_test",
		Keys:         map[string]ed25519.PublicKey{"ent-k1": entPub},
		Issuer:       "https://auth.example",
		Now:          clk.Now,
	}
	rs.Relay.RequireEntitlement = true
	rs.Relay.JWTVerifier = relayserver.NewHMACJWTVerifier(revSecret)
	rs.Relay.JWTRequired = false
	rs.Relay.RevocationAdminToken = "split-admin-tok"
	rs.Relay.RevocationStreamToken = "split-stream-tok"
	rs.Start()
	t.Cleanup(rs.Close)

	id, err := ident.Generate(nil)
	if err != nil {
		t.Fatal(err)
	}
	uNode, err := wire.WebSocketURL(rs.URL, "/v1/node/"+id.NodeID())
	if err != nil {
		t.Fatal(err)
	}

	validEnt, err := relayserver.SignEntitlement(entPriv, "ent-k1", relayserver.Entitlement{
		Room:         "mesh_test",
		AccountID:    "acct_dual_1",
		Tier:         "pro",
		RelayAllowed: true,
		NodeID:       id.NodeID(),
		ExpiresAt:    base.Add(time.Hour).Unix(),
		Issuer:       "https://auth.example",
	})
	if err != nil {
		t.Fatal(err)
	}
	deniedEnt, err := relayserver.SignEntitlement(entPriv, "ent-k1", relayserver.Entitlement{
		Room:         "mesh_test",
		AccountID:    "acct_dual_1",
		Tier:         "free",
		RelayAllowed: false,
		NodeID:       id.NodeID(),
		ExpiresAt:    base.Add(time.Hour).Unix(),
		Issuer:       "https://auth.example",
	})
	if err != nil {
		t.Fatal(err)
	}
	validRev, err := relayserver.SignHMACJWT(revSecret, relayserver.JWTClaims{
		JTI:            "jti-dual-1",
		Subject:        "acct_dual_1",
		AccountID:      "acct_dual_1",
		NodeID:         id.NodeID(),
		OwnerLineageID: "lin-dual-1",
		IssuedAt:       base.Add(-time.Minute),
		ExpiresAt:      base.Add(time.Hour),
	})
	if err != nil {
		t.Fatal(err)
	}
	wrongAcctRev, err := relayserver.SignHMACJWT(revSecret, relayserver.JWTClaims{
		JTI:            "jti-wrong-acct",
		Subject:        "acct_other_2",
		AccountID:      "acct_other_2",
		NodeID:         id.NodeID(),
		OwnerLineageID: "lin-other-2",
		IssuedAt:       base.Add(-time.Minute),
		ExpiresAt:      base.Add(time.Hour),
	})
	if err != nil {
		t.Fatal(err)
	}

	// 1. Entitlement-only Authorization: Bearer succeeds when JWTRequired=false (revocation verifier
	// MUST NOT try to parse Authorization: Bearer as a revocation JWT and return 401).
	pEntOnly, _, err := dialWithHeader(t, uNode, http.Header{
		"Authorization": {"Bearer " + validEnt},
	})
	if err != nil {
		t.Fatalf("entitlement-only dial failed: %v", err)
	}
	pEntOnly.ws.CloseNow()

	// 2. Revocation-only header without entitlement fails with 403 (RequireEntitlement=true).
	if _, res, err := dialWithHeader(t, uNode, http.Header{
		relayserver.RevocationAuthorizationHeader: {"Bearer " + validRev},
	}); err == nil || res == nil || res.StatusCode != http.StatusForbidden {
		t.Fatalf("revocation-only with RequireEntitlement: err=%v resp=%v, want 403", err, res)
	}

	// 3. Invalid/denied entitlement + valid revocation JWT -> 403 (entitlement error, never 401).
	if _, res, err := dialWithHeader(t, uNode, http.Header{
		"Authorization": {"Bearer " + deniedEnt},
		relayserver.RevocationAuthorizationHeader: {"Bearer " + validRev},
	}); err == nil || res == nil || res.StatusCode != http.StatusForbidden {
		t.Fatalf("denied entitlement + valid rev: err=%v resp=%v, want 403", err, res)
	}

	// 4. Putting revocation JWT in Authorization: Bearer is rejected by entitlement verifier (403).
	if _, res, err := dialWithHeader(t, uNode, http.Header{
		"Authorization": {"Bearer " + validRev},
	}); err == nil || res == nil || res.StatusCode != http.StatusForbidden {
		t.Fatalf("revocation JWT in Authorization header: err=%v resp=%v, want 403", err, res)
	}

	// 5. Valid entitlement + malformed/bad revocation JWT -> 401 (revocation verifier error, never 403).
	if _, res, err := dialWithHeader(t, uNode, http.Header{
		"Authorization": {"Bearer " + validEnt},
		relayserver.RevocationAuthorizationHeader: {"Bearer not-a-jwt"},
	}); err == nil || res == nil || res.StatusCode != http.StatusUnauthorized {
		t.Fatalf("valid entitlement + bad rev JWT: err=%v resp=%v, want 401", err, res)
	}

	// 6. Duplicate X-GOAT-Revocation-Authorization headers fail closed with 401.
	if _, res, err := dialWithHeader(t, uNode, http.Header{
		"Authorization": {"Bearer " + validEnt},
		relayserver.RevocationAuthorizationHeader: {"Bearer " + validRev, "Bearer " + validRev},
	}); err == nil || res == nil || res.StatusCode != http.StatusUnauthorized {
		t.Fatalf("duplicate revocation auth headers: err=%v resp=%v, want 401", err, res)
	}

	// 7. Cross-account mismatch between entitlement AccountID and revocation AccountID -> 403.
	if _, res, err := dialWithHeader(t, uNode, http.Header{
		"Authorization": {"Bearer " + validEnt},
		relayserver.RevocationAuthorizationHeader: {"Bearer " + wrongAcctRev},
	}); err == nil || res == nil || res.StatusCode != http.StatusForbidden {
		t.Fatalf("cross-account mismatch: err=%v resp=%v, want 403", err, res)
	}

	// 8. Dual-auth: valid Authorization entitlement + valid X-GOAT-Revocation-Authorization JWT succeeds,
	// and live revocation closes the active uplink with CodeRevoked (4401).
	pDual, _, err := dialWithHeader(t, uNode, http.Header{
		"Authorization": {"Bearer " + validEnt},
		relayserver.RevocationAuthorizationHeader: {"Bearer " + validRev},
	})
	if err != nil {
		t.Fatalf("dual-auth dial failed: %v", err)
	}
	_, ch, err := pDual.ws.Read(context.Background())
	if err != nil {
		t.Fatalf("read uplink challenge: %v", err)
	}
	if len(ch) != 32 {
		t.Fatalf("challenge len = %d, want 32", len(ch))
	}
	origin, _ := wire.RelayOrigin(rs.URL)
	sig := ed25519.Sign(id.SignPriv, wire.ChallengeMessage(origin, id.NodeID(), ch))
	pDual.send(append(append([]byte(nil), id.SignPub...), sig...))
	go pDual.run(true)
	if err := rs.WaitOnline(context.Background(), id.NodeID()); err != nil {
		t.Fatalf("WaitOnline dual-auth node: %v", err)
	}
	if got := rs.Relay.RoomAccount(id.NodeID()); got != "acct_dual_1" {
		t.Fatalf("RoomAccount after dual-auth = %q, want acct_dual_1", got)
	}

	// Revoke via dedicated X-GOAT-Revocation-Authorization header on POST /revocations/push.
	pushBody, _ := json.Marshal(relayserver.RevocationEvent{JTI: "jti-dual-1", Reason: "dual-auth-revoke"})
	pushReq, _ := http.NewRequest(http.MethodPost, rs.URL+"/revocations/push", bytes.NewReader(pushBody))
	pushReq.Header.Set(relayserver.RevocationAuthorizationHeader, "Bearer split-admin-tok")
	pushResp, err := http.DefaultClient.Do(pushReq)
	if err != nil {
		t.Fatal(err)
	}
	pushResp.Body.Close()
	if pushResp.StatusCode != http.StatusOK {
		t.Fatalf("POST /revocations/push with X-GOAT-Revocation-Authorization = %d, want 200", pushResp.StatusCode)
	}

	select {
	case code := <-pDual.closed:
		if uint16(code) != relayserver.CodeRevoked {
			t.Fatalf("dual-auth socket closed with %d, want CodeRevoked (%d)", code, relayserver.CodeRevoked)
		}
	case <-time.After(3 * time.Second):
		t.Fatal("timed out waiting for dual-auth socket close on revocation")
	}

	// 9. Reconnecting with valid entitlement + revoked revocation JWT -> 401 (token revoked).
	if _, res, err := dialWithHeader(t, uNode, http.Header{
		"Authorization": {"Bearer " + validEnt},
		relayserver.RevocationAuthorizationHeader: {"Bearer " + validRev},
	}); err == nil || res == nil || res.StatusCode != http.StatusUnauthorized {
		t.Fatalf("revoked dual-auth reconnect: err=%v resp=%v, want 401", err, res)
	}

	// 10. Control route precedence: wrong X-GOAT-Revocation-Authorization MUST fail closed (403)
	// even if Authorization carries the valid admin token; empty/malformed fails closed (401).
	badPrecedenceReq, _ := http.NewRequest(http.MethodPost, rs.URL+"/revocations/push", bytes.NewReader(pushBody))
	badPrecedenceReq.Header.Set(relayserver.RevocationAuthorizationHeader, "Bearer wrong-tok")
	badPrecedenceReq.Header.Set("Authorization", "Bearer split-admin-tok")
	badPrecedenceResp, err := http.DefaultClient.Do(badPrecedenceReq)
	if err != nil {
		t.Fatal(err)
	}
	badPrecedenceResp.Body.Close()
	if badPrecedenceResp.StatusCode != http.StatusForbidden {
		t.Fatalf("wrong X-GOAT-Revocation-Authorization with valid Authorization = %d, want 403", badPrecedenceResp.StatusCode)
	}

	emptyPrecedenceReq, _ := http.NewRequest(http.MethodPost, rs.URL+"/revocations/push", bytes.NewReader(pushBody))
	emptyPrecedenceReq.Header.Set(relayserver.RevocationAuthorizationHeader, "   ")
	emptyPrecedenceReq.Header.Set("Authorization", "Bearer split-admin-tok")
	emptyPrecedenceResp, err := http.DefaultClient.Do(emptyPrecedenceReq)
	if err != nil {
		t.Fatal(err)
	}
	emptyPrecedenceResp.Body.Close()
	if emptyPrecedenceResp.StatusCode != http.StatusUnauthorized {
		t.Fatalf("blank X-GOAT-Revocation-Authorization with valid Authorization = %d, want 401", emptyPrecedenceResp.StatusCode)
	}

	// 11. When Entitlements == nil and JWTVerifier != nil, Authorization: Bearer still fails closed
	// with 403 ("relay entitlement verifier not configured"), while X-GOAT-Revocation-Authorization succeeds.
	rsNoEnt := relaytest.NewWithLimits(relayserver.DefaultLimits())
	rsNoEnt.Relay.Now = clk.Now
	rsNoEnt.Relay.JWTVerifier = relayserver.NewHMACJWTVerifier(revSecret)
	rsNoEnt.Relay.JWTRequired = true
	rsNoEnt.Start()
	t.Cleanup(rsNoEnt.Close)

	uNoEnt, _ := wire.WebSocketURL(rsNoEnt.URL, "/v1/node/"+id.NodeID())
	if _, res, err := dialWithHeader(t, uNoEnt, http.Header{
		"Authorization": {"Bearer " + validRev},
	}); err == nil || res == nil || res.StatusCode != http.StatusForbidden {
		t.Fatalf("Authorization: Bearer when Entitlements==nil: err=%v resp=%v, want 403", err, res)
	}
	freshRev, _ := relayserver.SignHMACJWT(revSecret, relayserver.JWTClaims{
		JTI:       "jti-noent-ok",
		Subject:   "acct_dual_1",
		NodeID:    id.NodeID(),
		IssuedAt:  base.Add(-time.Minute),
		ExpiresAt: base.Add(time.Hour),
	})
	pNoEnt, _, err := dialWithHeader(t, uNoEnt, http.Header{
		relayserver.RevocationAuthorizationHeader: {"Bearer " + freshRev},
	})
	if err != nil {
		t.Fatalf("X-GOAT-Revocation-Authorization when Entitlements==nil failed: %v", err)
	}
	pNoEnt.ws.CloseNow()
}
