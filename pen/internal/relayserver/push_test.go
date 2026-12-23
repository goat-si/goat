package relayserver_test

import (
	"bytes"
	"context"
	"crypto/ed25519"
	"crypto/rand"
	"encoding/json"
	"io"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"runtime"
	"strconv"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/relayserver"
)

const pushWait = 10 * time.Second

type sentPush struct {
	target relayserver.PushTarget
	msg    relayserver.PushMessage
}

// fakeProvider records every Send and answers with outcome.
type fakeProvider struct {
	mu      sync.Mutex
	outcome relayserver.PushOutcome
	sent    chan sentPush
}

func newFakeProvider() *fakeProvider { return &fakeProvider{sent: make(chan sentPush, 1024)} }

func (f *fakeProvider) Send(ctx context.Context, t relayserver.PushTarget, m relayserver.PushMessage) (relayserver.PushOutcome, error) {
	f.mu.Lock()
	out := f.outcome
	f.mu.Unlock()
	f.sent <- sentPush{t, m}
	return out, nil
}

func (f *fakeProvider) next(t *testing.T) sentPush {
	t.Helper()
	select {
	case s := <-f.sent:
		return s
	case <-time.After(pushWait):
		t.Fatal("no push sent")
		return sentPush{}
	}
}

func (f *fakeProvider) none(t *testing.T) {
	t.Helper()
	select {
	case s := <-f.sent:
		t.Fatalf("unexpected push sent: kind=%s", s.msg.Kind)
	default:
	}
}

type pushEnv struct {
	t       *testing.T
	rs      *relayserver.Server
	push    *relayserver.PushService
	url     string
	entPriv ed25519.PrivateKey
	ios     *fakeProvider
	android *fakeProvider
}

