package mobile

import (
	"bytes"
	"crypto/ed25519"
	"crypto/rand"
	"encoding/json"
	"errors"
	"go/ast"
	"go/parser"
	"go/token"
	"io"
	"net/http"
	"net/http/httptest"
	"path/filepath"
	"strconv"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
)

type testRoomListener struct {
	mu       sync.Mutex
	presence chan string
	states   chan string
	errs     chan string
}

func newTestRoomListener() *testRoomListener {
	return &testRoomListener{
		presence: make(chan string, 32),
		states:   make(chan string, 64),
		errs:     make(chan string, 32),
	}
}

func (l *testRoomListener) OnPresence(snapshotJSON string) {
	select {
	case l.presence <- snapshotJSON:
	default:
	}
}

func (l *testRoomListener) OnState(state string) {
	select {
	case l.states <- state:
	default:
	}
}

func (l *testRoomListener) OnError(message string) {
	select {
	case l.errs <- message:
	default:
	}
}

func (l *testRoomListener) waitState(t *testing.T, want string) {
	t.Helper()
	deadline := time.After(5 * time.Second)
	for {
		select {
		case st := <-l.states:
			if st == want {
				return
			}
		case <-deadline:
			t.Fatalf("timed out waiting for account room state %q", want)
		}
	}
}

func assertAllZero(t *testing.T, name string, b []byte) {
	t.Helper()
	for i, v := range b {
		if v != 0 {
			t.Fatalf("%s byte %d not zeroed (0x%02x)", name, i, v)
		}
	}
}

