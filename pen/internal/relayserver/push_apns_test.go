package relayserver

import (
	"context"
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/rand"
	"crypto/rsa"
	"crypto/sha256"
	"crypto/tls"
	"crypto/x509"
	"encoding/json"
	"encoding/pem"
	"errors"
	"io"
	"math/big"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"reflect"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"
)

// ---- shared push test helpers (also used by push_fcm_test.go) ----

type pushTestClock struct {
	mu sync.Mutex
	t  time.Time
}

func newPushTestClock() *pushTestClock { return &pushTestClock{t: time.Unix(1_800_000_000, 0)} }

func (c *pushTestClock) Now() time.Time {
	c.mu.Lock()
	defer c.mu.Unlock()
	return c.t
}

func (c *pushTestClock) Advance(d time.Duration) {
	c.mu.Lock()
	c.t = c.t.Add(d)
	c.mu.Unlock()
}

// newPushTLSServer starts an HTTP/2-enabled TLS test server closed at test end.
func newPushTLSServer(t *testing.T, h http.Handler) *httptest.Server {
	t.Helper()
	srv := httptest.NewUnstartedServer(h)
	srv.EnableHTTP2 = true
	srv.StartTLS()
	t.Cleanup(srv.Close)
	return srv
}

// pushTestClient copies the server's client so the adapter's copy can be told apart from it.
func pushTestClient(srv *httptest.Server) *http.Client {
	c := *srv.Client()
	return &c
}

// newPushCountingServer counts every request it gets; redirect and SSRF tests assert it stays 0.
func newPushCountingServer(t *testing.T) (*httptest.Server, *atomic.Int32) {
	t.Helper()
	var hits atomic.Int32
	srv := newPushTLSServer(t, http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		hits.Add(1)
		w.WriteHeader(http.StatusOK)
	}))
	return srv, &hits
}

func pushTestMessage() PushMessage {
	badge := 3
	return PushMessage{
		Kind:       PushKindBotReply,
		EventID:    "evt-123",
		Title:      "GOAT",
		Body:       "A bot replied",
		Badge:      &badge,
		TTL:        time.Hour,
		CollapseID: "thread-1",
	}
}

func pushDecodeSegment(t *testing.T, seg string) map[string]any {
	t.Helper()
	raw, err := pushB64.DecodeString(seg)
	if err != nil {
		t.Fatalf("jwt segment is not base64url: %v", err)
	}
	var m map[string]any
	if err := json.Unmarshal(raw, &m); err != nil {
		t.Fatalf("jwt segment is not JSON: %v", err)
	}
	return m
}

func pushDecodeJSON(t *testing.T, raw []byte) map[string]any {
	t.Helper()
	var m map[string]any
	if err := json.Unmarshal(raw, &m); err != nil {
		t.Fatalf("body is not JSON: %v", err)
	}
	return m
}

// pushAssertNoSecret fails when err's text holds any of the secrets.
func pushAssertNoSecret(t *testing.T, err error, secrets ...string) {
	t.Helper()
	if err == nil {
		return
	}
	for _, s := range secrets {
		if s != "" && strings.Contains(err.Error(), s) {
			t.Fatalf("error text leaks a secret (%d bytes)", len(s))
		}
	}
}

// ---- APNs fixture ----

const (
	apnsTestKeyID  = "KEY1234567"
	apnsTestTeamID = "TEAM123456"
	apnsTestTopic  = "si.goat.app"
	apnsTestToken  = "0f1e2d3c4b5a69788796a5b4c3d2e1f00f1e2d3c4b5a69788796a5b4c3d2e1f0"
)

type apnsSeen struct {
	method string
	proto  int
	path   string
	header http.Header
	body   []byte
}

type apnsFixture struct {
	key      *ecdsa.PrivateKey
	clock    *pushTestClock
	srv      *httptest.Server
	client   *http.Client
	provider *APNsProvider

	mu      sync.Mutex
	seen    []apnsSeen
	respond func(n int, h http.Header) (int, string)
}

