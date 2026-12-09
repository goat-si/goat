package relayserver

import (
	"context"
	"crypto"
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/rand"
	"crypto/rsa"
	"crypto/sha256"
	"crypto/x509"
	"encoding/json"
	"encoding/pem"
	"errors"
	"fmt"
	"io"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"reflect"
	"strings"
	"sync"
	"testing"
	"time"
)

const (
	fcmTestProject = "my-proj"
	fcmTestEmail   = "relay@my-proj.iam.gserviceaccount.com"
	fcmTestKeyID   = "0123456789abcdef0123456789abcdef01234567"
	fcmTestToken   = "dQw4w9WgXcQ:APA91bHun4MxP5egoKMwt2KZFBaFUH-1RYqx_test-registration-token"
	fcmSendPath    = "/v1/projects/" + fcmTestProject + "/messages:send"
)

// fcmTestCredentials builds a service account JSON for key; mutate edits the fields first.
func fcmTestCredentials(t *testing.T, key any, tokenURI string, mutate func(map[string]any)) []byte {
	t.Helper()
	der, err := x509.MarshalPKCS8PrivateKey(key)
	if err != nil {
		t.Fatal(err)
	}
	creds := map[string]any{
		"type":                        "service_account",
		"project_id":                  fcmTestProject,
		"private_key_id":              fcmTestKeyID,
		"private_key":                 string(pem.EncodeToMemory(&pem.Block{Type: "PRIVATE KEY", Bytes: der})),
		"client_email":                fcmTestEmail,
		"client_id":                   "100000000000000000000",
		"auth_uri":                    "https://accounts.google.com/o/oauth2/auth",
		"token_uri":                   tokenURI,
		"auth_provider_x509_cert_url": "https://www.googleapis.com/oauth2/v1/certs",
		"universe_domain":             "googleapis.com",
	}
	if mutate != nil {
		mutate(creds)
	}
	b, err := json.Marshal(creds)
	if err != nil {
		t.Fatal(err)
	}
	return b
}

type fcmSeen struct {
	proto  int
	path   string
	header http.Header
	body   []byte
}

type fcmFixture struct {
	key      *rsa.PrivateKey
	clock    *pushTestClock
	srv      *httptest.Server
	client   *http.Client
	provider *FCMProvider

	mu         sync.Mutex
	oauthCalls int
	problems   []string
	sends      []fcmSeen
	// tokenRespond answers the n-th token request; nil issues ya29.test-<n+1> for an hour.
	tokenRespond func(n int, h http.Header) (int, string)
	sendRespond  func(n int, h http.Header) (int, string)
}

func (fx *fcmFixture) problem(format string, args ...any) {
	fx.mu.Lock()
	fx.problems = append(fx.problems, fmt.Sprintf(format, args...))
	fx.mu.Unlock()
}

// checkAssertion verifies the JWT bearer grant the provider posts to the token endpoint.
func (fx *fcmFixture) checkAssertion(r *http.Request) {
	if r.Method != http.MethodPost || r.Header.Get("content-type") != "application/x-www-form-urlencoded" {
		fx.problem("token request %s with content-type %q", r.Method, r.Header.Get("content-type"))
	}
	if err := r.ParseForm(); err != nil {
		fx.problem("token form: %v", err)
		return
	}
	if got := r.PostForm.Get("grant_type"); got != "urn:ietf:params:oauth:grant-type:jwt-bearer" {
		fx.problem("grant_type = %q", got)
	}
	parts := strings.Split(r.PostForm.Get("assertion"), ".")
	if len(parts) != 3 {
		fx.problem("assertion has %d parts", len(parts))
		return
	}
	sig, err := pushB64.DecodeString(parts[2])
	digest := sha256.Sum256([]byte(parts[0] + "." + parts[1]))
	if err != nil || rsa.VerifyPKCS1v15(&fx.key.PublicKey, crypto.SHA256, digest[:], sig) != nil {
		fx.problem("assertion signature does not verify")
	}
	var header, claims map[string]any
	hb, _ := pushB64.DecodeString(parts[0])
	cb, _ := pushB64.DecodeString(parts[1])
	if json.Unmarshal(hb, &header) != nil || json.Unmarshal(cb, &claims) != nil {
		fx.problem("assertion segments are not JSON")
		return
	}
	if want := (map[string]any{"alg": "RS256", "typ": "JWT", "kid": fcmTestKeyID}); !reflect.DeepEqual(header, want) {
		fx.problem("assertion header = %v", header)
	}
	now := fx.clock.Now().Unix()
	want := map[string]any{
		"iss":   fcmTestEmail,
		"scope": "https://www.googleapis.com/auth/firebase.messaging",
		"aud":   fx.srv.URL + "/token",
		"iat":   float64(now),
		"exp":   float64(now + 3600),
	}
	if !reflect.DeepEqual(claims, want) {
		fx.problem("assertion claims = %v, want %v", claims, want)
	}
}