func TestAccountRoomPresenceNetworkTransitionsAndKeyZeroing(t *testing.T) {
	rs := relaytest.New()
	defer rs.Close()

	phoneA, err := NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	phoneB, err := NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	nodeIdent, err := ident.Generate(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}

	roomKey := make([]byte, 32)
	if _, err := rand.Read(roomKey); err != nil {
		t.Fatal(err)
	}
	// Ensure roomKey is non-zero before testing zeroing.
	roomKey[0] |= 1
	accountID := "acct_mobile_01"

	lisA := newTestRoomListener()
	subA, err := SubscribeAccountRoom(phoneA, accountID, roomKey, rs.URL, lisA)
	if err != nil {
		t.Fatal(err)
	}
	lisA.waitState(t, "connected")

	lisB := newTestRoomListener()
	subB, err := SubscribeAccountRoom(phoneB, accountID, roomKey, rs.URL, lisB)
	if err != nil {
		t.Fatal(err)
	}
	lisB.waitState(t, "connected")

	// Attach a sleep queue so Stop() verifies both subscription and sleep keys are zeroed.
	sq, err := NewSleepIngressQueue(8, 4096)
	if err != nil {
		t.Fatal(err)
	}
	sqPrivAlias := sq.privBytes
	subB.AttachSleepIngress(sq)

	// Publish presence from A -> B decrypts and receives snapshotJSON.
	if err := subA.PublishPresence(nodeIdent.NodeID(), "studio-mac", true, rs.URL); err != nil {
		t.Fatalf("PublishPresence: %v", err)
	}
	select {
	case snapJSON := <-lisB.presence:
		var snap presenceSnapshotOut
		if err := json.Unmarshal([]byte(snapJSON), &snap); err != nil {
			t.Fatalf("unmarshal snapshot: %v", err)
		}
		if snap.AccountID != accountID || len(snap.Nodes) != 1 || snap.Nodes[0].NodeID != nodeIdent.NodeID() || !snap.Nodes[0].Online || snap.Nodes[0].Name != "studio-mac" {
			t.Fatalf("unexpected presence snapshot: %+v", snap)
		}
	case <-time.After(5 * time.Second):
		t.Fatal("timed out waiting for presence snapshot")
	}

	// UpdateNetworkState: invalid state rejected.
	if err := subB.UpdateNetworkState("satellite"); err == nil {
		t.Fatal("unknown network state was accepted")
	}

	// Pause via offline -> transitions to paused.
	if err := subB.UpdateNetworkState(NetworkStateOffline); err != nil {
		t.Fatal(err)
	}
	lisB.waitState(t, "paused")
	if got := subB.NetworkState(); got != NetworkStateOffline {
		t.Fatalf("NetworkState = %q, want offline", got)
	}

	// Resume on cellular -> reconnects and receives replay snapshot immediately.
	if err := subB.UpdateNetworkState(NetworkStateCellular); err != nil {
		t.Fatal(err)
	}
	lisB.waitState(t, "connected")
	select {
	case snapJSON := <-lisB.presence:
		if !strings.Contains(snapJSON, nodeIdent.NodeID()) {
			t.Fatalf("replayed snapshot %q missing node %s", snapJSON, nodeIdent.NodeID())
		}
	case <-time.After(5 * time.Second):
		t.Fatal("timed out waiting for presence replay after cellular resume")
	}

	// Switch cellular -> wifi drops stale socket and reconnects immediately.
	if err := subB.UpdateNetworkState(NetworkStateWifi); err != nil {
		t.Fatal(err)
	}
	lisB.waitState(t, "connected")

	// Tampered ciphertext rejected by DecryptAccountRoomPayload.
	env, err := EncryptAccountRoomPayload(accountID, roomKey, []byte(`{"type":"delta","nodes":[]}`))
	if err != nil {
		t.Fatal(err)
	}
	env[len(env)-1] ^= 0xff
	if _, err := DecryptAccountRoomPayload(accountID, roomKey, env); err == nil {
		t.Fatal("tampered account room payload decrypted")
	}

	// Capture internal key slices before Stop() and prove explicit zeroing.
	roomKeyAlias := subB.roomKey
	encKeyAlias := subB.encKey
	roomTagAlias := subB.roomTag
	signPrivAlias := subB.signPriv
	signPubAlias := subB.signPub

	subB.Stop()
	subB.Stop() // idempotent
	subA.Stop()

	assertAllZero(t, "subB.roomKey", roomKeyAlias)
	assertAllZero(t, "subB.encKey", encKeyAlias)
	assertAllZero(t, "subB.roomTag", roomTagAlias)
	assertAllZero(t, "subB.signPriv", signPrivAlias)
	assertAllZero(t, "subB.signPub", signPubAlias)
	assertAllZero(t, "attached sleepQueue.privBytes", sqPrivAlias)
}