func apnsTestKeyPEM(t *testing.T, key any) []byte {
	t.Helper()
	der, err := x509.MarshalPKCS8PrivateKey(key)
	if err != nil {
		t.Fatal(err)
	}
	return pem.EncodeToMemory(&pem.Block{Type: "PRIVATE KEY", Bytes: der})
}

// newAPNsFixture serves production under /prod and sandbox under /sandbox of one HTTP/2 server.
func newAPNsFixture(t *testing.T, respond func(n int, h http.Header) (int, string)) *apnsFixture {
	t.Helper()
	key, err := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	if respond == nil {
		respond = func(int, http.Header) (int, string) { return http.StatusOK, "" }
	}
	fx := &apnsFixture{key: key, clock: newPushTestClock(), respond: respond}
	fx.srv = newPushTLSServer(t, http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		body, _ := io.ReadAll(r.Body)
		fx.mu.Lock()
		n := len(fx.seen)
		fx.seen = append(fx.seen, apnsSeen{method: r.Method, proto: r.ProtoMajor, path: r.URL.Path, header: r.Header.Clone(), body: body})
		fx.mu.Unlock()
		status, out := fx.respond(n, w.Header())
		w.WriteHeader(status)
		_, _ = io.WriteString(w, out)
	}))
	fx.client = pushTestClient(fx.srv)
	fx.provider, err = NewAPNsProvider(APNsConfig{
		KeyPEM:        apnsTestKeyPEM(t, key),
		KeyID:         apnsTestKeyID,
		TeamID:        apnsTestTeamID,
		Topic:         apnsTestTopic,
		ProductionURL: fx.srv.URL + "/prod",
		SandboxURL:    fx.srv.URL + "/sandbox",
		HTTPClient:    fx.client,
		Now:           fx.clock.Now,
	})
	if err != nil {
		t.Fatalf("NewAPNsProvider: %v", err)
	}
	return fx
}

func (fx *apnsFixture) requests() []apnsSeen {
	fx.mu.Lock()
	defer fx.mu.Unlock()
	return append([]apnsSeen(nil), fx.seen...)
}

func (fx *apnsFixture) send(t *testing.T, env string, m PushMessage) (PushOutcome, error) {
	t.Helper()
	return fx.provider.Send(context.Background(), PushTarget{Platform: PushPlatformIOS, Environment: env, Token: apnsTestToken}, m)
}

// apnsVerifyJWT checks an ES256 provider token against pub and returns its header and claims.
func apnsVerifyJWT(t *testing.T, pub *ecdsa.PublicKey, auth string) (map[string]any, map[string]any) {
	t.Helper()
	tok, ok := strings.CutPrefix(auth, "bearer ")
	if !ok {
		t.Fatalf("authorization header is not a bearer token")
	}
	parts := strings.Split(tok, ".")
	if len(parts) != 3 {
		t.Fatalf("provider token has %d parts", len(parts))
	}
	sig, err := pushB64.DecodeString(parts[2])
	if err != nil || len(sig) != 64 {
		t.Fatalf("signature is not 64 raw bytes (len %d, err %v)", len(sig), err)
	}
	digest := sha256.Sum256([]byte(parts[0] + "." + parts[1]))
	r := new(big.Int).SetBytes(sig[:32])
	s := new(big.Int).SetBytes(sig[32:])
	if !ecdsa.Verify(pub, digest[:], r, s) {
		t.Fatal("provider token signature does not verify")
	}
	return pushDecodeSegment(t, parts[0]), pushDecodeSegment(t, parts[1])
}

// ---- APNs tests ----