func newPushEnv(t *testing.T, c relayserver.PushConfig, multiTenant bool) *pushEnv {
	t.Helper()
	entPub, entPriv, err := ed25519.GenerateKey(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	e := &pushEnv{t: t, entPriv: entPriv, ios: newFakeProvider(), android: newFakeProvider()}
	if c.Providers == nil {
		c.Providers = map[string]relayserver.PushProvider{relayserver.PushPlatformIOS: e.ios, relayserver.PushPlatformAndroid: e.android}
	}
	e.push, err = relayserver.NewPushService(c)
	if err != nil {
		t.Fatal(err)
	}
	e.rs = relayserver.New(relayserver.DefaultLimits())
	e.rs.Entitlements = &relayserver.EntitlementVerifier{Keys: map[string]ed25519.PublicKey{"k1": entPub}}
	e.rs.RequireEntitlement = multiTenant
	e.rs.Push = e.push
	srv := httptest.NewServer(e.rs)
	e.url = srv.URL
	t.Cleanup(func() {
		srv.Close()
		e.rs.Close()
		e.push.Close()
	})
	return e
}

func (e *pushEnv) ent(account, nodeID string, scopes ...string) string {
	e.t.Helper()
	tok, err := relayserver.SignEntitlement(e.entPriv, "k1", relayserver.Entitlement{AccountID: account, Tier: "pro",
		RelayAllowed: true, NodeID: nodeID, Scopes: scopes, ExpiresAt: time.Now().Add(time.Hour).Unix()})
	if err != nil {
		e.t.Fatal(err)
	}
	return tok
}

func newIdent(t *testing.T) *ident.Identity {
	t.Helper()
	id, err := ident.Generate(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	return id
}

type regReq struct {
	DeviceID    string `json:"deviceId"`
	AccountID   string `json:"accountId"`
	Platform    string `json:"platform"`
	PushToken   string `json:"pushToken"`
	Environment string `json:"environment"`
	SignPub     string `json:"signPub"`
	NoisePub    string `json:"noisePub"`
	TS          int64  `json:"ts"`
	Proof       string `json:"proof"`
}

func signedReg(id *ident.Identity, account, device, platform, token, env string, ts int64) regReq {
	sig := ed25519.Sign(id.SignPriv, relayserver.PushRegisterMessage(device, account, platform, token, env, ts))
	return regReq{DeviceID: device, AccountID: account, Platform: platform, PushToken: token, Environment: env,
		SignPub: ident.B64.EncodeToString(id.SignPub), NoisePub: ident.B64.EncodeToString(id.NoisePub), TS: ts,
		Proof: ident.B64.EncodeToString(sig)}
}

func (e *pushEnv) do(method, path string, body []byte, hdr map[string]string) (int, string) {
	e.t.Helper()
	req, err := http.NewRequest(method, e.url+path, bytes.NewReader(body))
	if err != nil {
		e.t.Fatal(err)
	}
	for k, v := range hdr {
		req.Header.Set(k, v)
	}
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		e.t.Fatal(err)
	}
	defer resp.Body.Close()
	b, _ := io.ReadAll(resp.Body)
	return resp.StatusCode, string(b)
}

func (e *pushEnv) putRaw(device string, body []byte, ent string) (int, string) {
	h := map[string]string{"Content-Type": "application/json"}
	if ent != "" {
		h["Authorization"] = "Bearer " + ent
	}
	return e.do(http.MethodPut, "/v1/push/devices/"+device, body, h)
}

func (e *pushEnv) put(r regReq, ent string) (int, string) {
	b, _ := json.Marshal(r)
	return e.putRaw(r.DeviceID, b, ent)
}

func (e *pushEnv) del(id *ident.Identity, account, device string, ts int64, ent string) (int, string) {
	sig := ed25519.Sign(id.SignPriv, relayserver.PushUnregisterMessage(device, account, ts))
	h := map[string]string{"X-Pen-Account-Id": account, "X-Pen-Timestamp": strconv.FormatInt(ts, 10),
		"X-Pen-Signature": ident.B64.EncodeToString(sig), "X-Pen-Sign-Pub": ident.B64.EncodeToString(id.SignPub)}
	if ent != "" {
		h["Authorization"] = "Bearer " + ent
	}
	return e.do(http.MethodDelete, "/v1/push/devices/"+device, nil, h)
}

func signedNotify(host *ident.Identity, account, event, kind string, targets []string, ttl, badge *int, ts int64) relayserver.PushNotifyRequest {
	sig := ed25519.Sign(host.SignPriv, relayserver.PushNotifyMessage(account, event, kind, targets, ttl, badge, ts))
	return relayserver.PushNotifyRequest{AccountID: account, EventID: event, Kind: kind, TargetDeviceIDs: targets, TTLSec: ttl,
		BadgeHint: badge, TsMs: ts, PubKey: ident.B64.EncodeToString(host.SignPub), Signature: ident.B64.EncodeToString(sig)}
}

func (e *pushEnv) notifyRaw(body []byte, ent string) (int, string) {
	h := map[string]string{"Content-Type": "application/json"}
	if ent != "" {
		h["Authorization"] = "Bearer " + ent
	}
	return e.do(http.MethodPost, "/v1/push/notify", body, h)
}

func (e *pushEnv) notify(q relayserver.PushNotifyRequest, ent string) (int, relayserver.PushNotifyResult) {
	e.t.Helper()
	b, _ := json.Marshal(q)
	code, body := e.notifyRaw(b, ent)
	var res relayserver.PushNotifyResult
	if code == http.StatusAccepted {
		if err := json.Unmarshal([]byte(body), &res); err != nil {
			e.t.Fatalf("notify result: %v", err)
		}
	}
	return code, res
}

const (
	acct     = "acct_push_1"
	iosToken = "a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90"
)

func now() int64 { return time.Now().UnixMilli() }

func TestPushRegisterOwnershipReplayAndUnregister(t *testing.T) {
	e := newPushEnv(t, relayserver.PushConfig{}, false)
	phone, thief := newIdent(t), newIdent(t)
	ent := e.ent(acct, "", "client")
	ts := now()
	r := signedReg(phone, acct, "dev-1", "ios", iosToken, "production", ts)
	if code, body := e.put(r, ent); code != 200 || !strings.Contains(body, `"registered":true`) {
		t.Fatalf("register: %d %s", code, body)
	}
	// The same signed request again is a replay.
	if code, _ := e.put(r, ent); code != http.StatusConflict {
		t.Fatalf("replayed register: %d, want 409", code)
	}
	// Another key holding a valid entitlement for the same account cannot take the device over.
	if code, _ := e.put(signedReg(thief, acct, "dev-1", "ios", strings.Repeat("ff", 32), "production", ts+5), e.ent(acct, "", "client")); code != http.StatusForbidden {
		t.Fatalf("hijack register: %d, want 403", code)
	}
	if code, _ := e.del(thief, acct, "dev-1", ts+6, ent); code != http.StatusForbidden {
		t.Fatalf("hijack delete: %d, want 403", code)
	}
	// The owner refreshes with a newer timestamp.
	if code, _ := e.put(signedReg(phone, acct, "dev-1", "ios", iosToken, "sandbox", ts+10), ent); code != 200 {
		t.Fatalf("refresh: %d", code)
	}
	if code, _ := e.del(phone, acct, "dev-1", ts+10, ent); code != http.StatusConflict {
		t.Fatalf("unregister with old ts: %d, want 409", code)
	}
	if code, _ := e.del(phone, acct, "dev-1", ts+20, ent); code != http.StatusNoContent {
		t.Fatalf("unregister: %d", code)
	}
	if code, _ := e.del(phone, acct, "dev-1", ts+30, ent); code != http.StatusNotFound {
		t.Fatalf("second unregister: %d, want 404", code)
	}
	// A register signed before the delete cannot be replayed to bring the device back.
	if code, _ := e.put(signedReg(phone, acct, "dev-1", "ios", iosToken, "sandbox", ts+10), ent); code != http.StatusConflict {
		t.Fatalf("replay after delete: %d, want 409", code)
	}
	if code, _ := e.put(signedReg(phone, acct, "dev-1", "ios", iosToken, "sandbox", ts+40), ent); code != 200 {
		t.Fatalf("fresh register after delete: %d", code)
	}
}

func TestPushRegisterRejectsBadRequests(t *testing.T) {
	e := newPushEnv(t, relayserver.PushConfig{}, false)
	phone := newIdent(t)
	ent := e.ent(acct, "", "client")
	good := signedReg(phone, acct, "dev-1", "ios", iosToken, "production", now())

	stale := signedReg(phone, acct, "dev-1", "ios", iosToken, "production", now()-6*60*1000)
	future := signedReg(phone, acct, "dev-1", "ios", iosToken, "production", now()+6*60*1000)
	badSig := good
	badSig.PushToken = strings.Repeat("ee", 32) // signed over another token
	otherAcct := good
	otherAcct.AccountID = "acct_other"
	mismatch := good
	mismatch.DeviceID = "dev-2"
	badPlatform := signedReg(phone, acct, "dev-1", "windows", iosToken, "production", now())
	badToken := signedReg(phone, acct, "dev-1", "ios", "tok en", "production", now())
	for name, tc := range map[string]struct {
		r    regReq
		ent  string
		want int
	}{
		"stale ts":            {stale, ent, 401},
		"future ts":           {future, ent, 401},
		"bad signature":       {badSig, ent, 401},
		"no entitlement":      {good, "", 401},
		"account mismatch":    {otherAcct, ent, 401}, // signed over acct: the signature no longer verifies
		"path/body mismatch":  {mismatch, ent, 400},
		"bad platform":        {badPlatform, ent, 400},
		"bad token charset":   {badToken, ent, 400},
		"wrong account ent":   {good, e.ent("acct_else", "", "client"), 403},
		"wrong node ent":      {good, e.ent(acct, newIdent(t).NodeID(), "client"), 403},
		"expired entitlement": {good, "garbage.token.value", 403},
	} {
		var code int
		var body string
		if name == "path/body mismatch" {
			b, _ := json.Marshal(tc.r)
			code, body = e.putRaw("dev-1", b, tc.ent)
		} else {
			code, body = e.put(tc.r, tc.ent)
		}
		if code != tc.want {
			t.Errorf("%s: got %d %q, want %d", name, code, strings.TrimSpace(body), tc.want)
		}
	}
	// Strict JSON: unknown, case-variant and duplicate members, trailing data, oversize bodies.
	b, _ := json.Marshal(good)
	for name, raw := range map[string]string{
		"unknown member": strings.Replace(string(b), `{"deviceId"`, `{"body":"hello","deviceId"`, 1),
		"case variant":   strings.Replace(string(b), `"pushToken"`, `"PushToken"`, 1),
		"duplicate":      strings.Replace(string(b), `{"deviceId":"dev-1"`, `{"deviceId":"dev-1","deviceId":"dev-1"`, 1),
		"trailing":       string(b) + "{}",
	} {
		if code, _ := e.putRaw("dev-1", []byte(raw), ent); code != 400 {
			t.Errorf("%s: %d, want 400", name, code)
		}
	}
	if code, _ := e.putRaw("dev-1", bytes.Repeat([]byte(" "), 5<<10), ent); code != http.StatusRequestEntityTooLarge {
		t.Errorf("oversize: %d, want 413", code)
	}
	if code, _ := e.putRaw("..", b, ent); code != 400 && code != 404 {
		t.Errorf("bad device id: %d", code)
	}
	if st := e.push.Stats(); st.Registered != 0 {
		t.Fatalf("a refused request registered a device: %+v", st)
	}
}

func TestPushDisabledWithoutServiceOrVerifier(t *testing.T) {
	rs := relayserver.New(relayserver.DefaultLimits())
	srv := httptest.NewServer(rs)
	defer srv.Close()
	defer rs.Close()
	resp, err := http.Post(srv.URL+"/v1/push/notify", "application/json", strings.NewReader("{}"))
	if err != nil {
		t.Fatal(err)
	}
	resp.Body.Close()
	if resp.StatusCode != http.StatusNotFound {
		t.Fatalf("push without a service: %d, want 404", resp.StatusCode)
	}

	// A push service without an entitlement verifier refuses everything.
	e := newPushEnv(t, relayserver.PushConfig{}, false)
	e.rs.Entitlements = nil
	phone := newIdent(t)
	if code, _ := e.put(signedReg(phone, acct, "dev-1", "ios", iosToken, "production", now()), "x.y.z"); code != http.StatusForbidden {
		t.Fatalf("register without verifier: %d, want 403", code)
	}
}

func registerDevice(t *testing.T, e *pushEnv, phone *ident.Identity, device, platform, token string) {
	t.Helper()
	if code, body := e.put(signedReg(phone, acct, device, platform, token, "production", now()), e.ent(acct, "", "client")); code != 200 {
		t.Fatalf("register %s: %d %s", device, code, body)
	}
}

func TestPushNotifyAuthorization(t *testing.T) {
	e := newPushEnv(t, relayserver.PushConfig{}, true) // multi-tenant: explicit scopes enforced
	phone, host := newIdent(t), newIdent(t)
	registerDevice(t, e, phone, "dev-1", "ios", iosToken)
	hostEnt := e.ent(acct, host.NodeID(), "uplink", "control")
	q := signedNotify(host, acct, "ev-1", relayserver.PushKindNeedsYou, nil, nil, nil, now())

	if code, _ := e.notify(q, ""); code != http.StatusUnauthorized {
		t.Fatalf("no entitlement: %d", code)
	}
	// A phone-scoped token cannot ring the doorbell, even signed by the phone.
	pq := signedNotify(phone, acct, "ev-1", relayserver.PushKindNeedsYou, nil, nil, nil, now())
	if code, _ := e.notify(pq, e.ent(acct, phone.NodeID(), "client", "control")); code != http.StatusForbidden {
		t.Fatalf("phone scope: %d, want 403", code)
	}
	// A host entitlement for another node: the signer is not the entitled host.
	if code, _ := e.notify(q, e.ent(acct, newIdent(t).NodeID(), "uplink")); code != http.StatusForbidden {
		t.Fatalf("node mismatch: %d, want 403", code)
	}
	// A host entitlement without nodeId.
	if code, _ := e.notify(q, e.ent(acct, "", "uplink")); code != http.StatusForbidden {
		t.Fatalf("no node id: %d, want 403", code)
	}
	// Another account's host cannot ring this account.
	other := signedNotify(host, acct, "ev-1", relayserver.PushKindNeedsYou, nil, nil, nil, now())
	if code, _ := e.notify(other, e.ent("acct_else", host.NodeID(), "uplink")); code != http.StatusForbidden {
		t.Fatalf("other account: %d, want 403", code)
	}
	// Tampered fields break the signature.
	tampered := q
	tampered.Kind = relayserver.PushKindBotReply
	if code, _ := e.notify(tampered, hostEnt); code != http.StatusUnauthorized {
		t.Fatalf("tampered: %d, want 401", code)
	}
	stale := signedNotify(host, acct, "ev-1", relayserver.PushKindNeedsYou, nil, nil, nil, now()-6*60*1000)
	if code, _ := e.notify(stale, hostEnt); code != http.StatusUnauthorized {
		t.Fatalf("stale: %d, want 401", code)
	}
	e.ios.none(t)

	// Content fields are refused outright: the relay never accepts chat text, bot names or args.
	b, _ := json.Marshal(q)
	for _, extra := range []string{`"body":"secret reply"`, `"botName":"x"`, `"title":"x"`, `"args":{}`, `"data":{}`} {
		raw := strings.Replace(string(b), `{"accountId"`, "{"+extra+`,"accountId"`, 1)
		if code, _ := e.notifyRaw([]byte(raw), hostEnt); code != http.StatusBadRequest {
			t.Fatalf("content member %s: %d, want 400", extra, code)
		}
	}
	if code, _ := e.notifyRaw(bytes.Repeat([]byte(" "), 65<<10), hostEnt); code != http.StatusRequestEntityTooLarge {
		t.Fatalf("oversize notify: %d", code)
	}
	bad := func(mut func(*relayserver.PushNotifyRequest)) relayserver.PushNotifyRequest {
		r := relayserver.PushNotifyRequest{AccountID: acct, EventID: "ev-2", Kind: relayserver.PushKindNeedsYou, TsMs: now()}
		mut(&r)
		return signedNotify(host, r.AccountID, r.EventID, r.Kind, r.TargetDeviceIDs, r.TTLSec, r.BadgeHint, r.TsMs)
	}
	big, neg, zero := 2_000_000, -1, 0
	longTTL := 7200
	for name, r := range map[string]relayserver.PushNotifyRequest{
		"kind":         bad(func(r *relayserver.PushNotifyRequest) { r.Kind = "chat" }),
		"event id":     bad(func(r *relayserver.PushNotifyRequest) { r.EventID = strings.Repeat("e", 129) }),
		"badge high":   bad(func(r *relayserver.PushNotifyRequest) { r.BadgeHint = &big }),
		"badge neg":    bad(func(r *relayserver.PushNotifyRequest) { r.BadgeHint = &neg }),
		"ttl zero":     bad(func(r *relayserver.PushNotifyRequest) { r.TTLSec = &zero }),
		"needs ttl":    bad(func(r *relayserver.PushNotifyRequest) { r.TTLSec = &longTTL }),
		"dup targets":  bad(func(r *relayserver.PushNotifyRequest) { r.TargetDeviceIDs = []string{"a", "a"} }),
		"many targets": bad(func(r *relayserver.PushNotifyRequest) { r.TargetDeviceIDs = manyIDs(17) }),
	} {
		if code, _ := e.notify(r, hostEnt); code != http.StatusBadRequest {
			t.Errorf("%s: %d, want 400", name, code)
		}
	}

	code, res := e.notify(q, hostEnt)
	if code != http.StatusAccepted || res.Accepted != 1 {
		t.Fatalf("authorized notify: %d %+v", code, res)
	}
	s := e.ios.next(t)
	if s.target.Token != iosToken || s.msg.Title != "GOAT" || s.msg.Body != "Needs your attention" || s.msg.EventID != "ev-1" ||
		s.msg.Kind != relayserver.PushKindNeedsYou || s.msg.TTL != 300*time.Second || s.msg.CollapseID != "" {
		t.Fatalf("needs_you message: %+v", s.msg)
	}
	// The same signed request replayed: deduped, nothing sent.
	code, res = e.notify(q, hostEnt)
	if code != http.StatusAccepted || res.Duplicate != 1 || res.Accepted != 0 {
		t.Fatalf("replayed notify: %d %+v", code, res)
	}
	e.ios.none(t)
}

func manyIDs(n int) []string {
	out := make([]string, n)
	for i := range out {
		out[i] = "d" + strconv.Itoa(i)
	}
	return out
}

func TestPushNeedsYouIsNeverCoalesced(t *testing.T) {
	e := newPushEnv(t, relayserver.PushConfig{CoalesceWindow: time.Hour}, false)
	phone, host := newIdent(t), newIdent(t)
	registerDevice(t, e, phone, "dev-1", "android", "fcm:token-1")
	hostEnt := e.ent(acct, host.NodeID(), "uplink")
	// A bot_reply opens an hour-long coalescing window...
	if code, res := e.notify(signedNotify(host, acct, "r-1", relayserver.PushKindBotReply, nil, nil, nil, now()), hostEnt); code != 202 || res.Accepted != 1 {
		t.Fatalf("bot_reply: %d %+v", code, res)
	}
	if s := e.android.next(t); s.msg.Body != "New bot reply" || s.msg.CollapseID == "" {
		t.Fatalf("bot_reply message: %+v", s.msg)
	}
	// ...yet every distinct needs_you inside it rings at once.
	for i := 0; i < 5; i++ {
		ev := "ny-" + strconv.Itoa(i)
		code, res := e.notify(signedNotify(host, acct, ev, relayserver.PushKindNeedsYou, nil, nil, nil, now()), hostEnt)
		if code != 202 || res.Accepted != 1 || res.Coalesced != 0 {
			t.Fatalf("needs_you %d: %d %+v", i, code, res)
		}
		if s := e.android.next(t); s.msg.EventID != ev || s.msg.Kind != relayserver.PushKindNeedsYou {
			t.Fatalf("needs_you %d sent %+v", i, s.msg)
		}
	}
	if st := e.push.Stats(); st.Coalesced != 0 {
		t.Fatalf("coalesced count %d", st.Coalesced)
	}
}

func TestPushBotReplyBurstIsCoalesced(t *testing.T) {
	e := newPushEnv(t, relayserver.PushConfig{CoalesceWindow: 300 * time.Millisecond}, false)
	phone, host := newIdent(t), newIdent(t)
	registerDevice(t, e, phone, "dev-1", "ios", iosToken)
	hostEnt := e.ent(acct, host.NodeID(), "uplink")
	for i := 0; i < 6; i++ {
		code, res := e.notify(signedNotify(host, acct, "r-"+strconv.Itoa(i), relayserver.PushKindBotReply, nil, nil, nil, now()), hostEnt)
		if code != 202 {
			t.Fatalf("bot_reply %d: %d", i, code)
		}
		if i == 0 && res.Accepted != 1 || i > 0 && res.Coalesced != 1 {
			t.Fatalf("bot_reply %d: %+v", i, res)
		}
	}
	if s := e.ios.next(t); s.msg.EventID != "r-0" {
		t.Fatalf("first send %q", s.msg.EventID)
	}
	// When the window ends, one notification carries the latest event.
	if s := e.ios.next(t); s.msg.EventID != "r-5" || s.msg.Body != "New bot reply" {
		t.Fatalf("trailing send %+v", s.msg)
	}
	deadline := time.Now().Add(pushWait)
	for e.push.Stats().Delivered < 2 {
		if time.Now().After(deadline) {
			t.Fatal("deliveries not counted")
		}
		runtime.Gosched()
		time.Sleep(time.Millisecond)
	}
	e.ios.none(t)
	if st := e.push.Stats(); st.Coalesced != 5 || st.Delivered != 2 {
		t.Fatalf("stats %+v", st)
	}
}

func TestPushRateLimitsHostAndDevice(t *testing.T) {
	e := newPushEnv(t, relayserver.PushConfig{HostRate: 0.001, HostBurst: 3, DeviceRate: 0.001, DeviceBurst: 2}, false)
	phone, host := newIdent(t), newIdent(t)
	registerDevice(t, e, phone, "dev-1", "ios", iosToken)
	hostEnt := e.ent(acct, host.NodeID(), "uplink")
	var got []string
	for i := 0; i < 4; i++ {
		code, res := e.notify(signedNotify(host, acct, "n-"+strconv.Itoa(i), relayserver.PushKindNeedsYou, nil, nil, nil, now()), hostEnt)
		got = append(got, strconv.Itoa(code)+"/"+strconv.Itoa(res.Accepted)+"/"+strconv.Itoa(res.RateLimited))
	}
	// Device burst 2: two delivered, the third rate limited; host burst 3: the fourth is 429.
	if strings.Join(got, " ") != "202/1/0 202/1/0 202/0/1 429/0/0" {
		t.Fatalf("rate limits: %v", got)
	}
}

func TestPushTokenGoneIsPruned(t *testing.T) {
	e := newPushEnv(t, relayserver.PushConfig{}, false)
	e.ios.outcome = relayserver.PushTokenGone
	phone, host := newIdent(t), newIdent(t)
	registerDevice(t, e, phone, "dev-1", "ios", iosToken)
	hostEnt := e.ent(acct, host.NodeID(), "uplink")
	if code, res := e.notify(signedNotify(host, acct, "n-1", relayserver.PushKindNeedsYou, nil, nil, nil, now()), hostEnt); code != 202 || res.Accepted != 1 {
		t.Fatalf("notify: %d %+v", code, res)
	}
	e.ios.next(t)
	deadline := time.Now().Add(pushWait)
	for e.push.Stats().Registered != 0 {
		if time.Now().After(deadline) {
			t.Fatalf("token not pruned: %+v", e.push.Stats())
		}
		time.Sleep(time.Millisecond)
	}
	if code, res := e.notify(signedNotify(host, acct, "n-2", relayserver.PushKindNeedsYou, []string{"dev-1"}, nil, nil, now()), hostEnt); code != 202 || res.Unavailable != 1 {
		t.Fatalf("notify after prune: %d %+v", code, res)
	}
	if st := e.push.Stats(); st.Pruned != 1 {
		t.Fatalf("pruned %d", st.Pruned)
	}
}

func TestPushTargetsAndUnconfiguredPlatform(t *testing.T) {
	e := newPushEnv(t, relayserver.PushConfig{}, false)
	// Only iOS is configured; Android registrations are kept but not delivered.
	e.push.Close()
	var err error
	e.push, err = relayserver.NewPushService(relayserver.PushConfig{Providers: map[string]relayserver.PushProvider{relayserver.PushPlatformIOS: e.ios}})
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { e.push.Close() })
	e.rs.Push = e.push
	phone, host := newIdent(t), newIdent(t)
	registerDevice(t, e, phone, "dev-ios", "ios", iosToken)
	registerDevice(t, e, phone, "dev-and", "android", "fcm-token")
	hostEnt := e.ent(acct, host.NodeID(), "uplink")
	code, res := e.notify(signedNotify(host, acct, "n-1", relayserver.PushKindNeedsYou, nil, nil, nil, now()), hostEnt)
	if code != 202 || res.Accepted != 1 || res.Unavailable != 1 {
		t.Fatalf("all devices: %d %+v", code, res)
	}
	e.ios.next(t)
	code, res = e.notify(signedNotify(host, acct, "n-2", relayserver.PushKindNeedsYou, []string{"dev-and", "nope"}, nil, nil, now()), hostEnt)
	if code != 202 || res.Accepted != 0 || res.Unavailable != 2 {
		t.Fatalf("targets: %d %+v", code, res)
	}
	e.ios.none(t)
}