func TestPushDeviceRegistrationAndUnregistration(t *testing.T) {
	phone, err := NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	accountID := "acct_push_01"
	deviceID := "iphone-16-pro-01"

	var mu sync.Mutex
	devices := map[string]pushRegisterRequest{}

	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		const prefix = "/v1/push/devices/"
		if !strings.HasPrefix(r.URL.Path, prefix) {
			http.NotFound(w, r)
			return
		}
		devID := strings.TrimPrefix(r.URL.Path, prefix)
		tsStr := r.Header.Get("X-Pen-Timestamp")
		sigB64 := r.Header.Get("X-Pen-Signature")
		pubB64 := r.Header.Get("X-Pen-Sign-Pub")
		tsMs, err := strconv.ParseInt(tsStr, 10, 64)
		if err != nil {
			http.Error(w, "bad timestamp", http.StatusBadRequest)
			return
		}
		sig, err1 := ident.B64.DecodeString(sigB64)
		pub, err2 := ident.DecodeKey(pubB64)
		if err1 != nil || err2 != nil {
			http.Error(w, "bad auth headers", http.StatusUnauthorized)
			return
		}

		switch r.Method {
		case http.MethodPut:
			var req pushRegisterRequest
			if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
				http.Error(w, "bad json", http.StatusBadRequest)
				return
			}
			msg := PushRegisterMessage(devID, req.AccountID, req.Platform, req.PushToken, req.Environment, tsMs)
			if !ed25519.Verify(pub, msg, sig) || req.Proof != sigB64 || req.TS != tsMs || req.SignPub != pubB64 {
				http.Error(w, "bad signature", http.StatusUnauthorized)
				return
			}
			mu.Lock()
			devices[devID] = req
			mu.Unlock()
			w.Header().Set("Content-Type", "application/json")
			w.WriteHeader(http.StatusCreated)
			json.NewEncoder(w).Encode(pushRegisterResponse{Registered: true, RegisteredAtMs: tsMs})

		case http.MethodDelete:
			acct := r.Header.Get("X-Pen-Account-Id")
			msg := PushUnregisterMessage(devID, acct, tsMs)
			if !ed25519.Verify(pub, msg, sig) {
				http.Error(w, "bad signature", http.StatusUnauthorized)
				return
			}
			mu.Lock()
			_, existed := devices[devID]
			delete(devices, devID)
			mu.Unlock()
			if !existed {
				w.WriteHeader(http.StatusNotFound)
				return
			}
			w.WriteHeader(http.StatusNoContent)
		default:
			w.WriteHeader(http.StatusMethodNotAllowed)
		}
	}))
	defer srv.Close()

	res, err := RegisterPushDevice(phone, srv.URL, accountID, deviceID, PushPlatformIOS, "apns-token-hex-1234", PushEnvSandbox, 5000)
	if err != nil {
		t.Fatalf("RegisterPushDevice: %v", err)
	}
	if !res.Registered || res.StatusCode != http.StatusCreated || res.DeviceID != deviceID || res.RegisteredAtMs <= 0 {
		t.Fatalf("unexpected registration result: %+v", res)
	}

	// Android with default production environment.
	resA, err := RegisterPushDevice(phone, srv.URL, accountID, "pixel-9", PushPlatformAndroid, "fcm-token-abc", "", 5000)
	if err != nil || !resA.Registered {
		t.Fatalf("android register: %+v err=%v", resA, err)
	}
	mu.Lock()
	if got := devices["pixel-9"].Environment; got != PushEnvProduction {
		mu.Unlock()
		t.Fatalf("android default env = %q, want %q", got, PushEnvProduction)
	}
	mu.Unlock()

	// Unregister succeeds, and second unregister (404) is idempotent.
	if err := UnregisterPushDevice(phone, srv.URL, accountID, deviceID, 5000); err != nil {
		t.Fatalf("UnregisterPushDevice: %v", err)
	}
	if err := UnregisterPushDevice(phone, srv.URL, accountID, deviceID, 5000); err != nil {
		t.Fatalf("idempotent UnregisterPushDevice: %v", err)
	}

	// Negative input validation.
	if _, err := RegisterPushDevice(phone, srv.URL, accountID, "../evil", PushPlatformIOS, "tok", "", 5000); err == nil {
		t.Fatal("path traversal deviceId accepted")
	}
	if _, err := RegisterPushDevice(phone, srv.URL, accountID, deviceID, "webpush", "tok", "", 5000); err == nil {
		t.Fatal("invalid platform accepted")
	}
	if _, err := RegisterPushDevice(phone, srv.URL, accountID, deviceID, PushPlatformIOS, "", "", 5000); err == nil {
		t.Fatal("empty pushToken accepted")
	}
	if _, err := RegisterPushDevice(phone, "ftp://bad", accountID, deviceID, PushPlatformIOS, "tok", "", 5000); err == nil {
		t.Fatal("non-http baseURL accepted")
	}
}