func newFCMFixture(t *testing.T, sendRespond func(n int, h http.Header) (int, string)) *fcmFixture {
	t.Helper()
	fx := &fcmFixture{key: pushTestRSAKey(t), clock: newPushTestClock(), sendRespond: sendRespond}
	if fx.sendRespond == nil {
		fx.sendRespond = func(int, http.Header) (int, string) {
			return http.StatusOK, `{"name":"projects/my-proj/messages/0:1"}`
		}
	}
	fx.srv = newPushTLSServer(t, http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path == "/token" {
			fx.checkAssertion(r)
			fx.mu.Lock()
			n := fx.oauthCalls
			fx.oauthCalls++
			respond := fx.tokenRespond
			fx.mu.Unlock()
			status, out := http.StatusOK, fmt.Sprintf(`{"access_token":"ya29.test-%d","expires_in":3600,"token_type":"Bearer"}`, n+1)
			if respond != nil {
				status, out = respond(n, w.Header())
			}
			w.Header().Set("content-type", "application/json")
			w.WriteHeader(status)
			_, _ = io.WriteString(w, out)
			return
		}
		body, _ := io.ReadAll(r.Body)
		fx.mu.Lock()
		n := len(fx.sends)
		fx.sends = append(fx.sends, fcmSeen{proto: r.ProtoMajor, path: r.URL.Path, header: r.Header.Clone(), body: body})
		fx.mu.Unlock()
		status, out := fx.sendRespond(n, w.Header())
		w.WriteHeader(status)
		_, _ = io.WriteString(w, out)
	}))
	fx.client = pushTestClient(fx.srv)
	var err error
	fx.provider, err = NewFCMProvider(FCMConfig{
		CredentialsJSON: fcmTestCredentials(t, fx.key, "https://oauth2.googleapis.com/token", nil),
		TokenURL:        fx.srv.URL + "/token",
		SendURL:         fx.srv.URL,
		HTTPClient:      fx.client,
		Now:             fx.clock.Now,
	})
	if err != nil {
		t.Fatalf("NewFCMProvider: %v", err)
	}
	t.Cleanup(func() {
		fx.mu.Lock()
		defer fx.mu.Unlock()
		for _, p := range fx.problems {
			t.Errorf("token endpoint: %s", p)
		}
	})
	return fx
}

func (fx *fcmFixture) send(m PushMessage) (PushOutcome, error) {
	return fx.provider.Send(context.Background(), PushTarget{Platform: PushPlatformAndroid, Token: fcmTestToken}, m)
}

func (fx *fcmFixture) counts() (oauth int, sends []fcmSeen) {
	fx.mu.Lock()
	defer fx.mu.Unlock()
	return fx.oauthCalls, append([]fcmSeen(nil), fx.sends...)
}

func TestFCMSendDeliversWithOAuthAccessToken(t *testing.T) {
	fx := newFCMFixture(t, nil)
	if out, err := fx.send(pushTestMessage()); out != PushDelivered || err != nil {
		t.Fatalf("Send = %v, %v; want delivered", out, err)
	}
	oauth, sends := fx.counts()
	if oauth != 1 || len(sends) != 1 {
		t.Fatalf("oauth calls %d, sends %d; want 1 and 1", oauth, len(sends))
	}
	s := sends[0]
	if s.path != fcmSendPath || s.proto != 2 {
		t.Errorf("send went to %s over HTTP/%d", s.path, s.proto)
	}
	if got := s.header.Get("authorization"); got != "Bearer ya29.test-1" {
		t.Errorf("authorization does not carry the minted access token")
	}
	if ct := s.header.Get("content-type"); !strings.HasPrefix(ct, "application/json") {
		t.Errorf("content-type = %q", ct)
	}
	want := map[string]any{"message": map[string]any{
		"token":        fcmTestToken,
		"notification": map[string]any{"title": "GOAT", "body": "A bot replied"},
		"data":         map[string]any{"v": "1", "kind": PushKindBotReply, "eventId": "evt-123"},
		"android": map[string]any{
			"priority":     "HIGH",
			"ttl":          "3600s",
			"collapse_key": "thread-1",
			"notification": map[string]any{"channel_id": "bot_replies", "notification_count": float64(3), "tag": "thread-1"},
		},
	}}
	if got := pushDecodeJSON(t, s.body); !reflect.DeepEqual(got, want) {
		t.Errorf("body = %v\nwant %v", got, want)
	}
}