func TestAPNsSendDeliversSignedHTTP2Request(t *testing.T) {
	fx := newAPNsFixture(t, nil)
	out, err := fx.send(t, PushEnvProduction, pushTestMessage())
	if out != PushDelivered || err != nil {
		t.Fatalf("Send = %v, %v; want delivered", out, err)
	}
	reqs := fx.requests()
	if len(reqs) != 1 {
		t.Fatalf("%d requests, want 1", len(reqs))
	}
	r := reqs[0]
	if r.proto != 2 {
		t.Fatalf("request used HTTP/%d, want HTTP/2", r.proto)
	}
	if r.method != http.MethodPost || r.path != "/prod/3/device/"+apnsTestToken {
		t.Fatalf("request %s %s, want POST to the production device path", r.method, r.path)
	}
	wantHeaders := map[string]string{
		"apns-topic":       apnsTestTopic,
		"apns-push-type":   "alert",
		"apns-priority":    "10",
		"apns-expiration":  strconv.FormatInt(fx.clock.Now().Add(time.Hour).Unix(), 10),
		"apns-collapse-id": "thread-1",
		"content-type":     "application/json",
	}
	for k, v := range wantHeaders {
		if got := r.header.Get(k); got != v {
			t.Errorf("header %s = %q, want %q", k, got, v)
		}
	}
	header, claims := apnsVerifyJWT(t, &fx.key.PublicKey, r.header.Get("authorization"))
	if !reflect.DeepEqual(header, map[string]any{"alg": "ES256", "kid": apnsTestKeyID}) {
		t.Errorf("jwt header = %v", header)
	}
	wantClaims := map[string]any{"iss": apnsTestTeamID, "iat": float64(fx.clock.Now().Unix())}
	if !reflect.DeepEqual(claims, wantClaims) {
		t.Errorf("jwt claims = %v, want %v", claims, wantClaims)
	}
	wantBody := map[string]any{
		"aps": map[string]any{
			"alert": map[string]any{"title": "GOAT", "body": "A bot replied"},
			"sound": "default",
			"badge": float64(3),
			// N-2: every alert names its interruption level (needs_you is time-sensitive).
			"interruption-level": "active",
		},
		"v":       float64(1),
		"kind":    PushKindBotReply,
		"eventId": "evt-123",
	}
	if got := pushDecodeJSON(t, r.body); !reflect.DeepEqual(got, wantBody) {
		t.Errorf("body = %v, want %v", got, wantBody)
	}
}

func TestAPNsOmitsBadgeAndCollapseIDWhenUnset(t *testing.T) {
	fx := newAPNsFixture(t, nil)
	m := pushTestMessage()
	m.Badge, m.CollapseID, m.Kind = nil, "", PushKindNeedsYou
	if out, err := fx.send(t, PushEnvProduction, m); out != PushDelivered || err != nil {
		t.Fatalf("Send = %v, %v", out, err)
	}
	r := fx.requests()[0]
	if vals := r.header.Values("apns-collapse-id"); len(vals) != 0 {
		t.Errorf("apns-collapse-id sent without a collapse id")
	}
	body := pushDecodeJSON(t, r.body)
	aps := body["aps"].(map[string]any)
	if _, ok := aps["badge"]; ok {
		t.Errorf("badge sent without a badge: %v", aps)
	}
	if body["kind"] != PushKindNeedsYou {
		t.Errorf("kind = %v", body["kind"])
	}
}

func TestAPNsRoutesSandboxAndProduction(t *testing.T) {
	fx := newAPNsFixture(t, nil)
	for _, env := range []string{PushEnvSandbox, PushEnvProduction, ""} {
		if out, err := fx.send(t, env, pushTestMessage()); out != PushDelivered || err != nil {
			t.Fatalf("Send(%q) = %v, %v", env, out, err)
		}
	}
	reqs := fx.requests()
	want := []string{"/sandbox/3/device/", "/prod/3/device/", "/prod/3/device/"}
	for i, w := range want {
		if reqs[i].path != w+apnsTestToken {
			t.Errorf("request %d went to %s, want %s<token>", i, reqs[i].path, w)
		}
	}
}