func TestSilentBadgeSyncContractAndBounds(t *testing.T) {
	b, err := NewSilentBadgeSync("acct_badge_01", 4, 2, 17, 1764633600000)
	if err != nil {
		t.Fatal(err)
	}
	if !b.Silent || b.TotalCount() != 6 {
		t.Fatalf("unexpected badge sync: %+v", b)
	}
	raw, err := EncodeSilentBadgeSync(b)
	if err != nil {
		t.Fatal(err)
	}
	parsed, err := ParseSilentBadgeSync(raw)
	if err != nil {
		t.Fatal(err)
	}
	if *parsed != *b {
		t.Fatalf("round-trip mismatch: got %+v, want %+v", parsed, b)
	}

	// Negative cases.
	badPayloads := map[string]string{
		"non-silent":       `{"accountId":"acct_1","unreadCount":1,"needsYouCount":0,"seq":1,"sentAtMs":1000,"silent":false}`,
		"unknown field":    `{"accountId":"acct_1","unreadCount":1,"needsYouCount":0,"seq":1,"sentAtMs":1000,"silent":true,"extra":1}`,
		"negative unread":  `{"accountId":"acct_1","unreadCount":-1,"needsYouCount":0,"seq":1,"sentAtMs":1000,"silent":true}`,
		"huge needsYou":    `{"accountId":"acct_1","unreadCount":0,"needsYouCount":9999999,"seq":1,"sentAtMs":1000,"silent":true}`,
		"negative seq":     `{"accountId":"acct_1","unreadCount":0,"needsYouCount":0,"seq":-1,"sentAtMs":1000,"silent":true}`,
		"zero sentAtMs":    `{"accountId":"acct_1","unreadCount":0,"needsYouCount":0,"seq":1,"sentAtMs":0,"silent":true}`,
		"bad accountId":    `{"accountId":"x","unreadCount":0,"needsYouCount":0,"seq":1,"sentAtMs":1000,"silent":true}`,
		"empty":            ``,
	}
	for name, p := range badPayloads {
		if _, err := ParseSilentBadgeSync([]byte(p)); err == nil {
			t.Fatalf("case %q: accepted invalid silent badge sync", name)
		}
	}
	if _, err := ParseSilentBadgeSync(bytes.Repeat([]byte("a"), MaxBadgeSyncBytes+1)); err == nil {
		t.Fatal("oversized badge sync payload accepted")
	}
}