func TestFCMNeedsYouChannelAndOptionalFields(t *testing.T) {
	fx := newFCMFixture(t, nil)
	m := pushTestMessage()
	m.Kind, m.Badge, m.CollapseID, m.TTL = PushKindNeedsYou, nil, "", 1500*time.Millisecond
	if out, err := fx.send(m); out != PushDelivered || err != nil {
		t.Fatalf("Send = %v, %v", out, err)
	}
	m.TTL = 60 * 24 * time.Hour
	if out, err := fx.send(m); out != PushDelivered || err != nil {
		t.Fatalf("Send = %v, %v", out, err)
	}
	_, sends := fx.counts()
	for i, wantTTL := range []string{"2s", "2419200s"} {
		msg := pushDecodeJSON(t, sends[i].body)["message"].(map[string]any)
		android := msg["android"].(map[string]any)
		if android["ttl"] != wantTTL {
			t.Errorf("send %d ttl = %v, want %s", i, android["ttl"], wantTTL)
		}
		// Every needs_you has its own collapse key and tray tag, so FCM's default collapsing of
		// notification messages never folds one approval into another.
		if android["collapse_key"] != m.EventID {
			t.Errorf("needs_you collapse_key = %v, want the event id", android["collapse_key"])
		}
		want := map[string]any{"channel_id": "needs_you", "tag": m.EventID}
		if !reflect.DeepEqual(android["notification"], want) {
			t.Errorf("android notification = %v, want %v", android["notification"], want)
		}
		if data := msg["data"].(map[string]any); data["kind"] != PushKindNeedsYou {
			t.Errorf("data kind = %v", data["kind"])
		}
	}
}

func TestFCMAccessTokenCachedAndRefreshed(t *testing.T) {
	fx := newFCMFixture(t, nil)
	for i := 0; i < 5; i++ {
		if out, err := fx.send(pushTestMessage()); out != PushDelivered || err != nil {
			t.Fatalf("Send %d = %v, %v", i, out, err)
		}
	}
	fx.clock.Advance(54 * time.Minute)
	if out, err := fx.send(pushTestMessage()); out != PushDelivered || err != nil {
		t.Fatalf("Send at 54m = %v, %v", out, err)
	}
	if oauth, sends := fx.counts(); oauth != 1 || len(sends) != 6 {
		t.Fatalf("oauth calls %d for %d sends; want 1", oauth, len(sends))
	}
	fx.clock.Advance(2 * time.Minute) // past expires_in - 5m
	if out, err := fx.send(pushTestMessage()); out != PushDelivered || err != nil {
		t.Fatalf("Send at 56m = %v, %v", out, err)
	}
	oauth, sends := fx.counts()
	if oauth != 2 {
		t.Fatalf("oauth calls %d after expiry; want 2", oauth)
	}
	if got := sends[len(sends)-1].header.Get("authorization"); got != "Bearer ya29.test-2" {
		t.Fatal("send after expiry did not use the new access token")
	}
}

func TestFCMConcurrentSendsShareOneTokenFetch(t *testing.T) {
	fx := newFCMFixture(t, nil)
	var wg sync.WaitGroup
	errs := make(chan error, 16)
	for i := 0; i < 16; i++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			if out, err := fx.send(pushTestMessage()); out != PushDelivered {
				errs <- fmt.Errorf("Send = %v, %v", out, err)
			}
		}()
	}
	wg.Wait()
	close(errs)
	for err := range errs {
		t.Error(err)
	}
	if oauth, sends := fx.counts(); oauth != 1 || len(sends) != 16 {
		t.Fatalf("oauth calls %d for %d concurrent sends; want 1", oauth, len(sends))
	}
}

