package mobile

// Go/Rust cross-compatibility fixtures for the Rust port of sleep ingress v2 and the offline outbox
// v3 (crates/goat2-mobile-transport/src/svc). go_vectors.json is written here, from this package's
// code, and verified by the Rust tests; rust_vectors.json is written by the Rust core and verified
// here. Regenerate the Go side with GOAT_SVC_L2CD_WRITE=1 go test -run TestSvcL2CDWriteGoVectors.

import (
	"bytes"
	"crypto/ecdh"
	"crypto/ed25519"
	"crypto/hkdf"
	"crypto/rand"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
)

const (
	l2cdFixtureDir = "../../crates/goat2-mobile-transport/tests/fixtures/svc_l2cd"
	// Sleep recipient scalar and sender seed of the Go vectors.
	l2cdSleepScalar = "0505050505050505050505050505050505050505050505050505050505050505"
	l2cdSenderSeed  = "1111111111111111111111111111111111111111111111111111111111111111"
	// An id that Go's encoding/json escapes (< > & U+2028) and that the offline header allows.
	l2cdEscapedID = "req-<a&b>\u2028"
)

type l2cdSleepVectors struct {
	RecipientScalar string            `json:"recipientScalar"`
	RecipientPub    string            `json:"recipientPub"`
	SenderSeed      string            `json:"senderSeed"`
	SenderPub       string            `json:"senderPub"`
	SenderNodeID    string            `json:"senderNodeId"`
	PlaintextV1     string            `json:"plaintextV1"`
	EnvelopeV1      string            `json:"envelopeV1"`
	PlaintextV2     string            `json:"plaintextV2"`
	EnvelopeV2      string            `json:"envelopeV2"`
	NowMs           int64             `json:"nowMs"`
	State           string            `json:"state"`
	StateConsumed   []string          `json:"stateConsumed"`
	EmptyState      string            `json:"emptyState"`
	Messages        map[string]string `json:"messages"`
}

type l2cdOutboxVectors struct {
	PhoneScalar       string `json:"phoneScalar"`
	PhoneSeed         string `json:"phoneSeed"`
	HostSeed          string `json:"hostSeed"`
	HostPub           string `json:"hostPub"`
	DeviceID          string `json:"deviceId"`
	HostNodeID        string `json:"hostNodeId"`
	T0                int64  `json:"t0"`
	HostCrateMessage  string `json:"hostCrateMessage,omitempty"`
	HostCrateGrant    string `json:"hostCrateGrant"`
	DownlinkMessage   string `json:"downlinkMessage"`
	DownlinkRequestID string `json:"downlinkRequestId"`
	DownlinkSeq       int64  `json:"downlinkSeq"`
	DownlinkPayload   string `json:"downlinkPayload"`
	DownlinkGrant     string `json:"downlinkGrant"`
	GrantEpoch        int64  `json:"grantEpoch"`
	GrantKey          string `json:"grantKey"`
	Approval          string `json:"approval"`
	ApprovalRequestID string `json:"approvalRequestId"`
	ApprovalPayload   string `json:"approvalPayload"`
	ApprovalSeq       int64  `json:"approvalSeq"`
	UplinkKey         string `json:"uplinkKey"`
	Dek               string `json:"dek"`
	SealedState       string `json:"sealedState"`
	StatePlain        string `json:"statePlain"`
	TombstoneReason   string `json:"tombstoneReason"`
	TombstoneAtMs     int64  `json:"tombstoneAtMs"`
	Tombstone         string `json:"tombstone"`
}

type l2cdVectors struct {
	Sleep  l2cdSleepVectors  `json:"sleep"`
	Outbox l2cdOutboxVectors `json:"outbox"`
}

// The canonical relay messages both sides must produce byte for byte.
var l2cdMessageInputs = struct {
	device, account, digest, cursor, acks string
	limit                                 int
	ts                                    int64
}{"device-1", "acct_1", "q2V5", "cursor-1", "id-1,id-2", 64, 1800000000123}

func l2cdMessages() map[string]string {
	in := l2cdMessageInputs
	return map[string]string{
		"post": hex.EncodeToString(SleepIngressPostMessage(in.device, in.account, in.digest, in.ts)),
		"pull": hex.EncodeToString(SleepIngressPullMessage(in.device, in.account, in.cursor, in.limit, in.ts)),
		"ack":  hex.EncodeToString(SleepIngressAckMessage(in.device, in.account, in.acks, in.ts)),
	}
}