func TestSleepIngressQueueP256EncryptDrainNegativesAndZeroing(t *testing.T) {
	q, err := NewSleepIngressQueue(3, 128)
	if err != nil {
		t.Fatal(err)
	}
	pub := q.PublicKey()
	if len(pub) != 65 || q.PublicKeyBase64() == "" {
		t.Fatalf("unexpected P-256 public key len=%d", len(pub))
	}

	// Restore from raw private key bytes yields identical public key.
	qClone, err := SleepIngressQueueFromPrivateKey(q.privBytes, 3, 128)
	if err != nil {
		t.Fatal(err)
	}
	defer qClone.Stop()
	if !bytes.Equal(qClone.PublicKey(), pub) {
		t.Fatal("restored P-256 keypair produced different public key")
	}

	// Enqueue 3 encrypted envelopes up to maxDepth.
	msgs := [][]byte{[]byte("wake-msg-1"), []byte("wake-msg-2"), []byte("wake-msg-3")}
	for _, m := range msgs {
		env, err := SealSleepEnvelope(pub, m)
		if err != nil {
			t.Fatal(err)
		}
		if err := q.EnqueueEncrypted(env); err != nil {
			t.Fatalf("EnqueueEncrypted: %v", err)
		}
	}
	if q.PendingCount() != 3 {
		t.Fatalf("PendingCount = %d, want 3", q.PendingCount())
	}

	// 4th envelope hits maxDepth cap.
	extraEnv, err := SealSleepEnvelope(pub, []byte("overflow"))
	if err != nil {
		t.Fatal(err)
	}
	if err := q.EnqueueEncrypted(extraEnv); !errors.Is(err, ErrSleepQueueFull) {
		t.Fatalf("overflow error = %v, want ErrSleepQueueFull", err)
	}

	// Drain all 3 in FIFO order.
	res, err := q.Drain()
	if err != nil {
		t.Fatalf("Drain: %v", err)
	}
	if res.Count() != 3 {
		t.Fatalf("Drain Count = %d, want 3", res.Count())
	}
	for i, want := range msgs {
		if got := res.Item(i); !bytes.Equal(got, want) {
			t.Fatalf("item %d = %q, want %q", i, got, want)
		}
	}
	if q.PendingCount() != 0 {
		t.Fatalf("PendingCount after Drain = %d, want 0", q.PendingCount())
	}
	if _, err := q.DrainNext(); !errors.Is(err, io.EOF) {
		t.Fatalf("DrainNext on empty queue = %v, want io.EOF", err)
	}

	// Negative cases: oversized payload, bad version, invalid curve point, tampered tag, wrong recipient key.
	tooBig, err := SealSleepEnvelope(pub, make([]byte, 129))
	if err != nil {
		t.Fatal(err)
	}
	if err := q.EnqueueEncrypted(tooBig); !errors.Is(err, ErrSleepEnvelopeInvalid) {
		t.Fatalf("oversized envelope = %v, want ErrSleepEnvelopeInvalid", err)
	}
	badVer := append([]byte(nil), extraEnv...)
	badVer[0] = 99
	if err := q.EnqueueEncrypted(badVer); !errors.Is(err, ErrSleepEnvelopeInvalid) {
		t.Fatalf("bad version = %v, want ErrSleepEnvelopeInvalid", err)
	}
	badPoint := append([]byte(nil), extraEnv...)
	badPoint[1] = 0x05 // invalid uncompressed point prefix
	if err := q.EnqueueEncrypted(badPoint); !errors.Is(err, ErrSleepEnvelopeInvalid) {
		t.Fatalf("bad curve point = %v, want ErrSleepEnvelopeInvalid", err)
	}

	// Tampered ciphertext passes structural enqueue check but fails AEAD decryption on Drain.
	tampered := append([]byte(nil), extraEnv...)
	tampered[len(tampered)-1] ^= 0x01
	if err := q.EnqueueEncrypted(tampered); err != nil {
		t.Fatalf("enqueue tampered: %v", err)
	}
	if _, err := q.Drain(); !errors.Is(err, ErrSleepEnvelopeInvalid) {
		t.Fatalf("drain tampered = %v, want ErrSleepEnvelopeInvalid", err)
	}

	// Envelope sealed for another recipient fails AEAD decryption.
	otherQ, err := NewSleepIngressQueue(4, 128)
	if err != nil {
		t.Fatal(err)
	}
	defer otherQ.Stop()
	wrongRec, err := SealSleepEnvelope(otherQ.PublicKey(), []byte("for-other"))
	if err != nil {
		t.Fatal(err)
	}
	if err := q.EnqueueEncrypted(wrongRec); err != nil {
		t.Fatal(err)
	}
	if _, err := q.DrainNext(); !errors.Is(err, ErrSleepEnvelopeInvalid) {
		t.Fatalf("drain wrong recipient = %v, want ErrSleepEnvelopeInvalid", err)
	}

	// Enqueue one valid item, capture internal slices, call Stop(), and verify explicit zeroing.
	if err := q.EnqueueEncrypted(extraEnv); err != nil {
		t.Fatal(err)
	}
	privAlias := q.privBytes
	pubAlias := q.pubBytes
	queuedAlias := q.queue[0]

	q.Stop()

	assertAllZero(t, "q.privBytes", privAlias)
	assertAllZero(t, "q.pubBytes", pubAlias)
	assertAllZero(t, "queued envelope", queuedAlias)
	if q.PublicKey() != nil {
		t.Fatal("PublicKey non-nil after Stop")
	}
	if err := q.EnqueueEncrypted(extraEnv); !errors.Is(err, ErrSleepQueueStopped) {
		t.Fatalf("EnqueueEncrypted after Stop = %v, want ErrSleepQueueStopped", err)
	}
	if _, err := q.Drain(); !errors.Is(err, ErrSleepQueueStopped) {
		t.Fatalf("Drain after Stop = %v, want ErrSleepQueueStopped", err)
	}
}