func TestAPNsGatewayOutcomes(t *testing.T) {
	cases := []struct {
		name   string
		status int
		body   string
		want   PushOutcome
	}{
		{"410 gone", http.StatusGone, `{"reason":"Unregistered","timestamp":1800000000000}`, PushTokenGone},
		{"400 BadDeviceToken", http.StatusBadRequest, `{"reason":"BadDeviceToken"}`, PushTokenGone},
		{"400 Unregistered", http.StatusBadRequest, `{"reason":"Unregistered"}`, PushTokenGone},
		// A wrong PEN_APNS_TOPIC is a relay misconfiguration, not a dead token: keep the registration.
		{"400 DeviceTokenNotForTopic", http.StatusBadRequest, `{"reason":"DeviceTokenNotForTopic"}`, PushFailed},
		{"400 BadTopic", http.StatusBadRequest, `{"reason":"BadTopic"}`, PushFailed},
		{"403 other", http.StatusForbidden, `{"reason":"TopicDisallowed"}`, PushFailed},
		{"429", http.StatusTooManyRequests, `{"reason":"TooManyRequests"}`, PushFailed},
		{"500", http.StatusInternalServerError, `{"reason":"InternalServerError"}`, PushFailed},
		{"503 no body", http.StatusServiceUnavailable, "", PushFailed},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			fx := newAPNsFixture(t, func(int, http.Header) (int, string) { return tc.status, tc.body })
			out, err := fx.send(t, PushEnvProduction, pushTestMessage())
			if out != tc.want || err == nil {
				t.Fatalf("Send = %v, %v; want %v with an error", out, err, tc.want)
			}
			if !strings.Contains(err.Error(), strconv.Itoa(tc.status)) {
				t.Errorf("error %q does not name status %d", err, tc.status)
			}
			if n := len(fx.requests()); n != 1 {
				t.Errorf("%d requests, want 1", n)
			}
		})
	}
}

func TestAPNsExpiredProviderTokenRefreshesAndRetriesOnce(t *testing.T) {
	fx := newAPNsFixture(t, func(n int, _ http.Header) (int, string) {
		if n == 0 {
			return http.StatusForbidden, `{"reason":"ExpiredProviderToken"}`
		}
		return http.StatusOK, ""
	})
	if out, err := fx.send(t, PushEnvProduction, pushTestMessage()); out != PushDelivered || err != nil {
		t.Fatalf("Send = %v, %v; want delivered after one retry", out, err)
	}
	reqs := fx.requests()
	if len(reqs) != 2 {
		t.Fatalf("%d requests, want 2", len(reqs))
	}
	first, second := reqs[0].header.Get("authorization"), reqs[1].header.Get("authorization")
	if first == second {
		t.Fatal("retry reused the rejected provider token")
	}
	apnsVerifyJWT(t, &fx.key.PublicKey, second)
	// The refreshed token is cached for the next send.
	if out, err := fx.send(t, PushEnvProduction, pushTestMessage()); out != PushDelivered || err != nil {
		t.Fatalf("second Send = %v, %v", out, err)
	}
	if third := fx.requests()[2].header.Get("authorization"); third != second {
		t.Fatal("refreshed provider token was not cached")
	}
}

func TestAPNsInvalidProviderTokenRetriesOnlyOnce(t *testing.T) {
	fx := newAPNsFixture(t, func(int, http.Header) (int, string) {
		return http.StatusForbidden, `{"reason":"InvalidProviderToken"}`
	})
	out, err := fx.send(t, PushEnvProduction, pushTestMessage())
	if out != PushFailed || err == nil || !strings.Contains(err.Error(), "InvalidProviderToken") {
		t.Fatalf("Send = %v, %v; want failed naming InvalidProviderToken", out, err)
	}
	if n := len(fx.requests()); n != 2 {
		t.Fatalf("%d requests, want exactly 2 (one retry)", n)
	}
}