func TestFCMUnauthorizedRefreshesAndRetriesOnce(t *testing.T) {
	fx := newFCMFixture(t, func(n int, _ http.Header) (int, string) {
		if n == 0 {
			return http.StatusUnauthorized, `{"error":{"code":401,"status":"UNAUTHENTICATED"}}`
		}
		return http.StatusOK, "{}"
	})
	if out, err := fx.send(pushTestMessage()); out != PushDelivered || err != nil {
		t.Fatalf("Send = %v, %v; want delivered after one refresh", out, err)
	}
	oauth, sends := fx.counts()
	if oauth != 2 || len(sends) != 2 {
		t.Fatalf("oauth calls %d, sends %d; want 2 and 2", oauth, len(sends))
	}
	if sends[0].header.Get("authorization") != "Bearer ya29.test-1" || sends[1].header.Get("authorization") != "Bearer ya29.test-2" {
		t.Fatal("retry did not use a freshly minted access token")
	}

	always := newFCMFixture(t, func(int, http.Header) (int, string) {
		return http.StatusUnauthorized, `{"error":{"code":401,"status":"UNAUTHENTICATED"}}`
	})
	out, err := always.send(pushTestMessage())
	if out != PushFailed || err == nil || !strings.Contains(err.Error(), "401") {
		t.Fatalf("Send = %v, %v; want failed naming 401", out, err)
	}
	if oauth, sends := always.counts(); oauth != 2 || len(sends) != 2 {
		t.Fatalf("oauth calls %d, sends %d; want exactly one retry", oauth, len(sends))
	}
}

func TestFCMGatewayOutcomes(t *testing.T) {
	unregistered := `{"error":{"code":400,"message":"Requested entity was not found.","status":"INVALID_ARGUMENT","details":[{"@type":"type.googleapis.com/google.firebase.fcm.v1.FcmError","errorCode":"UNREGISTERED"}]}}`
	cases := []struct {
		name   string
		status int
		body   string
		want   PushOutcome
		code   string
	}{
		// A 404 without UNREGISTERED (wrong project, wrong endpoint) is not a dead token.
		{"404", http.StatusNotFound, `{"error":{"code":404,"status":"NOT_FOUND"}}`, PushFailed, "NOT_FOUND"},
		{"404 no body", http.StatusNotFound, "", PushFailed, "unknown"},
		{"400 UNREGISTERED", http.StatusBadRequest, unregistered, PushTokenGone, "UNREGISTERED"},
		{"400 INVALID_ARGUMENT", http.StatusBadRequest, `{"error":{"code":400,"status":"INVALID_ARGUMENT","details":[{"errorCode":"INVALID_ARGUMENT"}]}}`, PushFailed, "INVALID_ARGUMENT"},
		{"403 SENDER_ID_MISMATCH", http.StatusForbidden, `{"error":{"code":403,"status":"PERMISSION_DENIED","details":[{"errorCode":"SENDER_ID_MISMATCH"}]}}`, PushFailed, "SENDER_ID_MISMATCH"},
		{"429", http.StatusTooManyRequests, `{"error":{"code":429,"status":"RESOURCE_EXHAUSTED","details":[{"errorCode":"QUOTA_EXCEEDED"}]}}`, PushFailed, "QUOTA_EXCEEDED"},
		{"500", http.StatusInternalServerError, `{"error":{"code":500,"status":"INTERNAL"}}`, PushFailed, "INTERNAL"},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			fx := newFCMFixture(t, func(int, http.Header) (int, string) { return tc.status, tc.body })
			out, err := fx.send(pushTestMessage())
			if out != tc.want || err == nil {
				t.Fatalf("Send = %v, %v; want %v with an error", out, err, tc.want)
			}
			if want := fmt.Sprintf("status %d %s", tc.status, tc.code); !strings.Contains(err.Error(), want) {
				t.Errorf("error %q, want it to name %q", err, want)
			}
			if strings.Contains(err.Error(), "Requested entity") {
				t.Errorf("error carries gateway free text: %q", err)
			}
		})
	}
}