func TestPushCapacityBounds(t *testing.T) {
	e := newPushEnv(t, relayserver.PushConfig{MaxDevicesPerAccount: 2, MaxDevices: 3}, false)
	phone := newIdent(t)
	ent := e.ent(acct, "", "client")
	for i, want := range []int{200, 200, 409} {
		if code, _ := e.put(signedReg(phone, acct, "dev-"+strconv.Itoa(i), "ios", iosToken, "production", now()), ent); code != want {
			t.Fatalf("device %d: %d, want %d", i, code, want)
		}
	}
	ent2 := e.ent("acct_two", "", "client")
	for i, want := range []int{200, 503} {
		if code, _ := e.put(signedReg(phone, "acct_two", "dev-"+strconv.Itoa(i), "ios", iosToken, "production", now()), ent2); code != want {
			t.Fatalf("total cap device %d: %d, want %d", i, code, want)
		}
	}
}

func TestPushStorePersistsOwnershipAndReplayState(t *testing.T) {
	dir := t.TempDir()
	path := filepath.Join(dir, "push.json")
	e := newPushEnv(t, relayserver.PushConfig{StorePath: path}, false)
	phone, thief := newIdent(t), newIdent(t)
	ent := e.ent(acct, "", "client")
	ts := now()
	if code, _ := e.put(signedReg(phone, acct, "dev-1", "ios", iosToken, "production", ts), ent); code != 200 {
		t.Fatal("register")
	}
	if err := e.push.Close(); err != nil {
		t.Fatal(err)
	}
	fi, err := os.Stat(path)
	if err != nil {
		t.Fatal(err)
	}
	if runtime.GOOS != "windows" && fi.Mode().Perm() != 0o600 {
		t.Fatalf("store mode %v, want 0600", fi.Mode().Perm())
	}
	ents, _ := os.ReadDir(dir)
	for _, de := range ents {
		if strings.Contains(de.Name(), ".tmp-") {
			t.Fatalf("leftover temp file %s", de.Name())
		}
	}
	if jf, err := os.Stat(path + ".journal"); err != nil || runtime.GOOS != "windows" && jf.Mode().Perm() != 0o600 {
		t.Fatalf("journal: %v", err)
	}

	// A restarted service keeps the registration, its owner and its last timestamp.
	p2, err := relayserver.NewPushService(relayserver.PushConfig{StorePath: path,
		Providers: map[string]relayserver.PushProvider{relayserver.PushPlatformIOS: e.ios}})
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { p2.Close() })
	e.rs.Push = p2
	e.push = p2
	if st := p2.Stats(); st.Registered != 1 {
		t.Fatalf("restored %d registrations", st.Registered)
	}
	if code, _ := e.put(signedReg(thief, acct, "dev-1", "ios", iosToken, "production", ts+1), e.ent(acct, "", "client")); code != 403 {
		t.Fatalf("hijack after restart: %d", code)
	}
	if code, _ := e.put(signedReg(phone, acct, "dev-1", "ios", iosToken, "production", ts), ent); code != 409 {
		t.Fatalf("replay after restart: %d", code)
	}
	host := newIdent(t)
	if code, res := e.notify(signedNotify(host, acct, "n-1", relayserver.PushKindBotReply, nil, nil, nil, now()), e.ent(acct, host.NodeID(), "uplink")); code != 202 || res.Accepted != 1 {
		t.Fatalf("notify after restart: %d %+v", code, res)
	}
	e.ios.next(t)

	// A corrupt store stops the service rather than starting empty.
	if err := os.WriteFile(filepath.Join(dir, "bad.json"), []byte("{not json"), 0o600); err != nil {
		t.Fatal(err)
	}
	if _, err := relayserver.NewPushService(relayserver.PushConfig{StorePath: filepath.Join(dir, "bad.json")}); err == nil {
		t.Fatal("corrupt store accepted")
	}
}