func TestAPNsProviderTokenCachedAndRotated(t *testing.T) {
	fx := newAPNsFixture(t, nil)
	for i := 0; i < 3; i++ {
		if out, err := fx.send(t, PushEnvProduction, pushTestMessage()); out != PushDelivered || err != nil {
			t.Fatalf("Send %d = %v, %v", i, out, err)
		}
	}
	fx.clock.Advance(44 * time.Minute)
	if out, err := fx.send(t, PushEnvProduction, pushTestMessage()); out != PushDelivered || err != nil {
		t.Fatalf("Send at 44m = %v, %v", out, err)
	}
	reqs := fx.requests()
	for i := 1; i < len(reqs); i++ {
		if reqs[i].header.Get("authorization") != reqs[0].header.Get("authorization") {
			t.Fatalf("request %d signed a new provider token before 45 minutes", i)
		}
	}
	fx.clock.Advance(2 * time.Minute)
	if out, err := fx.send(t, PushEnvProduction, pushTestMessage()); out != PushDelivered || err != nil {
		t.Fatalf("Send at 46m = %v, %v", out, err)
	}
	last := fx.requests()[len(reqs)].header.Get("authorization")
	if last == reqs[0].header.Get("authorization") {
		t.Fatal("provider token older than 45 minutes was reused")
	}
	_, claims := apnsVerifyJWT(t, &fx.key.PublicKey, last)
	if claims["iat"] != float64(fx.clock.Now().Unix()) {
		t.Fatalf("rotated token iat = %v, want now", claims["iat"])
	}
}

func TestAPNsRedirectIsNotFollowed(t *testing.T) {
	target, hits := newPushCountingServer(t)
	fx := newAPNsFixture(t, func(_ int, h http.Header) (int, string) {
		h.Set("Location", target.URL+"/3/device/"+apnsTestToken)
		return http.StatusFound, ""
	})
	out, err := fx.send(t, PushEnvProduction, pushTestMessage())
	if out != PushFailed || err == nil || !strings.Contains(err.Error(), "302") {
		t.Fatalf("Send = %v, %v; want failed naming 302", out, err)
	}
	if n := hits.Load(); n != 0 {
		t.Fatalf("redirect target got %d requests", n)
	}
	if fx.client.CheckRedirect != nil {
		t.Fatal("NewAPNsProvider modified the caller's http.Client")
	}
}

func TestAPNsDefaultClientBlocksRedirectsAndUsesHTTP2(t *testing.T) {
	key, err := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	p, err := NewAPNsProvider(APNsConfig{KeyPEM: apnsTestKeyPEM(t, key), KeyID: apnsTestKeyID, TeamID: apnsTestTeamID, Topic: apnsTestTopic})
	if err != nil {
		t.Fatal(err)
	}
	if p.productionURL != apnsDefaultProductionURL || p.sandboxURL != apnsDefaultSandboxURL {
		t.Fatalf("default gateways = %s, %s", p.productionURL, p.sandboxURL)
	}
	if p.client.CheckRedirect == nil || !errors.Is(p.client.CheckRedirect(nil, nil), http.ErrUseLastResponse) {
		t.Fatal("default client follows redirects")
	}
	tr, ok := p.client.Transport.(*http.Transport)
	if !ok || !tr.ForceAttemptHTTP2 || tr.TLSClientConfig == nil || tr.TLSClientConfig.MinVersion < tls.VersionTLS12 || tr.MaxIdleConnsPerHost <= 0 {
		t.Fatal("default transport is not HTTP/2 with TLS 1.2+ and pooled connections")
	}
	if p.client.Timeout <= 0 || tr.TLSHandshakeTimeout <= 0 || tr.ResponseHeaderTimeout <= 0 {
		t.Fatal("default client has no timeouts")
	}
}

func TestAPNsMalformedDeviceTokenIsGoneWithoutNetwork(t *testing.T) {
	fx := newAPNsFixture(t, nil)
	for _, tok := range []string{"", "xyz", "../../3/device/abc", "abcd ef", strings.Repeat("a", 201)} {
		out, err := fx.provider.Send(context.Background(), PushTarget{Platform: PushPlatformIOS, Token: tok}, pushTestMessage())
		if out != PushTokenGone || err == nil {
			t.Errorf("Send(malformed token of %d bytes) = %v, %v; want token gone", len(tok), out, err)
		}
		pushAssertNoSecret(t, err, tok)
	}
	if n := len(fx.requests()); n != 0 {
		t.Fatalf("%d requests for malformed tokens", n)
	}
}