func TestFCMNeverContactsCredentialsTokenURI(t *testing.T) {
	evil, hits := newPushCountingServer(t)
	fx := newFCMFixture(t, nil)
	p, err := NewFCMProvider(FCMConfig{
		CredentialsJSON: fcmTestCredentials(t, fx.key, evil.URL+"/token", nil),
		TokenURL:        fx.srv.URL + "/token",
		SendURL:         fx.srv.URL,
		HTTPClient:      fx.client,
		Now:             fx.clock.Now,
	})
	if err != nil {
		t.Fatal(err)
	}
	if out, err := p.Send(context.Background(), PushTarget{Token: fcmTestToken}, pushTestMessage()); out != PushDelivered || err != nil {
		t.Fatalf("Send = %v, %v", out, err)
	}
	if n := hits.Load(); n != 0 {
		t.Fatalf("credentials token_uri was contacted %d times", n)
	}
	if oauth, _ := fx.counts(); oauth != 1 {
		t.Fatalf("configured token URL got %d calls, want 1", oauth)
	}
	// Without a TokenURL the default Google endpoint is used, never token_uri.
	d, err := NewFCMProvider(FCMConfig{CredentialsJSON: fcmTestCredentials(t, fx.key, evil.URL+"/token", nil)})
	if err != nil {
		t.Fatal(err)
	}
	if d.tokenURL != fcmDefaultTokenURL || d.sendURL != fcmDefaultSendURL+fcmSendPath {
		t.Fatalf("defaults = %s, %s", d.tokenURL, d.sendURL)
	}
	if d.client.CheckRedirect == nil || !errors.Is(d.client.CheckRedirect(nil, nil), http.ErrUseLastResponse) {
		t.Fatal("default client follows redirects")
	}
}

func TestFCMRedirectIsNotFollowed(t *testing.T) {
	target, hits := newPushCountingServer(t)
	fx := newFCMFixture(t, func(_ int, h http.Header) (int, string) {
		h.Set("Location", target.URL+fcmSendPath)
		return http.StatusTemporaryRedirect, ""
	})
	out, err := fx.send(pushTestMessage())
	if out != PushFailed || err == nil || !strings.Contains(err.Error(), "307") {
		t.Fatalf("Send = %v, %v; want failed naming 307", out, err)
	}

	tok := newFCMFixture(t, nil)
	tok.tokenRespond = func(_ int, h http.Header) (int, string) {
		h.Set("Location", target.URL+"/token")
		return http.StatusFound, ""
	}
	out, err = tok.send(pushTestMessage())
	if out != PushFailed || err == nil || !strings.Contains(err.Error(), "oauth: status 302") {
		t.Fatalf("Send = %v, %v; want failed naming the oauth 302", out, err)
	}
	if _, sends := tok.counts(); len(sends) != 0 {
		t.Fatal("sent without an access token")
	}
	if n := hits.Load(); n != 0 {
		t.Fatalf("redirect target got %d requests", n)
	}
	if fx.client.CheckRedirect != nil {
		t.Fatal("NewFCMProvider modified the caller's http.Client")
	}
}

func TestFCMRejectsBadTokenResponses(t *testing.T) {
	cases := map[string]string{
		"not bearer":     `{"access_token":"ya29.x","expires_in":3600,"token_type":"MAC"}`,
		"empty token":    `{"access_token":"","expires_in":3600,"token_type":"Bearer"}`,
		"token with sp":  `{"access_token":"ya29 x","expires_in":3600,"token_type":"Bearer"}`,
		"zero expiry":    `{"access_token":"ya29.x","expires_in":0,"token_type":"Bearer"}`,
		"not json":       `ya29.x`,
		"invalid_grant":  `{"error":"invalid_grant","error_description":"Invalid JWT Signature."}`,
		"oversize token": `{"access_token":"` + strings.Repeat("a", 5000) + `","expires_in":3600,"token_type":"Bearer"}`,
	}
	for name, body := range cases {
		t.Run(name, func(t *testing.T) {
			fx := newFCMFixture(t, nil)
			status := http.StatusOK
			if name == "invalid_grant" {
				status = http.StatusBadRequest
			}
			fx.tokenRespond = func(int, http.Header) (int, string) { return status, body }
			out, err := fx.send(pushTestMessage())
			if out != PushFailed || err == nil {
				t.Fatalf("Send = %v, %v; want failed", out, err)
			}
			if _, sends := fx.counts(); len(sends) != 0 {
				t.Fatal("sent with a rejected access token")
			}
			pushAssertNoSecret(t, err, "ya29", "Invalid JWT")
		})
	}
}