// syncBuf is a goroutine-safe log sink.
type syncBuf struct {
	mu sync.Mutex
	b  bytes.Buffer
}

func (s *syncBuf) Write(p []byte) (int, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.b.Write(p)
}

func (s *syncBuf) String() string {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.b.String()
}

func TestPushLogsAggregatesOnly(t *testing.T) {
	var log syncBuf
	e := newPushEnv(t, relayserver.PushConfig{Log: &log, SaveEvery: 5 * time.Millisecond}, false)
	phone, host := newIdent(t), newIdent(t)
	registerDevice(t, e, phone, "dev-secret-id", "ios", iosToken)
	hostEnt := e.ent(acct, host.NodeID(), "uplink")
	if code, _ := e.notify(signedNotify(host, acct, "event-secret-id", relayserver.PushKindNeedsYou, nil, nil, nil, now()), hostEnt); code != 202 {
		t.Fatal("notify")
	}
	e.ios.next(t)
	deadline := time.Now().Add(pushWait)
	for !strings.Contains(log.String(), "push registered=1") {
		if time.Now().After(deadline) {
			t.Fatalf("no aggregate log line: %q", log.String())
		}
		time.Sleep(2 * time.Millisecond)
	}
	out := log.String()
	for _, secret := range []string{iosToken, "dev-secret-id", "event-secret-id", acct, ident.B64.EncodeToString(phone.SignPub)} {
		if strings.Contains(out, secret) {
			t.Fatalf("log names a private value")
		}
	}
}

