package penbridge

import (
	"bytes"
	"context"
	"crypto/ed25519"
	"crypto/rand"
	"crypto/sha256"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"net/http/httptest"
	"strconv"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/coder/websocket"
	"github.com/goat-si/goat/apps/pen/mobile"
)

type bridgeRoomListener struct {
	presence chan string
	states   chan string
	errs     chan string
}

func newBridgeRoomListener() *bridgeRoomListener {
	return &bridgeRoomListener{
		presence: make(chan string, 16),
		states:   make(chan string, 32),
		errs:     make(chan string, 16),
	}
}

func (l *bridgeRoomListener) OnPresence(s string) {
	select {
	case l.presence <- s:
	default:
	}
}
func (l *bridgeRoomListener) OnState(s string) {
	select {
	case l.states <- s:
	default:
	}
}
func (l *bridgeRoomListener) OnError(s string) {
	select {
	case l.errs <- s:
	default:
	}
}

func (l *bridgeRoomListener) waitState(t *testing.T, want string) {
	t.Helper()
	deadline := time.After(5 * time.Second)
	for {
		select {
		case st := <-l.states:
			if st == want {
				return
			}
		case <-deadline:
			t.Fatalf("timed out waiting for room state %q", want)
		}
	}
}

func TestAccountRoomBridgeRoundTripAndStop(t *testing.T) {
	var mu sync.Mutex
	peers := map[*websocket.Conn]struct{}{}
	var lastFrame []byte

	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if !strings.HasPrefix(r.URL.Path, "/v1/account-room/") {
			http.NotFound(w, r)
			return
		}
		if r.Header.Get("Authorization") != "Bearer test-entitlement" {
			http.Error(w, "missing entitlement", http.StatusForbidden)
			return
		}
		c, err := websocket.Accept(w, r, nil)
		if err != nil {
			return
		}
		defer c.CloseNow()
		ctx := r.Context()

		challenge := make([]byte, 32)
		_, _ = rand.Read(challenge)
		if err := c.Write(ctx, websocket.MessageBinary, challenge); err != nil {
			return
		}
		typ, authAns, err := c.Read(ctx)
		if err != nil || typ != websocket.MessageBinary || len(authAns) != 128 {
			return
		}

		mu.Lock()
		peers[c] = struct{}{}
		replay := append([]byte(nil), lastFrame...)
		mu.Unlock()
		defer func() {
			mu.Lock()
			delete(peers, c)
			mu.Unlock()
		}()

		if len(replay) > 0 {
			_ = c.Write(ctx, websocket.MessageBinary, replay)
		}
		for {
			mtyp, data, err := c.Read(ctx)
			if err != nil {
				return
			}
			if mtyp == websocket.MessageText && string(data) == "ping" {
				if err := c.Write(ctx, websocket.MessageText, []byte("pong")); err != nil {
					return
				}
				continue
			}
			if mtyp == websocket.MessageBinary {
				mu.Lock()
				lastFrame = append([]byte(nil), data...)
				targets := make([]*websocket.Conn, 0, len(peers))
				for p := range peers {
					targets = append(targets, p)
				}
				mu.Unlock()
				for _, p := range targets {
					_ = p.Write(context.Background(), websocket.MessageBinary, data)
				}
			}
		}
	}))
	defer srv.Close()

	keyA, err := NewNoiseKey()
	if err != nil {
		t.Fatal(err)
	}
	idA, err := MakeIdentity(keyA)
	if err != nil {
		t.Fatal(err)
	}
	// Verify MakeIdentityFromSecret round-trip as well.
	idA2, err := MakeIdentityFromSecret(idA.Secret())
	if err != nil || idA2.NoisePub() != idA.NoisePub() || idA2.SignPub() != idA.SignPub() {
		t.Fatalf("MakeIdentityFromSecret mismatch: err=%v", err)
	}

	roomKey := make([]byte, 32)
	_, _ = rand.Read(roomKey)

	lis := newBridgeRoomListener()
	room, err := SubscribeAccountRoom(idA, "acct_bridge_01", roomKey, srv.URL, "test-entitlement", lis)
	if err != nil {
		t.Fatalf("SubscribeAccountRoom: %v", err)
	}
	defer room.Stop()

	lis.waitState(t, "connected")
	nodeID := "aaaaaaaaaaaaaaaaaaaaaaaaaa"
	if err := room.PublishPresence(nodeID, "workstation", true, srv.URL); err != nil {
		t.Fatalf("PublishPresence: %v", err)
	}

	select {
	case snap := <-lis.presence:
		if !strings.Contains(snap, nodeID) || !strings.Contains(snap, "workstation") {
			t.Fatalf("unexpected snapshot: %s", snap)
		}
	case <-time.After(5 * time.Second):
		t.Fatal("timed out waiting for presence callback")
	}

	if snap := room.SnapshotJSON(); !strings.Contains(snap, nodeID) {
		t.Fatalf("SnapshotJSON missing node: %s", snap)
	}
	if err := room.UpdateNetworkState(mobile.NetworkStateOffline); err != nil {
		t.Fatal(err)
	}
	lis.waitState(t, "paused")
	if room.NetworkState() != mobile.NetworkStateOffline {
		t.Fatalf("NetworkState = %q, want offline", room.NetworkState())
	}

	room.Stop()
	room.Stop() // idempotent
	if err := room.PublishPresence(nodeID, "after-stop", true, srv.URL); err == nil {
		t.Fatal("PublishPresence succeeded after Stop")
	}
	if err := room.UpdateNetworkState(mobile.NetworkStateWifi); err == nil {
		t.Fatal("UpdateNetworkState succeeded after Stop")
	}
}