func TestFCMMalformedRegistrationTokenIsGoneWithoutNetwork(t *testing.T) {
	fx := newFCMFixture(t, nil)
	for _, tok := range []string{"", "has space", "tab\there", strings.Repeat("a", 4097)} {
		out, err := fx.provider.Send(context.Background(), PushTarget{Token: tok}, pushTestMessage())
		if out != PushTokenGone || err == nil {
			t.Errorf("Send(malformed token of %d bytes) = %v, %v; want token gone", len(tok), out, err)
		}
	}
	m := pushTestMessage()
	m.Kind = "other"
	if out, err := fx.send(m); out != PushFailed || err == nil {
		t.Errorf("Send(unknown kind) = %v, %v; want failed", out, err)
	}
	if oauth, sends := fx.counts(); oauth != 0 || len(sends) != 0 {
		t.Fatalf("network used for invalid input: %d oauth, %d sends", oauth, len(sends))
	}
}

func TestFCMHonorsCanceledContext(t *testing.T) {
	fx := newFCMFixture(t, nil)
	ctx, cancel := context.WithCancel(context.Background())
	cancel()
	out, err := fx.provider.Send(ctx, PushTarget{Token: fcmTestToken}, pushTestMessage())
	if out != PushFailed || !errors.Is(err, context.Canceled) {
		t.Fatalf("Send = %v, %v; want failed with context.Canceled", out, err)
	}
}

func TestFCMErrorsNeverContainTokensOrPayload(t *testing.T) {
	leaky := `{"error":{"code":400,"message":"bad token ` + fcmTestToken + `","status":"INVALID_ARGUMENT","details":[{"errorCode":"` + fcmTestToken + `"}]}}`
	fx := newFCMFixture(t, func(int, http.Header) (int, string) { return http.StatusBadRequest, leaky })
	out, err := fx.send(pushTestMessage())
	if out != PushFailed || err == nil {
		t.Fatalf("Send = %v, %v", out, err)
	}
	pushAssertNoSecret(t, err, fcmTestToken, "ya29", "A bot replied", "evt-123")

	// Transport failure on the send after a token was minted.
	down := newFCMFixture(t, nil)
	if out, err := down.send(pushTestMessage()); out != PushDelivered || err != nil {
		t.Fatalf("warm-up Send = %v, %v", out, err)
	}
	down.srv.Close()
	out, err = down.send(pushTestMessage())
	if out != PushFailed || err == nil {
		t.Fatalf("Send to a closed server = %v, %v", out, err)
	}
	pushAssertNoSecret(t, err, fcmTestToken, "ya29", "A bot replied")
}