// R1 P1: a notify captured before a restart must not ring again after it, even with a fresh ts.
func TestPushNotifyReplayAfterRestartRefused(t *testing.T) {
	path := filepath.Join(t.TempDir(), "push.json")
	e := newPushEnv(t, relayserver.PushConfig{StorePath: path}, false)
	phone, host := newIdent(t), newIdent(t)
	registerDevice(t, e, phone, "dev-1", "ios", iosToken)
	hostEnt := e.ent(acct, host.NodeID(), "uplink")
	q := signedNotify(host, acct, "ev-1", relayserver.PushKindNeedsYou, nil, nil, nil, now())
	if code, res := e.notify(q, hostEnt); code != 202 || res.Accepted != 1 {
		t.Fatalf("notify: %d %+v", code, res)
	}
	e.ios.next(t)
	if err := e.push.Close(); err != nil {
		t.Fatal(err)
	}
	for now() <= q.TsMs { // the restart happens strictly after q was signed
		time.Sleep(time.Millisecond)
	}
	p2, err := relayserver.NewPushService(relayserver.PushConfig{StorePath: path,
		Providers: map[string]relayserver.PushProvider{relayserver.PushPlatformIOS: e.ios}})
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { p2.Close() })
	e.rs.Push, e.push = p2, p2
	if code, res := e.notify(q, hostEnt); code != 202 || res.Duplicate != 1 || res.Accepted != 0 {
		t.Fatalf("replayed notify after restart: %d %+v, want a duplicate", code, res)
	}
	e.ios.none(t)
	if code, res := e.notify(signedNotify(host, acct, "ev-2", relayserver.PushKindNeedsYou, nil, nil, nil, now()+5), hostEnt); code != 202 || res.Accepted != 1 {
		t.Fatalf("fresh notify after restart: %d %+v", code, res)
	}
}