func l2cdSigner(t *testing.T, seedHex string) *Identity {
	t.Helper()
	sk := ed25519.NewKeyFromSeed(offUnhex(t, seedHex))
	return &Identity{id: &ident.Identity{SignPriv: sk, SignPub: sk.Public().(ed25519.PublicKey)}}
}

// l2cdSealDownlink seals a host-to-phone envelope as the host does (offline_trust::envelope::seal_downlink).
func l2cdSealDownlink(t *testing.T, host ed25519.PrivateKey, recipientPub []byte, h offlineHeader, plaintext []byte) []byte {
	t.Helper()
	hdr, err := h.encode()
	if err != nil {
		t.Fatal(err)
	}
	recip, err := ecdh.P256().NewPublicKey(recipientPub)
	if err != nil {
		t.Fatal(err)
	}
	eph, err := ecdh.P256().GenerateKey(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	shared, err := eph.ECDH(recip)
	if err != nil {
		t.Fatal(err)
	}
	ephPub := eph.PublicKey().Bytes()
	key, err := hkdf.Key(sha256.New, shared, append(append([]byte(nil), ephPub...), recipientPub...), offlineDownlinkInfo, 32)
	if err != nil {
		t.Fatal(err)
	}
	gcm, err := offlineGCM(key)
	if err != nil {
		t.Fatal(err)
	}
	nonce := make([]byte, gcm.NonceSize())
	if _, err := rand.Read(nonce); err != nil {
		t.Fatal(err)
	}
	signer := []byte(host.Public().(ed25519.PublicKey))
	out := append(append(append(append([]byte(nil), hdr...), signer...), ephPub...), nonce...)
	out = gcm.Seal(out, nonce, plaintext, offlineAAD(hdr, signer, ephPub, recipientPub))
	msg := append(append([]byte(offlineSigPrefix), recipientPub...), out...)
	return append(out, ed25519.Sign(host, msg)...)
}

// l2cdOpenUplink verifies and decrypts a phone-to-host approval as the host does (open_uplink).
func l2cdOpenUplink(phonePub, uplinkKey, env []byte) (offlineHeader, []byte, error) {
	h, at, err := decodeOfflineHeader(env)
	if err != nil {
		return h, nil, err
	}
	if h.kind != OfflineKindApproval || len(env) < at+ed25519.PublicKeySize+offlineUplinkSaltLen+sleepGCMNonceLen+sleepGCMTagLen+ed25519.SignatureSize {
		return h, nil, ErrOfflineEnvelopeInvalid
	}
	signer := env[at : at+ed25519.PublicKeySize]
	if !bytes.Equal(signer, phonePub) {
		return h, nil, ErrOfflineUntrusted
	}
	body, sig := env[:len(env)-ed25519.SignatureSize], env[len(env)-ed25519.SignatureSize:]
	if !ed25519.Verify(ed25519.PublicKey(phonePub), append([]byte(offlineSigPrefix), body...), sig) {
		return h, nil, ErrOfflineUntrusted
	}
	salt := body[at+ed25519.PublicKeySize : at+ed25519.PublicKeySize+offlineUplinkSaltLen]
	sealed := body[at+ed25519.PublicKeySize+offlineUplinkSaltLen:]
	key, err := hkdf.Key(sha256.New, uplinkKey, salt, offlineUplinkInfo, 32)
	if err != nil {
		return h, nil, err
	}
	gcm, err := offlineGCM(key)
	if err != nil {
		return h, nil, err
	}
	pt, err := gcm.Open(nil, sealed[:sleepGCMNonceLen], sealed[sleepGCMNonceLen:], offlineAAD(body[:at], signer))
	if err != nil {
		return h, nil, ErrOfflineTampered
	}
	return h, pt, nil
}

func l2cdOpenState(t *testing.T, sealed, dek []byte) []byte {
	t.Helper()
	gcm, err := offlineGCM(dek)
	if err != nil {
		t.Fatal(err)
	}
	plain, err := gcm.Open(nil, sealed[:gcm.NonceSize()], sealed[gcm.NonceSize():], []byte(offlineStateAAD))
	if err != nil {
		t.Fatalf("open sealed state: %v", err)
	}
	return plain
}

func TestSvcL2CDWriteGoVectors(t *testing.T) {
	if os.Getenv("GOAT_SVC_L2CD_WRITE") != "1" {
		t.Skip("writes go_vectors.json only when GOAT_SVC_L2CD_WRITE=1; the committed file is verified by the Rust tests")
	}
	var v l2cdVectors

	// sleep ingress v2
	q, err := SleepIngressQueueFromPrivateKey(offUnhex(t, l2cdSleepScalar), 0, 0)
	if err != nil {
		t.Fatal(err)
	}
	sender := l2cdSigner(t, l2cdSenderSeed)
	s := &v.Sleep
	s.RecipientScalar, s.RecipientPub = l2cdSleepScalar, hex.EncodeToString(q.PublicKey())
	s.SenderSeed, s.SenderPub, s.SenderNodeID = l2cdSenderSeed, hex.EncodeToString(sender.id.SignPub), ident.NodeID(sender.id.SignPub)
	s.PlaintextV1, s.PlaintextV2 = "sleep v1 from go", "sleep v2 from go <&>"
	v1, err := SealSleepEnvelope(q.PublicKey(), []byte(s.PlaintextV1))
	if err != nil {
		t.Fatal(err)
	}
	v2, err := SealSleepEnvelopeSigned(q.PublicKey(), sender, []byte(s.PlaintextV2))
	if err != nil {
		t.Fatal(err)
	}
	s.EnvelopeV1, s.EnvelopeV2 = hex.EncodeToString(v1), hex.EncodeToString(v2)
	empty, err := q.ExportState()
	if err != nil {
		t.Fatal(err)
	}
	s.EmptyState = string(empty)
	q.mu.Lock()
	for _, env := range [][]byte{v1, v2, []byte("third")} {
		d := sha256.Sum256(env)
		q.recordDigestLocked(d)
		s.StateConsumed = append(s.StateConsumed, ident.B64.EncodeToString(d[:]))
	}
	q.mu.Unlock()
	state, err := q.ExportState()
	if err != nil {
		t.Fatal(err)
	}
	s.State, s.NowMs, s.Messages = string(state), time.Now().UnixMilli(), l2cdMessages()

	// offline outbox v3
	o := &v.Outbox
	o.PhoneScalar, o.PhoneSeed, o.HostSeed, o.HostPub = offPhoneScalar, strings.Repeat("07", 32), strings.Repeat("09", 32), offHostPub
	o.DeviceID, o.HostNodeID, o.T0 = "phone-a", "host-1", offT0
	o.HostCrateMessage, o.HostCrateGrant = offHostMessage, offHostGrant
	box := grantedOutbox(t, 0, 0) // opened the host crate's grant: epoch 1, key 0x42 x 32
	host := offSeed(9)
	o.DownlinkRequestID, o.DownlinkSeq, o.DownlinkPayload = l2cdEscapedID, 3, "hello from go"
	msg := l2cdSealDownlink(t, host, box.RecipientPublicKey(), offlineHeader{kind: OfflineKindMessage, seq: 3, issuedMs: uint64(offT0), expiresMs: uint64(offT0 + offHour), deviceID: "phone-a", hostID: "host-1", requestID: l2cdEscapedID}, []byte(o.DownlinkPayload))
	o.DownlinkMessage = hex.EncodeToString(msg)
	if _, err := box.OpenDownlink(msg, offT0+1); err != nil {
		t.Fatalf("go opens its own downlink: %v", err)
	}
	if err := box.CommitDownlink(3); err != nil {
		t.Fatal(err)
	}
	o.ApprovalRequestID, o.ApprovalPayload, o.UplinkKey = "approve-1", `{"decision":"allow"}`, strings.Repeat("42", 32)
	seq, err := box.EnqueueApproval(o.ApprovalRequestID, []byte(o.ApprovalPayload), offHour, offT0+10)
	if err != nil {
		t.Fatal(err)
	}
	lease, err := box.Lease(1, offHour, offT0+11)
	if err != nil || lease.Count() != 1 {
		t.Fatalf("lease: %v", err)
	}
	o.Approval, o.ApprovalSeq = hex.EncodeToString(lease.Envelope(0)), seq
	if _, err := box.EnqueueApproval(l2cdEscapedID, []byte("old epoch"), offHour, offT0+12); err != nil {
		t.Fatal(err)
	}
	// rotate to epoch 2: both epoch-1 approvals drop, their answers stay
	o.GrantEpoch, o.GrantKey = 2, strings.Repeat("43", 32)
	grantPT := append([]byte{0, 0, 0, 2}, offUnhex(t, o.GrantKey)...)
	grant := l2cdSealDownlink(t, host, box.RecipientPublicKey(), offlineHeader{kind: OfflineKindUplinkKeyGrant, seq: 4, issuedMs: uint64(offT0), expiresMs: uint64(offT0 + offHour), epoch: 2, deviceID: "phone-a", hostID: "host-1", requestID: "uplink-key-2"}, grantPT)
	o.DownlinkGrant = hex.EncodeToString(grant)
	if _, err := box.OpenDownlink(grant, offT0+13); err != nil || box.PendingCount() != 0 {
		t.Fatalf("rotation: %v, pending %d", err, box.PendingCount())
	}
	if _, err := box.EnqueueApproval("approve-2", []byte("epoch two"), offHour, offT0+14); err != nil {
		t.Fatal(err)
	}
	if _, err := box.EnqueueApproval("approve-3", []byte("epoch two, leased"), offHour, offT0+15); err != nil {
		t.Fatal(err)
	}
	if l, err := box.Lease(1, offHour, offT0+16); err != nil || l.Count() != 1 {
		t.Fatalf("lease 2: %v", err)
	}
	dek := bytes.Repeat([]byte{0x5a}, 32)
	sealed, err := box.ExportSealedState(dek)
	if err != nil {
		t.Fatal(err)
	}
	o.Dek, o.SealedState, o.StatePlain = hex.EncodeToString(dek), hex.EncodeToString(sealed), string(l2cdOpenState(t, sealed, dek))
	o.TombstoneReason, o.TombstoneAtMs = "close 4401 <host refused>", offT0+20
	o.Tombstone = box.Revoke(o.TombstoneReason, o.TombstoneAtMs)

	out, err := json.MarshalIndent(&v, "", "  ")
	if err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(l2cdFixtureDir, "go_vectors.json"), append(out, '\n'), 0o644); err != nil {
		t.Fatal(err)
	}
}