func TestPushBridgeRegistrationAndBadgeSync(t *testing.T) {
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if !strings.HasPrefix(r.URL.Path, "/v1/push/devices/") {
			http.NotFound(w, r)
			return
		}
		devID := strings.TrimPrefix(r.URL.Path, "/v1/push/devices/")
		tsMs, err := strconv.ParseInt(r.Header.Get("X-Pen-Timestamp"), 10, 64)
		if err != nil {
			http.Error(w, "bad ts", http.StatusBadRequest)
			return
		}
		sig, err1 := b64URL.DecodeString(r.Header.Get("X-Pen-Signature"))
		pub, err2 := b64URL.DecodeString(r.Header.Get("X-Pen-Sign-Pub"))
		if err1 != nil || err2 != nil {
			http.Error(w, "bad auth", http.StatusUnauthorized)
			return
		}
		switch r.Method {
		case http.MethodPut:
			var req struct {
				AccountID   string `json:"accountId"`
				Platform    string `json:"platform"`
				PushToken   string `json:"pushToken"`
				Environment string `json:"environment"`
			}
			if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
				http.Error(w, "bad json", http.StatusBadRequest)
				return
			}
			msg := mobile.PushRegisterMessage(devID, req.AccountID, req.Platform, req.PushToken, req.Environment, tsMs)
			if !ed25519.Verify(pub, msg, sig) {
				http.Error(w, "bad sig", http.StatusUnauthorized)
				return
			}
			w.WriteHeader(http.StatusCreated)
			_ = json.NewEncoder(w).Encode(map[string]any{"registered": true, "registeredAtMs": tsMs})
		case http.MethodDelete:
			msg := mobile.PushUnregisterMessage(devID, r.Header.Get("X-Pen-Account-Id"), tsMs)
			if !ed25519.Verify(pub, msg, sig) {
				http.Error(w, "bad sig", http.StatusUnauthorized)
				return
			}
			w.WriteHeader(http.StatusNoContent)
		default:
			w.WriteHeader(http.StatusMethodNotAllowed)
		}
	}))
	defer srv.Close()

	key, _ := NewNoiseKey()
	id, _ := MakeIdentity(key)
	reg, err := RegisterPushDevice(id, srv.URL, "acct_push_b1", "dev-ios-1", mobile.PushPlatformIOS, "tok-abc", mobile.PushEnvSandbox, "", 5000)
	if err != nil {
		t.Fatalf("RegisterPushDevice: %v", err)
	}
	if !reg.Registered() || reg.StatusCode() != http.StatusCreated || reg.DeviceID() != "dev-ios-1" || reg.RegisteredAtMs() <= 0 {
		t.Fatalf("unexpected PushRegistration: id=%s status=%d reg=%v ts=%d", reg.DeviceID(), reg.StatusCode(), reg.Registered(), reg.RegisteredAtMs())
	}
	if err := UnregisterPushDevice(id, srv.URL, "acct_push_b1", "dev-ios-1", "", 5000); err != nil {
		t.Fatalf("UnregisterPushDevice: %v", err)
	}

	raw, err := EncodeSilentBadgeSync("acct_push_b1", 3, 2, 9, 1764633600000)
	if err != nil {
		t.Fatalf("EncodeSilentBadgeSync: %v", err)
	}
	decoded, err := DecodeSilentBadgeSync(raw)
	if err != nil {
		t.Fatalf("DecodeSilentBadgeSync: %v", err)
	}
	if decoded.AccountID() != "acct_push_b1" || decoded.UnreadCount() != 3 || decoded.NeedsYouCount() != 2 || decoded.TotalCount() != 5 || decoded.Seq() != 9 || !decoded.Silent() {
		t.Fatalf("unexpected decoded badge sync: %+v", decoded)
	}
}