// R1 P1: an acknowledged register or unregister survives a crash (no Close, no periodic save).
func TestPushStoreDurableBeforeAck(t *testing.T) {
	path := filepath.Join(t.TempDir(), "push.json")
	e := newPushEnv(t, relayserver.PushConfig{StorePath: path, SaveEvery: time.Hour}, false)
	crashed := e.push
	phone, thief := newIdent(t), newIdent(t)
	ent := e.ent(acct, "", "client")
	ts := now()
	if code, _ := e.put(signedReg(phone, acct, "dev-1", "ios", iosToken, "production", ts), ent); code != 200 {
		t.Fatal("register dev-1")
	}
	oldReg := signedReg(phone, acct, "dev-2", "ios", iosToken, "production", ts)
	if code, _ := e.put(oldReg, ent); code != 200 {
		t.Fatal("register dev-2")
	}
	if code, _ := e.del(phone, acct, "dev-2", ts+1, ent); code != 204 {
		t.Fatal("unregister dev-2")
	}
	// "Crash": a new service reads the files the old one never saved or compacted; its open files are closed, as the
	// operating system closes a dead process's.
	relayserver.CrashPushService(crashed)
	p2, err := relayserver.NewPushService(relayserver.PushConfig{StorePath: path,
		Providers: map[string]relayserver.PushProvider{relayserver.PushPlatformIOS: e.ios}})
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { p2.Close() })
	e.rs.Push, e.push = p2, p2
	if st := p2.Stats(); st.Registered != 1 {
		t.Fatalf("after crash: %d registrations, want 1", st.Registered)
	}
	if code, _ := e.put(signedReg(thief, acct, "dev-1", "ios", iosToken, "production", ts+5), e.ent(acct, "", "client")); code != 403 {
		t.Fatalf("hijack after crash: %d, want 403", code)
	}
	if code, _ := e.put(oldReg, ent); code != 409 {
		t.Fatalf("replayed register of a deleted device after crash: %d, want 409", code)
	}
}