func l2cdReadRust(t *testing.T) l2cdVectors {
	t.Helper()
	raw, err := os.ReadFile(filepath.Join(l2cdFixtureDir, "rust_vectors.json"))
	if err != nil {
		t.Fatalf("rust vectors: %v", err)
	}
	var v l2cdVectors
	if err := json.Unmarshal(raw, &v); err != nil {
		t.Fatal(err)
	}
	return v
}

func TestSvcL2CDGoOpensRustSleepEnvelopesAndState(t *testing.T) {
	s := l2cdReadRust(t).Sleep
	q, err := SleepIngressQueueFromPrivateKey(offUnhex(t, s.RecipientScalar), 0, 0)
	if err != nil {
		t.Fatal(err)
	}
	if hex.EncodeToString(q.PublicKey()) != s.RecipientPub {
		t.Fatal("recipient public key differs")
	}
	v1, v2 := offUnhex(t, s.EnvelopeV1), offUnhex(t, s.EnvelopeV2)
	// before any trust is configured both versions open
	if pt, err := q.OpenSealedEnvelope(v1); err != nil || string(pt) != s.PlaintextV1 {
		t.Fatalf("v1 before pinning: %q %v", pt, err)
	}
	if ident.NodeID(offUnhex(t, s.SenderPub)) != s.SenderNodeID {
		t.Fatal("sender nodeId is not the hash of its key")
	}
	if err := q.AddTrustedSender(offUnhex(t, s.SenderPub)); err != nil {
		t.Fatal(err)
	}
	if _, err := q.OpenSealedEnvelope(v1); !errors.Is(err, ErrSleepEnvelopeUntrusted) {
		t.Fatalf("v1 after pinning: %v", err)
	}
	if pt, err := q.OpenSealedEnvelope(v2); err != nil || string(pt) != s.PlaintextV2 {
		t.Fatalf("v2: %q %v", pt, err)
	}
	tampered := append([]byte(nil), v2...)
	tampered[len(tampered)-1] ^= 1
	if _, err := q.OpenSealedEnvelope(tampered); err == nil {
		t.Fatal("tampered v2 opened")
	}
	if _, err := q.OpenSealedEnvelope(v2[:len(v2)-1]); err == nil {
		t.Fatal("truncated v2 opened")
	}

	restored, err := SleepIngressQueueFromState([]byte(s.State), 0, 0)
	if err != nil {
		t.Fatalf("restore rust state: %v", err)
	}
	if hex.EncodeToString(restored.PublicKey()) != s.RecipientPub {
		t.Fatal("restored key differs")
	}
	restored.mu.Lock()
	for _, d := range s.StateConsumed {
		raw, err := ident.B64.DecodeString(d)
		if err != nil || len(raw) != sha256.Size {
			t.Fatalf("digest %q", d)
		}
		if !restored.isDigestSeenLocked([sha256.Size]byte(raw)) {
			t.Fatalf("consumed digest %s lost", d)
		}
	}
	n := len(restored.seenDigestOrder)
	restored.mu.Unlock()
	if n != len(s.StateConsumed) || n == 0 {
		t.Fatalf("restored %d consumed digests, want %d", n, len(s.StateConsumed))
	}
	if empty, err := SleepIngressQueueFromState([]byte(s.EmptyState), 0, 0); err != nil || len(empty.seenDigestOrder) != 0 {
		t.Fatalf("empty rust state: %v", err)
	}
	for k, want := range l2cdMessages() {
		if s.Messages[k] != want {
			t.Fatalf("%s message differs: rust %s go %s", k, s.Messages[k], want)
		}
	}
}