// An entitlement-enforcing relay (like Pen's push_http) refuses push register/unregister without
// the account's Bearer entitlement; the bridge must send the one it is given on both calls.
func TestPushBridgeSendsEntitlementToEnforcingRelay(t *testing.T) {
	const entitlement = "eyJhbGciOiJFZERTQSJ9.eyJhY2NvdW50SWQiOiJhY2N0X3B1c2hfYjIifQ.c2ln"
	var mu sync.Mutex
	seen := map[string]string{}
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		mu.Lock()
		seen[r.Method] = r.Header.Get("Authorization")
		mu.Unlock()
		switch r.Header.Get("Authorization") {
		case "":
			http.Error(w, "relay entitlement required", http.StatusUnauthorized)
			return
		case "Bearer " + entitlement:
		default:
			http.Error(w, "invalid relay entitlement", http.StatusForbidden)
			return
		}
		switch r.Method {
		case http.MethodPut:
			w.WriteHeader(http.StatusCreated)
			_ = json.NewEncoder(w).Encode(map[string]any{"registered": true, "registeredAtMs": time.Now().UnixMilli()})
		case http.MethodDelete:
			w.WriteHeader(http.StatusNoContent)
		default:
			w.WriteHeader(http.StatusMethodNotAllowed)
		}
	}))
	defer srv.Close()

	key, _ := NewNoiseKey()
	id, _ := MakeIdentity(key)
	if _, err := RegisterPushDevice(id, srv.URL, "acct_push_b2", "dev-ios-2", mobile.PushPlatformIOS, "tok-abc", mobile.PushEnvSandbox, "", 5000); err == nil || !strings.Contains(err.Error(), "401") {
		t.Fatalf("register without entitlement: want 401 error, got %v", err)
	}
	if _, err := RegisterPushDevice(id, srv.URL, "acct_push_b2", "dev-ios-2", mobile.PushPlatformIOS, "tok-abc", mobile.PushEnvSandbox, "wrong.jwt.sig", 5000); err == nil || !strings.Contains(err.Error(), "403") {
		t.Fatalf("register with wrong entitlement: want 403 error, got %v", err)
	}
	reg, err := RegisterPushDevice(id, srv.URL, "acct_push_b2", "dev-ios-2", mobile.PushPlatformIOS, "tok-abc", mobile.PushEnvSandbox, entitlement, 5000)
	if err != nil || !reg.Registered() || reg.StatusCode() != http.StatusCreated {
		t.Fatalf("register with entitlement: reg=%v err=%v", reg, err)
	}
	if err := UnregisterPushDevice(id, srv.URL, "acct_push_b2", "dev-ios-2", "", 5000); err == nil || !strings.Contains(err.Error(), "401") {
		t.Fatalf("unregister without entitlement: want 401 error, got %v", err)
	}
	if err := UnregisterPushDevice(id, srv.URL, "acct_push_b2", "dev-ios-2", entitlement, 5000); err != nil {
		t.Fatalf("unregister with entitlement: %v", err)
	}
	mu.Lock()
	defer mu.Unlock()
	if seen[http.MethodPut] != "Bearer "+entitlement || seen[http.MethodDelete] != "Bearer "+entitlement {
		t.Fatalf("relay did not see the Bearer entitlement on both calls")
	}
}