func TestNewFCMProviderValidation(t *testing.T) {
	key := pushTestRSAKey(t)
	good := fcmTestCredentials(t, key, "", nil)
	keyLine := strings.Split(string(pem.EncodeToMemory(&pem.Block{Type: "X", Bytes: x509.MarshalPKCS1PrivateKey(key)})), "\n")[1]

	override, err := NewFCMProvider(FCMConfig{CredentialsJSON: good, ProjectID: "other-proj"})
	if err != nil || !strings.Contains(override.sendURL, "/v1/projects/other-proj/messages:send") {
		t.Fatalf("ProjectID override: %v", err)
	}
	pkcs1 := fcmTestCredentials(t, key, "", func(m map[string]any) {
		m["private_key"] = string(pem.EncodeToMemory(&pem.Block{Type: "RSA PRIVATE KEY", Bytes: x509.MarshalPKCS1PrivateKey(key)}))
	})
	if _, err := NewFCMProvider(FCMConfig{CredentialsJSON: pkcs1}); err != nil {
		t.Fatalf("PKCS#1 key rejected: %v", err)
	}
	badProjectFixed := fcmTestCredentials(t, key, "", func(m map[string]any) { m["project_id"] = "Bad_Project" })
	if _, err := NewFCMProvider(FCMConfig{CredentialsJSON: badProjectFixed, ProjectID: "fixed-proj"}); err != nil {
		t.Fatalf("override did not replace an invalid project_id: %v", err)
	}

	small, err := rsa.GenerateKey(rand.Reader, 1024)
	if err != nil {
		t.Fatal(err)
	}
	ecKey, _ := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	cases := map[string]FCMConfig{
		"not json":         {CredentialsJSON: []byte("{not json")},
		"empty":            {},
		"wrong type":       {CredentialsJSON: fcmTestCredentials(t, key, "", func(m map[string]any) { m["type"] = "authorized_user" })},
		"no email":         {CredentialsJSON: fcmTestCredentials(t, key, "", func(m map[string]any) { delete(m, "client_email") })},
		"bad email":        {CredentialsJSON: fcmTestCredentials(t, key, "", func(m map[string]any) { m["client_email"] = "a b@c" })},
		"no key":           {CredentialsJSON: fcmTestCredentials(t, key, "", func(m map[string]any) { m["private_key"] = "" })},
		"ec key":           {CredentialsJSON: fcmTestCredentials(t, ecKey, "", nil)},
		"1024-bit key":     {CredentialsJSON: fcmTestCredentials(t, small, "", nil)},
		"bad project":      {CredentialsJSON: fcmTestCredentials(t, key, "", func(m map[string]any) { m["project_id"] = "Bad_Project" })},
		"bad override":     {CredentialsJSON: good, ProjectID: "../other"},
		"no project":       {CredentialsJSON: fcmTestCredentials(t, key, "", func(m map[string]any) { delete(m, "project_id") })},
		"http token url":   {CredentialsJSON: good, TokenURL: "http://oauth2.googleapis.com/token"},
		"send url query":   {CredentialsJSON: good, SendURL: "https://fcm.googleapis.com?x=1"},
		"oversize content": {CredentialsJSON: make([]byte, fcmMaxCredentialsFile+1)},
	}
	for name, c := range cases {
		_, err := NewFCMProvider(c)
		if err == nil {
			t.Errorf("%s: accepted", name)
			continue
		}
		pushAssertNoSecret(t, err, keyLine, "PRIVATE KEY-----")
	}
}

func TestLoadFCMCredentialsFileIsBounded(t *testing.T) {
	dir := t.TempDir()
	creds := fcmTestCredentials(t, pushTestRSAKey(t), "", nil)
	good := filepath.Join(dir, "sa.json")
	if err := os.WriteFile(good, creds, 0o600); err != nil {
		t.Fatal(err)
	}
	got, err := LoadFCMCredentialsFile(good)
	if err != nil || string(got) != string(creds) {
		t.Fatalf("LoadFCMCredentialsFile = %d bytes, %v", len(got), err)
	}
	big := filepath.Join(dir, "big.json")
	if err := os.WriteFile(big, make([]byte, fcmMaxCredentialsFile+1), 0o600); err != nil {
		t.Fatal(err)
	}
	if _, err := LoadFCMCredentialsFile(big); err == nil {
		t.Fatal("oversized credentials file accepted")
	}
}

func TestFCMIncludesOpaqueRoutingInData(t *testing.T) {
	fx := newFCMFixture(t, nil)
	badge := 5
	outcome, err := fx.provider.Send(context.Background(), PushTarget{
		Platform:    PushPlatformAndroid,
		Environment: PushEnvProduction,
		Token:       fcmTestToken,
	}, PushMessage{
		Kind:          PushKindBotReply,
		EventID:       "ev-fcm-1",
		Title:         pushTitle,
		Body:          pushBodyBotReply,
		Badge:         &badge,
		TTL:           time.Minute,
		CollapseID:    pushCollapseReply,
		ThreadID:      "thr_456",
		BotID:         "main",
		EnvironmentID: "node_xyz",
	})
	if err != nil || outcome != PushDelivered {
		t.Fatalf("Send = (%v, %v)", outcome, err)
	}
	payload := pushDecodeJSON(t, fx.sends[0].body)
	msg := payload["message"].(map[string]any)
	data := msg["data"].(map[string]any)
	if data["threadId"] != "thr_456" || data["botId"] != "main" || data["environmentId"] != "node_xyz" {
		t.Fatalf("unexpected fcm data: %v", data)
	}
}