func TestSvcL2CDGoOpensRustOutboxArtifacts(t *testing.T) {
	o := l2cdReadRust(t).Outbox
	box, err := NewOfflineOutbox(o.DeviceID, o.HostNodeID, offUnhex(t, o.PhoneScalar), l2cdSigner(t, o.PhoneSeed), offUnhex(t, o.HostPub), 0, 0)
	if err != nil {
		t.Fatal(err)
	}
	msg := offUnhex(t, o.DownlinkMessage)
	d, err := box.OpenDownlink(msg, o.T0+1)
	if err != nil || d.Kind() != OfflineKindMessage || d.RequestID() != o.DownlinkRequestID || d.Sequence() != o.DownlinkSeq || string(d.Payload()) != o.DownlinkPayload {
		t.Fatalf("rust downlink: %v", err)
	}
	// a re-signed edit reaches the AEAD, which refuses it; a cut envelope is refused before it
	edited := append([]byte(nil), msg...)
	edited[len(edited)-ed25519.SignatureSize-1] ^= 1
	if _, err := box.OpenDownlink(resignDownlink(t, box, edited), o.T0+1); !errors.Is(err, ErrOfflineTampered) {
		t.Fatalf("tampered tag: %v", err)
	}
	if _, err := box.OpenDownlink(msg[:len(msg)-ed25519.SignatureSize-sleepGCMTagLen-sleepGCMNonceLen], o.T0+1); !errors.Is(err, ErrOfflineEnvelopeInvalid) {
		t.Fatalf("truncated: %v", err)
	}
	g, err := box.OpenDownlink(offUnhex(t, o.DownlinkGrant), o.T0+2)
	if err != nil || g.Kind() != OfflineKindUplinkKeyGrant || box.UplinkEpoch() != o.GrantEpoch || hex.EncodeToString(box.st.UplinkKey) != o.GrantKey {
		t.Fatalf("rust grant: %v epoch %d", err, box.UplinkEpoch())
	}

	phonePub := l2cdSigner(t, o.PhoneSeed).id.SignPub
	h, pt, err := l2cdOpenUplink(phonePub, offUnhex(t, o.UplinkKey), offUnhex(t, o.Approval))
	if err != nil || h.requestID != o.ApprovalRequestID || int64(h.seq) != o.ApprovalSeq || string(pt) != o.ApprovalPayload || h.deviceID != o.DeviceID || h.hostID != o.HostNodeID {
		t.Fatalf("rust approval: %v %+v %q", err, h, pt)
	}

	sealed, dek := offUnhex(t, o.SealedState), offUnhex(t, o.Dek)
	if plain := l2cdOpenState(t, sealed, dek); string(plain) != o.StatePlain {
		t.Fatalf("sealed state plaintext differs from the recorded one")
	}
	restored, err := RestoreOfflineOutbox(sealed, dek, l2cdSigner(t, o.PhoneSeed))
	if err != nil {
		t.Fatalf("restore rust state: %v", err)
	}
	again, err := json.Marshal(&restored.st)
	if err != nil {
		t.Fatal(err)
	}
	if string(again) != o.StatePlain {
		t.Fatalf("go re-encodes the rust state differently:\n go:   %s\n rust: %s", again, o.StatePlain)
	}
	if restored.PendingCount() == 0 || len(restored.st.Answered) < 2 || len(restored.st.SeenDown) == 0 {
		t.Fatalf("rust state lost content: pending %d answered %d seen %d", restored.PendingCount(), len(restored.st.Answered), len(restored.st.SeenDown))
	}
	if _, err := RestoreOfflineOutbox(sealed, bytes.Repeat([]byte{1}, 32), l2cdSigner(t, o.PhoneSeed)); !errors.Is(err, ErrSealedKeyLost) {
		t.Fatalf("wrong data key: %v", err)
	}
	if got := restored.Revoke(o.TombstoneReason, o.TombstoneAtMs); got != o.Tombstone {
		t.Fatalf("tombstone: go %s rust %s", got, o.Tombstone)
	}
}