// A gateway or proxy that echoes the request (Authorization header, push token) in its error body must not put the
// entitlement or the push token into the bridge's error: native modules reject promises with err.Error().
func TestPushBridgeErrorsNeverQuoteTheEntitlementOrToken(t *testing.T) {
	const entitlement = "eyJhbGciOiJFZERTQSJ9.eyJhY2NvdW50SWQiOiJhY2N0X3B1c2hfYjMifQ.c2ln"
	const pushToken = "apns-secret-token-0123456789"
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		body, _ := io.ReadAll(r.Body)
		w.WriteHeader(http.StatusBadGateway)
		_, _ = fmt.Fprintf(w, "echo auth=%s body=%s", r.Header.Get("Authorization"), body)
	}))
	defer srv.Close()

	key, _ := NewNoiseKey()
	id, _ := MakeIdentity(key)
	_, regErr := RegisterPushDevice(id, srv.URL, "acct_push_b3", "dev-ios-3", mobile.PushPlatformIOS, pushToken, mobile.PushEnvSandbox, entitlement, 5000)
	unregErr := UnregisterPushDevice(id, srv.URL, "acct_push_b3", "dev-ios-3", entitlement, 5000)
	for name, err := range map[string]error{"register": regErr, "unregister": unregErr} {
		if err == nil {
			t.Fatalf("%s: want an error from a 502 relay", name)
		}
		msg := err.Error()
		// The mobile registrar logs only the status it reads from "answered NNN".
		if !strings.Contains(msg, "answered 502") {
			t.Fatalf("%s: error lost its status: %q", name, msg)
		}
		for _, secret := range []string{entitlement, "eyJhbGciOiJFZERTQSJ9", "c2ln", pushToken, "echo auth"} {
			if strings.Contains(msg, secret) {
				t.Fatalf("%s: error quotes the relay body or a secret fragment %q", name, secret)
			}
		}
	}

	// Errors without an HTTP status (here an unreachable relay) never quote the entitlement or token either.
	srv.Close()
	if _, err := RegisterPushDevice(id, srv.URL, "acct_push_b3", "dev-ios-3", mobile.PushPlatformIOS, pushToken, mobile.PushEnvSandbox, entitlement, 2000); err == nil || strings.Contains(err.Error(), entitlement) || strings.Contains(err.Error(), pushToken) {
		t.Fatalf("register to a closed relay: %v", err)
	}
}