// R1 P1: a full dedupe table refuses new events rather than forgetting unexpired ones.
func TestPushDedupeFullRefusesInsteadOfEvicting(t *testing.T) {
	e := newPushEnv(t, relayserver.PushConfig{DedupeEntries: 2}, false)
	phone, host := newIdent(t), newIdent(t)
	registerDevice(t, e, phone, "dev-1", "ios", iosToken)
	hostEnt := e.ent(acct, host.NodeID(), "uplink")
	first := signedNotify(host, acct, "ev-1", relayserver.PushKindNeedsYou, nil, nil, nil, now())
	for i, q := range []relayserver.PushNotifyRequest{first, signedNotify(host, acct, "ev-2", relayserver.PushKindNeedsYou, nil, nil, nil, now())} {
		if code, res := e.notify(q, hostEnt); code != 202 || res.Accepted != 1 {
			t.Fatalf("notify %d: %d %+v", i, code, res)
		}
		e.ios.next(t)
	}
	if code, _ := e.notify(signedNotify(host, acct, "ev-3", relayserver.PushKindNeedsYou, nil, nil, nil, now()), hostEnt); code != http.StatusServiceUnavailable {
		t.Fatalf("notify past dedupe capacity: %d, want 503", code)
	}
	if code, res := e.notify(first, hostEnt); code != 202 || res.Duplicate != 1 {
		t.Fatalf("replay of first event: %d %+v", code, res)
	}
	e.ios.none(t)
}

// R1 P1: a full tombstone table refuses unregister rather than forgetting an unexpired tombstone.
func TestPushTombstonesFullRefuseUnregister(t *testing.T) {
	e := newPushEnv(t, relayserver.PushConfig{MaxDevices: 1}, false)
	phone := newIdent(t)
	ent := e.ent(acct, "", "client")
	ts := now()
	old := signedReg(phone, acct, "dev-1", "ios", iosToken, "production", ts)
	if code, _ := e.put(old, ent); code != 200 {
		t.Fatal("register dev-1")
	}
	if code, _ := e.del(phone, acct, "dev-1", ts+1, ent); code != 204 {
		t.Fatal("unregister dev-1")
	}
	if code, _ := e.put(signedReg(phone, acct, "dev-2", "ios", iosToken, "production", ts), ent); code != 200 {
		t.Fatal("register dev-2")
	}
	if code, _ := e.del(phone, acct, "dev-2", ts+1, ent); code != http.StatusServiceUnavailable {
		t.Fatalf("unregister with tombstones full: %d, want 503", code)
	}
	if code, _ := e.put(old, ent); code != 409 {
		t.Fatalf("dev-1 tombstone was evicted: replay got %d", code)
	}
}

type blockingProvider struct {
	started chan string
	release chan struct{}
}

func (b *blockingProvider) Send(ctx context.Context, _ relayserver.PushTarget, m relayserver.PushMessage) (relayserver.PushOutcome, error) {
	b.started <- m.EventID
	<-b.release
	return relayserver.PushDelivered, nil
}

// R1 P2: an event refused because the queue was full is not remembered as sent.
func TestPushQueueFullDoesNotPoisonRetry(t *testing.T) {
	bp := &blockingProvider{started: make(chan string, 16), release: make(chan struct{})}
	e := newPushEnv(t, relayserver.PushConfig{Workers: 1, QueueSize: 1,
		Providers: map[string]relayserver.PushProvider{relayserver.PushPlatformIOS: bp}}, false)
	t.Cleanup(func() { close(bp.release) })
	phone, host := newIdent(t), newIdent(t)
	registerDevice(t, e, phone, "dev-1", "ios", iosToken)
	hostEnt := e.ent(acct, host.NodeID(), "uplink")
	send := func(ev string) relayserver.PushNotifyResult {
		code, res := e.notify(signedNotify(host, acct, ev, relayserver.PushKindNeedsYou, nil, nil, nil, now()), hostEnt)
		if code != 202 {
			t.Fatalf("%s: %d", ev, code)
		}
		return res
	}
	if res := send("n-1"); res.Accepted != 1 {
		t.Fatalf("n-1 %+v", res)
	}
	select { // the worker holds n-1
	case <-bp.started:
	case <-time.After(pushWait):
		t.Fatal("worker did not start")
	}
	if res := send("n-2"); res.Accepted != 1 {
		t.Fatalf("n-2 %+v", res)
	}
	if res := send("n-3"); res.Unavailable != 1 {
		t.Fatalf("n-3 with the queue full: %+v", res)
	}
	bp.release <- struct{}{} // n-1 done; the worker takes n-2
	select {
	case <-bp.started:
	case <-time.After(pushWait):
		t.Fatal("worker did not take n-2")
	}
	if res := send("n-3"); res.Accepted != 1 || res.Duplicate != 0 {
		t.Fatalf("retry of n-3: %+v", res)
	}
}

// R2 P1: the change that triggers compaction must be in the snapshot or the journal.
func TestPushCompactionKeepsTriggeringChange(t *testing.T) {
	path := filepath.Join(t.TempDir(), "push.json")
	e := newPushEnv(t, relayserver.PushConfig{StorePath: path, CompactEvery: 1}, false)
	phone := newIdent(t)
	ent := e.ent(acct, "", "client")
	ts := now()
	if code, _ := e.put(signedReg(phone, acct, "dev-1", "ios", iosToken, "production", ts), ent); code != 200 {
		t.Fatal("register")
	}
	old := signedReg(phone, acct, "dev-2", "ios", iosToken, "production", ts)
	if code, _ := e.put(old, ent); code != 200 {
		t.Fatal("register dev-2")
	}
	if code, _ := e.del(phone, acct, "dev-2", ts+1, ent); code != 204 {
		t.Fatal("unregister dev-2")
	}
	relayserver.CrashPushService(e.push)
	p2, err := relayserver.NewPushService(relayserver.PushConfig{StorePath: path}) // the first one "crashed"
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { p2.Close() })
	e.rs.Push, e.push = p2, p2
	if st := p2.Stats(); st.Registered != 1 {
		t.Fatalf("after crash: %d registrations, want 1", st.Registered)
	}
	if code, _ := e.put(old, ent); code != 409 {
		t.Fatalf("deleted device came back: %d", code)
	}
}