func TestAPNsInvalidMessageFailsWithoutNetwork(t *testing.T) {
	fx := newAPNsFixture(t, nil)
	bad := []func(*PushMessage){
		func(m *PushMessage) { m.Kind = "other" },
		func(m *PushMessage) { m.TTL = 0 },
		func(m *PushMessage) { m.CollapseID = strings.Repeat("c", 65) },
		func(m *PushMessage) { b := -1; m.Badge = &b },
		func(m *PushMessage) { m.Body = strings.Repeat("b", 5000) },
	}
	for i, mutate := range bad {
		m := pushTestMessage()
		mutate(&m)
		if out, err := fx.send(t, PushEnvProduction, m); out != PushFailed || err == nil {
			t.Errorf("case %d: Send = %v, %v; want failed", i, out, err)
		}
	}
	if n := len(fx.requests()); n != 0 {
		t.Fatalf("%d requests for invalid messages", n)
	}
}

func TestAPNsHonorsCanceledContext(t *testing.T) {
	fx := newAPNsFixture(t, nil)
	ctx, cancel := context.WithCancel(context.Background())
	cancel()
	out, err := fx.provider.Send(ctx, PushTarget{Token: apnsTestToken}, pushTestMessage())
	if out != PushFailed || !errors.Is(err, context.Canceled) {
		t.Fatalf("Send = %v, %v; want failed with context.Canceled", out, err)
	}
	pushAssertNoSecret(t, err, apnsTestToken)
}

func TestAPNsErrorsNeverContainDeviceTokenOrJWT(t *testing.T) {
	echo := func(_ int, h http.Header) (int, string) {
		// A gateway that echoes the token in its reason must not get it into the error.
		return http.StatusInternalServerError, `{"reason":"` + apnsTestToken + `"}`
	}
	fx := newAPNsFixture(t, echo)
	out, err := fx.send(t, PushEnvProduction, pushTestMessage())
	if out != PushFailed || err == nil {
		t.Fatalf("Send = %v, %v", out, err)
	}
	jwt := strings.TrimPrefix(fx.requests()[0].header.Get("authorization"), "bearer ")
	pushAssertNoSecret(t, err, apnsTestToken, jwt)

	gone := newAPNsFixture(t, func(int, http.Header) (int, string) { return http.StatusGone, `{"reason":"Unregistered"}` })
	_, err = gone.send(t, PushEnvProduction, pushTestMessage())
	pushAssertNoSecret(t, err, apnsTestToken)

	// A transport failure: the request URL (which holds the token) must not reach the error.
	down := newAPNsFixture(t, nil)
	down.srv.Close()
	out, err = down.send(t, PushEnvProduction, pushTestMessage())
	if out != PushFailed || err == nil {
		t.Fatalf("Send to a closed server = %v, %v", out, err)
	}
	pushAssertNoSecret(t, err, apnsTestToken, "/3/device/")
}

func TestNewAPNsProviderRejectsBadConfig(t *testing.T) {
	p256, _ := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	p384, _ := ecdsa.GenerateKey(elliptic.P384(), rand.Reader)
	rsaKey := pushTestRSAKey(t)
	good := apnsTestKeyPEM(t, p256)
	sec1DER, _ := x509.MarshalECPrivateKey(p256)
	sec1 := pem.EncodeToMemory(&pem.Block{Type: "EC PRIVATE KEY", Bytes: sec1DER})
	base := APNsConfig{KeyPEM: good, KeyID: apnsTestKeyID, TeamID: apnsTestTeamID, Topic: apnsTestTopic}
	if _, err := NewAPNsProvider(base); err != nil {
		t.Fatalf("valid config rejected: %v", err)
	}
	cases := map[string]func(*APNsConfig){
		"empty key id":     func(c *APNsConfig) { c.KeyID = "" },
		"key id with dash": func(c *APNsConfig) { c.KeyID = "KEY-123" },
		"long team id":     func(c *APNsConfig) { c.TeamID = strings.Repeat("T", 65) },
		"empty topic":      func(c *APNsConfig) { c.Topic = "" },
		"topic with space": func(c *APNsConfig) { c.Topic = "si.goat app" },
		"no pem":           func(c *APNsConfig) { c.KeyPEM = []byte("not a key") },
		"sec1 pem":         func(c *APNsConfig) { c.KeyPEM = sec1 },
		"p384 key":         func(c *APNsConfig) { c.KeyPEM = apnsTestKeyPEM(t, p384) },
		"rsa key":          func(c *APNsConfig) { c.KeyPEM = apnsTestKeyPEM(t, rsaKey) },
		"corrupt pkcs8": func(c *APNsConfig) {
			c.KeyPEM = pem.EncodeToMemory(&pem.Block{Type: "PRIVATE KEY", Bytes: []byte{1, 2, 3}})
		},
		"http production":  func(c *APNsConfig) { c.ProductionURL = "http://api.push.apple.com" },
		"sandbox userinfo": func(c *APNsConfig) { c.SandboxURL = "https://user:pw@example.com" },
	}
	keyBody := strings.Split(string(good), "\n")[1]
	for name, mutate := range cases {
		c := base
		mutate(&c)
		_, err := NewAPNsProvider(c)
		if err == nil {
			t.Errorf("%s: accepted", name)
			continue
		}
		pushAssertNoSecret(t, err, keyBody, "pw@")
	}
}