// TestExportedSymbolsAreGomobileCompatible statically checks every exported signature and struct
// field in package mobile to ensure 100% gomobile bind compatibility.
func TestExportedSymbolsAreGomobileCompatible(t *testing.T) {
	files, err := filepath.Glob("*.go")
	if err != nil {
		t.Fatal(err)
	}
	fset := token.NewFileSet()
	exportedStructs := map[string]bool{}
	exportedIfaces := map[string]bool{}
	var parsed []*ast.File
	for _, f := range files {
		if strings.HasSuffix(f, "_test.go") {
			continue
		}
		af, err := parser.ParseFile(fset, f, nil, 0)
		if err != nil {
			t.Fatal(err)
		}
		parsed = append(parsed, af)
		for _, decl := range af.Decls {
			gd, ok := decl.(*ast.GenDecl)
			if !ok || gd.Tok != token.TYPE {
				continue
			}
			for _, spec := range gd.Specs {
				ts := spec.(*ast.TypeSpec)
				if !ts.Name.IsExported() {
					continue
				}
				switch ts.Type.(type) {
				case *ast.StructType:
					exportedStructs[ts.Name.Name] = true
				case *ast.InterfaceType:
					exportedIfaces[ts.Name.Name] = true
				}
			}
		}
	}

	checkType := func(where string, expr ast.Expr) {
		t.Helper()
		switch x := expr.(type) {
		case *ast.Ident:
			switch x.Name {
			case "string", "int", "int64", "float64", "bool", "error", "byte":
				return
			}
			if exportedIfaces[x.Name] {
				return
			}
			t.Fatalf("%s uses non-gomobile type %q", where, x.Name)
		case *ast.ArrayType:
			if x.Len == nil {
				if elt, ok := x.Elt.(*ast.Ident); ok && elt.Name == "byte" {
					return
				}
			}
			t.Fatalf("%s uses non-gomobile slice/array type", where)
		case *ast.StarExpr:
			if id, ok := x.X.(*ast.Ident); ok && exportedStructs[id.Name] {
				return
			}
			t.Fatalf("%s uses non-gomobile pointer type", where)
		default:
			t.Fatalf("%s uses unsupported gomobile type %T", where, expr)
		}
	}

	for _, af := range parsed {
		for _, decl := range af.Decls {
			switch d := decl.(type) {
			case *ast.FuncDecl:
				if !d.Name.IsExported() {
					continue
				}
				if d.Type.Params != nil {
					for _, p := range d.Type.Params.List {
						checkType("func "+d.Name.Name+" param", p.Type)
					}
				}
				if d.Type.Results != nil {
					for _, r := range d.Type.Results.List {
						checkType("func "+d.Name.Name+" result", r.Type)
					}
				}
			case *ast.GenDecl:
				if d.Tok != token.TYPE {
					continue
				}
				for _, spec := range d.Specs {
					ts := spec.(*ast.TypeSpec)
					if !ts.Name.IsExported() {
						continue
					}
					switch st := ts.Type.(type) {
					case *ast.StructType:
						for _, f := range st.Fields.List {
							for _, n := range f.Names {
								if n.IsExported() {
									checkType("struct "+ts.Name.Name+"."+n.Name, f.Type)
								}
							}
						}
					case *ast.InterfaceType:
						for _, m := range st.Methods.List {
							ft, ok := m.Type.(*ast.FuncType)
							if !ok {
								t.Fatalf("interface %s embeds non-method", ts.Name.Name)
							}
							if ft.Params != nil {
								for _, p := range ft.Params.List {
									checkType("interface "+ts.Name.Name+" param", p.Type)
								}
							}
							if ft.Results != nil {
								for _, r := range ft.Results.List {
									checkType("interface "+ts.Name.Name+" result", r.Type)
								}
							}
						}
					}
				}
			}
		}
	}
}