func TestSleepIngressBridgeRelayPullOpenAndStop(t *testing.T) {
	var mu sync.Mutex
	type wireEnv struct {
		ID       string `json:"id"`
		Envelope string `json:"envelope"`
	}
	var queue []wireEnv
	var acked []string
	nextID := 0

	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		const prefix = "/v1/sleep-ingress/"
		if !strings.HasPrefix(r.URL.Path, prefix) {
			http.NotFound(w, r)
			return
		}
		rest := strings.TrimPrefix(r.URL.Path, prefix)
		tsMs, err := strconv.ParseInt(r.Header.Get("X-Pen-Timestamp"), 10, 64)
		if err != nil {
			http.Error(w, "bad ts", http.StatusBadRequest)
			return
		}
		sig, err1 := b64URL.DecodeString(r.Header.Get("X-Pen-Signature"))
		pub, err2 := b64URL.DecodeString(r.Header.Get("X-Pen-Sign-Pub"))
		if err1 != nil || err2 != nil {
			http.Error(w, "bad auth", http.StatusUnauthorized)
			return
		}
		if strings.HasSuffix(rest, "/ack") && r.Method == http.MethodPost {
			devID := strings.TrimSuffix(rest, "/ack")
			var req struct {
				AccountID string   `json:"accountId"`
				AckIDs    []string `json:"ackIds"`
			}
			_ = json.NewDecoder(r.Body).Decode(&req)
			if !ed25519.Verify(pub, mobile.SleepIngressAckMessage(devID, req.AccountID, strings.Join(req.AckIDs, ","), tsMs), sig) {
				http.Error(w, "bad ack sig", http.StatusUnauthorized)
				return
			}
			mu.Lock()
			acked = append(acked, req.AckIDs...)
			mu.Unlock()
			w.WriteHeader(http.StatusNoContent)
			return
		}
		switch r.Method {
		case http.MethodPost:
			var req struct {
				AccountID string `json:"accountId"`
				Envelope  string `json:"envelope"`
			}
			_ = json.NewDecoder(r.Body).Decode(&req)
			raw, _ := b64URL.DecodeString(req.Envelope)
			sum := sha256.Sum256(raw)
			if !ed25519.Verify(pub, mobile.SleepIngressPostMessage(rest, req.AccountID, b64URL.EncodeToString(sum[:]), tsMs), sig) {
				http.Error(w, "bad post sig", http.StatusUnauthorized)
				return
			}
			mu.Lock()
			nextID++
			id := fmt.Sprintf("e-%d", nextID)
			queue = append(queue, wireEnv{ID: id, Envelope: req.Envelope})
			mu.Unlock()
			w.WriteHeader(http.StatusCreated)
			_ = json.NewEncoder(w).Encode(map[string]any{"id": id, "queuedAtMs": tsMs})
		case http.MethodGet:
			limit, _ := strconv.Atoi(r.URL.Query().Get("limit"))
			cursor := r.URL.Query().Get("cursor")
			if !ed25519.Verify(pub, mobile.SleepIngressPullMessage(rest, r.Header.Get("X-Pen-Account-Id"), cursor, limit, tsMs), sig) {
				http.Error(w, "bad pull sig", http.StatusUnauthorized)
				return
			}
			mu.Lock()
			items := append([]wireEnv(nil), queue...)
			mu.Unlock()
			_ = json.NewEncoder(w).Encode(map[string]any{"envelopes": items, "hasMore": false})
		}
	}))
	defer srv.Close()

	ing, err := CreateSleepIngress(16, 512)
	if err != nil {
		t.Fatal(err)
	}
	defer ing.Stop()

	restored, err := RestoreSleepIngress(ing.PrivateKey(), 16, 512)
	if err != nil {
		t.Fatal(err)
	}
	defer restored.Stop()
	if restored.PublicKeyBase64() != ing.PublicKeyBase64() {
		t.Fatal("RestoreSleepIngress public key mismatch")
	}

	phoneKey, _ := NewNoiseKey()
	phoneID, _ := MakeIdentity(phoneKey)
	nodeKey, _ := NewNoiseKey()
	nodeID, _ := MakeIdentity(nodeKey)
	nodeSignPub, err := b64URL.DecodeString(nodeID.SignPub())
	if err != nil {
		t.Fatal(err)
	}
	if err := ing.AddTrustedSender(nodeSignPub); err != nil {
		t.Fatal(err)
	}
	if err := ing.SetRequireAuth(true); err != nil {
		t.Fatal(err)
	}

	sealed, err := SealSleepEnvelopeSigned(ing.PublicKey(), nodeID, []byte("hello-from-relay"))
	if err != nil {
		t.Fatal(err)
	}
	// Direct open (raw + base64url).
	direct, err := ing.OpenEnvelopeBase64(b64URL.EncodeToString(sealed))
	if err != nil || string(direct) != "hello-from-relay" {
		t.Fatalf("OpenEnvelopeBase64 = %q err=%v", direct, err)
	}

	// Local queue enqueue + drain JSON.
	if err := ing.EnqueueEncrypted(sealed); err != nil {
		t.Fatal(err)
	}
	if ing.PendingCount() != 1 {
		t.Fatalf("PendingCount = %d, want 1", ing.PendingCount())
	}
	drainRaw, err := ing.DrainJSON()
	if err != nil {
		t.Fatal(err)
	}
	var drainOut sleepDrainJSON
	if err := json.Unmarshal([]byte(drainRaw), &drainOut); err != nil || len(drainOut.Items) != 1 {
		t.Fatalf("DrainJSON = %s err=%v", drainRaw, err)
	}
	gotDrainBytes, _ := b64URL.DecodeString(drainOut.Items[0])
	if !bytes.Equal(gotDrainBytes, []byte("hello-from-relay")) {
		t.Fatalf("drained item = %q", gotDrainBytes)
	}

	// Post sealed envelope to relay -> PullFromRelayJSON with autoAck=true.
	postRaw, err := PostSealedSleepEnvelopeJSON(nodeID, srv.URL, "acct_s1", "dev_s1", sealed, 5000)
	if err != nil {
		t.Fatalf("PostSealedSleepEnvelopeJSON: %v", err)
	}
	var postOut sleepPostJSON
	if err := json.Unmarshal([]byte(postRaw), &postOut); err != nil || postOut.EnvelopeID != "e-1" {
		t.Fatalf("postOut = %s err=%v", postRaw, err)
	}

	if _, err := PullSleepIngressFromRelayJSON(nil, phoneID, srv.URL, "acct_s1", "dev_s1", "", 10, false, 5000); err == nil {
		t.Fatal("PullSleepIngressFromRelayJSON(nil, ...) unexpectedly succeeded")
	}
	pullRaw, err := PullSleepIngressFromRelayJSON(ing, phoneID, srv.URL, "acct_s1", "dev_s1", "", 10, true, 5000)
	if err != nil {
		t.Fatalf("PullSleepIngressFromRelayJSON: %v", err)
	}
	var pullOut sleepRelayPullJSON
	if err := json.Unmarshal([]byte(pullRaw), &pullOut); err != nil {
		t.Fatal(err)
	}
	if len(pullOut.Items) != 1 || pullOut.Items[0].ID != "e-1" || pullOut.AckedCount != 1 || pullOut.AckError != "" {
		t.Fatalf("unexpected pullOut: %+v", pullOut)
	}
	wantSum := sha256.Sum256(sealed)
	if pullOut.Items[0].SenderPub != nodeID.SignPub() || pullOut.Items[0].EnvelopeDigest != b64URL.EncodeToString(wantSum[:]) {
		t.Fatalf("missing senderPub/envelopeDigest in pullOut: %+v", pullOut.Items[0])
	}
	decodedPayload, _ := b64URL.DecodeString(pullOut.Items[0].Payload)
	if string(decodedPayload) != "hello-from-relay" {
		t.Fatalf("pulled payload = %q", decodedPayload)
	}
	if err := AckSleepIngressRelay(phoneID, srv.URL, "acct_s1", "dev_s1", "e-1", 5000); err == nil || !strings.Contains(err.Error(), "unbound") {
		t.Fatalf("legacy ACK should fail clearly: %v", err)
	}
	second, err := SealSleepEnvelopeSigned(ing.PublicKey(), nodeID, []byte("manual"))
	if err != nil {
		t.Fatal(err)
	}
	if _, err := PostSealedSleepEnvelopeJSON(nodeID, srv.URL, "acct_s1", "dev_s1", second, 5000); err != nil {
		t.Fatal(err)
	}
	manualRaw, err := PullSleepIngressFromRelayJSON(ing, phoneID, srv.URL, "acct_s1", "dev_s1", "", 10, false, 5000)
	if err != nil {
		t.Fatal(err)
	}
	var manual sleepRelayPullJSON
	if err := json.Unmarshal([]byte(manualRaw), &manual); err != nil || len(manual.Items) != 1 {
		t.Fatalf("manual pull: %s %v", manualRaw, err)
	}
	if err := AckSleepIngressRelayV2(restored, phoneID, srv.URL, "acct_s1", "dev_s1", manual.Items[0].EnvelopeDigest, 5000); err == nil {
		t.Fatal("wrong queue ACK succeeded")
	}
	if err := AckSleepIngressRelayV2(ing, phoneID, srv.URL, "acct_s1", "dev_s1", manual.Items[0].EnvelopeDigest, 5000); err != nil {
		t.Fatal(err)
	}
	state, err := ing.ExportState()
	if err != nil {
		t.Fatal(err)
	}
	stateRestored, err := RestoreSleepIngress(state, 16, 512)
	if err != nil {
		t.Fatal(err)
	}
	defer stateRestored.Stop()
	if err := stateRestored.AddTrustedSender(nodeSignPub); err != nil {
		t.Fatal(err)
	}
	replayRaw, err := PullSleepIngressFromRelayJSON(stateRestored, phoneID, srv.URL, "acct_s1", "dev_s1", "", 10, false, 5000)
	if err != nil {
		t.Fatal(err)
	}
	var replay sleepRelayPullJSON
	if err := json.Unmarshal([]byte(replayRaw), &replay); err != nil || len(replay.Items) != 0 || replay.RejectedCount != 2 {
		t.Fatalf("restored replay: %s %v", replayRaw, err)
	}

	ing.Stop()
	if ing.PublicKeyBase64() != "" || ing.PrivateKey() != nil {
		t.Fatal("SleepIngress keys not cleared after Stop")
	}
}