// R2 P1: a future-dated notify (inside the skew) replayed after a restart is still a duplicate.
func TestPushFutureDatedNotifyReplayAfterRestart(t *testing.T) {
	path := filepath.Join(t.TempDir(), "push.json")
	e := newPushEnv(t, relayserver.PushConfig{StorePath: path}, false)
	phone, host := newIdent(t), newIdent(t)
	registerDevice(t, e, phone, "dev-1", "ios", iosToken)
	hostEnt := e.ent(acct, host.NodeID(), "uplink")
	q := signedNotify(host, acct, "ev-future", relayserver.PushKindNeedsYou, nil, nil, nil, now()+2*60*1000)
	if code, res := e.notify(q, hostEnt); code != 202 || res.Accepted != 1 {
		t.Fatalf("notify: %d %+v", code, res)
	}
	e.ios.next(t)
	relayserver.CrashPushService(e.push)
	p2, err := relayserver.NewPushService(relayserver.PushConfig{StorePath: path,
		Providers: map[string]relayserver.PushProvider{relayserver.PushPlatformIOS: e.ios}}) // crash, no Close
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { p2.Close() })
	e.rs.Push, e.push = p2, p2
	if code, res := e.notify(q, hostEnt); code == 202 && res.Accepted != 0 {
		t.Fatalf("future-dated replay after restart delivered again: %+v", res)
	}
	e.ios.none(t)
}

// R2 P1: a corrupt journal line followed by more entries is not silently skipped.
func TestPushJournalInteriorCorruptionRefused(t *testing.T) {
	dir := t.TempDir()
	path := filepath.Join(dir, "push.json")
	good := `{"op":"del","accountId":"acct_push_1","deviceId":"d1","lastTsMs":5,"untilMs":1}`
	if err := os.WriteFile(path+".journal", []byte("{\"op\":\"put\",\"acc\n"+good+"\n"), 0o600); err != nil {
		t.Fatal(err)
	}
	if p, err := relayserver.NewPushService(relayserver.PushConfig{StorePath: path}); err == nil {
		p.Close()
		t.Fatal("journal with a corrupt interior line accepted")
	}
	// A torn last line (crash mid-append) is tolerated.
	if err := os.WriteFile(path+".journal", []byte(good+"\n{\"op\":\"pu"), 0o600); err != nil {
		t.Fatal(err)
	}
	p, err := relayserver.NewPushService(relayserver.PushConfig{StorePath: path})
	if err != nil {
		t.Fatalf("torn tail refused: %v", err)
	}
	p.Close()
}

// R2 P1: a dead token is kept (not pruned) when no tombstone can record its last timestamp.
func TestPushPruneKeepsDeviceWhenTombstonesFull(t *testing.T) {
	e := newPushEnv(t, relayserver.PushConfig{MaxDevices: 1}, false)
	e.ios.outcome = relayserver.PushTokenGone
	phone, host := newIdent(t), newIdent(t)
	ent := e.ent(acct, "", "client")
	ts := now()
	if code, _ := e.put(signedReg(phone, acct, "dev-1", "ios", iosToken, "production", ts), ent); code != 200 {
		t.Fatal("register dev-1")
	}
	if code, _ := e.del(phone, acct, "dev-1", ts+1, ent); code != 204 {
		t.Fatal("unregister dev-1")
	}
	registerDevice(t, e, phone, "dev-2", "ios", iosToken)
	if code, res := e.notify(signedNotify(host, acct, "n-1", relayserver.PushKindNeedsYou, nil, nil, nil, now()), e.ent(acct, host.NodeID(), "uplink")); code != 202 || res.Accepted != 1 {
		t.Fatalf("notify: %d %+v", code, res)
	}
	e.ios.next(t)
	deadline := time.Now().Add(pushWait)
	for e.push.Stats().Failed == 0 && e.push.Stats().Pruned == 0 {
		if time.Now().After(deadline) {
			t.Fatal("delivery outcome not counted")
		}
		time.Sleep(time.Millisecond)
	}
	if st := e.push.Stats(); st.Registered != 1 || st.Pruned != 0 {
		t.Fatalf("pruned without a tombstone: %+v", st)
	}
}

// P1-1: POST /v1/push/notify enforces pre-auth per-source IP rate limiting before JSON/signature
// verification so unauthenticated callers cannot flood CPU, while legitimate host bursts succeed.
func TestPushNotifyPreAuthSourceRateLimit(t *testing.T) {
	e := newPushEnv(t, relayserver.PushConfig{}, false)
	body := []byte(`{"accountId":"acct_push_1","eventId":"ev-flood","kind":"needs_you","tsMs":1,"pubKey":"bad","signature":"bad"}`)
	got429 := false
	for i := 0; i < 150; i++ {
		req, err := http.NewRequest(http.MethodPost, e.url+"/v1/push/notify", bytes.NewReader(body))
		if err != nil {
			t.Fatal(err)
		}
		req.Header.Set("Content-Type", "application/json")
		resp, err := http.DefaultClient.Do(req)
		if err != nil {
			t.Fatal(err)
		}
		resp.Body.Close()
		if resp.StatusCode == http.StatusTooManyRequests {
			if ra := resp.Header.Get("Retry-After"); ra != "1" {
				t.Fatalf("429 Retry-After = %q, want 1", ra)
			}
			got429 = true
			break
		}
	}
	if !got429 {
		t.Fatal("POST /v1/push/notify accepted 150 unauthenticated requests without returning 429")
	}

	// Zero UX friction: a legitimate host firing a full DefaultPushHostBurst (50) on a fresh relay
	// is never blocked by the pre-auth source limiter.
	e2 := newPushEnv(t, relayserver.PushConfig{DeviceBurst: 100}, false)
	phone, host := newIdent(t), newIdent(t)
	registerDevice(t, e2, phone, "dev-burst", "ios", iosToken)
	hostEnt := e2.ent(acct, host.NodeID(), "uplink")
	for i := 0; i < relayserver.DefaultPushHostBurst; i++ {
		q := signedNotify(host, acct, "burst-ev-"+strconv.Itoa(i), relayserver.PushKindNeedsYou, nil, nil, nil, now())
		code, res := e2.notify(q, hostEnt)
		if code != http.StatusAccepted || res.Accepted != 1 {
			t.Fatalf("legitimate burst notify %d: code=%d res=%+v, want 202 accepted=1", i, code, res)
		}
	}
}