func TestLoadAPNsKeyFileIsBounded(t *testing.T) {
	dir := t.TempDir()
	key, _ := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	keyPEM := apnsTestKeyPEM(t, key)
	good := filepath.Join(dir, "AuthKey.p8")
	if err := os.WriteFile(good, keyPEM, 0o600); err != nil {
		t.Fatal(err)
	}
	got, err := LoadAPNsKeyFile(good)
	if err != nil || string(got) != string(keyPEM) {
		t.Fatalf("LoadAPNsKeyFile = %d bytes, %v", len(got), err)
	}
	big := filepath.Join(dir, "big.p8")
	if err := os.WriteFile(big, make([]byte, apnsMaxKeyFile+1), 0o600); err != nil {
		t.Fatal(err)
	}
	if _, err := LoadAPNsKeyFile(big); err == nil {
		t.Fatal("oversized key file accepted")
	}
	if _, err := LoadAPNsKeyFile(filepath.Join(dir, "missing.p8")); err == nil {
		t.Fatal("missing key file accepted")
	}
}

func TestAPNsIncludesOpaqueRoutingAndThreadID(t *testing.T) {
	fx := newAPNsFixture(t, nil)
	badge := 2
	outcome, err := fx.provider.Send(context.Background(), PushTarget{
		Platform:    PushPlatformIOS,
		Environment: PushEnvProduction,
		Token:       apnsTestToken,
	}, PushMessage{
		Kind:          PushKindNeedsYou,
		EventID:       "ev-route-1",
		Title:         pushTitle,
		Body:          pushBodyNeedsYou,
		Badge:         &badge,
		TTL:           time.Minute,
		ThreadID:      "thr_123",
		BotID:         "main",
		EnvironmentID: "node_abc",
	})
	if err != nil || outcome != PushDelivered {
		t.Fatalf("Send = (%v, %v)", outcome, err)
	}
	payload := pushDecodeJSON(t, fx.seen[0].body)
	aps := payload["aps"].(map[string]any)
	if got := aps["thread-id"]; got != "node_abc:thr_123" {
		t.Fatalf("aps.thread-id = %v, want node_abc:thr_123", got)
	}
	if payload["threadId"] != "thr_123" || payload["botId"] != "main" || payload["environmentId"] != "node_abc" {
		t.Fatalf("unexpected routing payload: %v", payload)
	}
}

var pushTestRSAKeyOnce = sync.OnceValues(func() (*rsa.PrivateKey, error) { return rsa.GenerateKey(rand.Reader, 2048) })

// pushTestRSAKey returns one ephemeral RSA-2048 key per test binary run.
func pushTestRSAKey(t *testing.T) *rsa.PrivateKey {
	t.Helper()
	k, err := pushTestRSAKeyOnce()
	if err != nil {
		t.Fatal(err)
	}
	return k
}
