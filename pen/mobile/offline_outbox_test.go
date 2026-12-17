package mobile

import (
	"bytes"
	"crypto/ed25519"
	"encoding/hex"
	"encoding/json"
	"errors"
	"strconv"
	"strings"
	"testing"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/phoneoracle"
)

const (
	offT0   int64 = 1800000000000
	offHour int64 = 3600000
	// The phone's P-256 scalar; the host fixtures below are sealed to its public key.
	offPhoneScalar = "066c7132fdcd49a12430a0d32ab64f397a2c6d887ceb517890471d7a54f14a58"
	// Host Ed25519 public key for seed [9; 32] (crates/goat2-host-mesh offline_trust).
	offHostPub = "fd1724385aa0c75b64fb78cd602fa1d991fdebf76b13c58ed702eac835e9f618"
)

// Sealed by the host crate (offline_trust::envelope::seal_downlink) with host seed [9; 32]:
// a message "hello from host" (sequence 1, request "msg-interop") and the grant of uplink key
// [0x42; 32] at epoch 1 (sequence 2), both for device "phone-a" on host "host-1", issued at offT0
// and expiring an hour later.
var (
	offHostMessage = strings.Join([]string{
		"03010000000000000001000001a3185c5000000001a318933e8000000000000770686f6e652d610006686f73742d3100",
		"0b6d73672d696e7465726f70fd1724385aa0c75b64fb78cd602fa1d991fdebf76b13c58ed702eac835e9f61804fe17dc",
		"7247512e6561e5052d49267d33747160bc70856a3ad8060ff12ad313532659ab27e79997a64366349aff1a75990c24c2",
		"d23d13e660625ac21cb38704643b156a8e3050fd7f481879a42a1f663d89d9a33cf596327eaafc52a34c70047b024edb",
		"2662856ae4a85cfe06c56d48ba4461e88e4bfb0bce6ee0cab7e1aaf5405578b3acb4f845b0c0e3c722cdc7e681ad22a2",
		"7e189f04b3b465d674b2a1891a9a4c05c0886904bfdee404",
	}, "")
	offHostGrant = strings.Join([]string{
		"03020000000000000002000001a3185c5000000001a318933e8000000001000770686f6e652d610006686f73742d3100",
		"0c75706c696e6b2d6b65792d31fd1724385aa0c75b64fb78cd602fa1d991fdebf76b13c58ed702eac835e9f61804c295",
		"5bb96fe3870ab7e6683da040cc71e5402a9091b90fa320495cc19673570f3a793e64ed4560d88778fb9860633ca18d04",
		"cf7e1fde28ca99643c95c404049cefe7a1f861e4195100b680779cccfae0d99726af0013f60bba728e8fd0a764469717",
		"b5dbf8271610db055419741a134f9dfc26f5493e7d7d5d6a69120f5cac5c69024c35571f8cbeb7f27336d13dee21be05",
		"30a1f7f8a34d53ac1073654e512b96a7e07da234839f8b1fcf9b1b51886c13bf700042672a63d41c341ddff69d0c",
	}, "")
)

func offUnhex(t *testing.T, s string) []byte {
	t.Helper()
	b, err := hex.DecodeString(s)
	if err != nil {
		t.Fatal(err)
	}
	return b
}

func offSeed(b byte) ed25519.PrivateKey {
	return ed25519.NewKeyFromSeed(bytes.Repeat([]byte{b}, 32))
}

func offPhoneIdentity() *Identity {
	sk := offSeed(7)
	return &Identity{id: &ident.Identity{SignPriv: sk, SignPub: sk.Public().(ed25519.PublicKey)}}
}

func newTestOutbox(t *testing.T, device string, depth, payload int) *OfflineOutbox {
	t.Helper()
	o, err := NewOfflineOutbox(device, "host-1", offUnhex(t, offPhoneScalar), offPhoneIdentity(), offUnhex(t, offHostPub), depth, payload)
	if err != nil {
		t.Fatal(err)
	}
	return o
}

// grantedOutbox is an outbox that opened the host's uplink key grant.
func grantedOutbox(t *testing.T, depth, payload int) *OfflineOutbox {
	t.Helper()
	o := newTestOutbox(t, "phone-a", depth, payload)
	if _, err := o.OpenDownlink(offUnhex(t, offHostGrant), offT0+1); err != nil {
		t.Fatalf("grant: %v", err)
	}
	return o
}

// resignDownlink re-signs a host envelope after an edit, as the host would, so only the AEAD can catch it.
func resignDownlink(t *testing.T, o *OfflineOutbox, env []byte) []byte {
	t.Helper()
	body := append([]byte(nil), env[:len(env)-ed25519.SignatureSize]...)
	msg := append([]byte(phoneoracle.OfflineSigPrefix), o.RecipientPublicKey()...)
	msg = append(msg, body...)
	return append(body, ed25519.Sign(offSeed(9), msg)...)
}

func TestOfflineOpensTheHostsDownlinkAndGrant(t *testing.T) {
	o := newTestOutbox(t, "phone-a", 0, 0)
	d, err := o.OpenDownlink(offUnhex(t, offHostMessage), offT0+1)
	if err != nil {
		t.Fatal(err)
	}
	if d.Kind() != OfflineKindMessage || d.RequestID() != "msg-interop" || d.Sequence() != 1 || string(d.Payload()) != "hello from host" {
		t.Fatalf("opened %d %q %d %q", d.Kind(), d.RequestID(), d.Sequence(), d.Payload())
	}
	// not applied yet (say processing failed): the host's redelivery opens again
	again, err := o.OpenDownlink(offUnhex(t, offHostMessage), offT0+2)
	if err != nil || string(again.Payload()) != "hello from host" {
		t.Fatalf("redelivery before commit: %v", err)
	}
	if err := o.CommitDownlink(again.Sequence()); err != nil {
		t.Fatal(err)
	}
	if _, err := o.OpenDownlink(offUnhex(t, offHostMessage), offT0+2); !errors.Is(err, ErrOfflineReplay) {
		t.Fatalf("replay after commit: %v", err)
	}
	if err := o.CommitDownlink(again.Sequence()); err != nil {
		t.Fatalf("second commit: %v", err)
	}
	g, err := o.OpenDownlink(offUnhex(t, offHostGrant), offT0+3)
	if err != nil || g.Kind() != OfflineKindUplinkKeyGrant || g.Payload() != nil || o.UplinkEpoch() != 1 {
		t.Fatalf("grant: %v epoch %d", err, o.UplinkEpoch())
	}
	if !bytes.Equal(o.st.UplinkKey, bytes.Repeat([]byte{0x42}, 32)) {
		t.Fatal("grant did not install the uplink key")
	}
}

func TestOfflineDownlinkRefusesTamperingAndMisaddressing(t *testing.T) {
	msg := offUnhex(t, offHostMessage)
	o := newTestOutbox(t, "phone-a", 0, 0)

	flipped := append([]byte(nil), msg...)
	flipped[len(flipped)/2] ^= 0x01
	if _, err := o.OpenDownlink(flipped, offT0+1); !errors.Is(err, ErrOfflineUntrusted) {
		t.Fatalf("flipped ciphertext: %v", err)
	}
	// a header edit with a fresh host signature: the AAD binding catches it
	at := bytes.Index(msg, []byte("msg-interop"))
	edited := append([]byte(nil), msg...)
	edited[at] = 'n'
	if _, err := o.OpenDownlink(resignDownlink(t, o, edited), offT0+1); !errors.Is(err, ErrOfflineTampered) {
		t.Fatalf("resigned header edit: %v", err)
	}
	other, err := NewOfflineOutbox("phone-a", "host-1", offUnhex(t, offPhoneScalar), offPhoneIdentity(), offSeed(8).Public().(ed25519.PublicKey), 0, 0)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := other.OpenDownlink(msg, offT0+1); !errors.Is(err, ErrOfflineUntrusted) {
		t.Fatalf("unpinned host: %v", err)
	}
	if _, err := newTestOutbox(t, "phone-b", 0, 0).OpenDownlink(msg, offT0+1); !errors.Is(err, ErrOfflineMisaddressed) {
		t.Fatalf("other device: %v", err)
	}
	if _, err := o.OpenDownlink(msg, offT0+offHour); !errors.Is(err, ErrOfflineExpired) {
		t.Fatalf("expired: %v", err)
	}
	// none of the refusals counted as seen
	if _, err := o.OpenDownlink(msg, offT0+1); err != nil {
		t.Fatalf("valid after refusals: %v", err)
	}
}

func TestOfflineApprovalIsBoundAndSignedForTheHost(t *testing.T) {
	o := grantedOutbox(t, 0, 0)
	seq, err := o.EnqueueApproval("req-1", []byte("accept"), offHour, offT0+10)
	if err != nil || seq != 1 {
		t.Fatalf("enqueue: %d %v", seq, err)
	}
	l, err := o.Lease(10, 30000, offT0+11)
	if err != nil || l.Count() != 1 {
		t.Fatalf("lease: %v", err)
	}
	env := l.Envelope(0)
	h, at, err := phoneoracle.DecodeOfflineHeader(env)
	if err != nil {
		t.Fatal(err)
	}
	want := phoneoracle.OfflineHeader{Kind: OfflineKindApproval, Seq: 1, IssuedMs: uint64(offT0 + 10), ExpiresMs: uint64(offT0 + 10 + offHour), Epoch: 1, DeviceID: "phone-a", HostID: "host-1", RequestID: "req-1"}
	if h != want {
		t.Fatalf("header %+v", h)
	}
	body, sig := env[:len(env)-ed25519.SignatureSize], env[len(env)-ed25519.SignatureSize:]
	if !bytes.Equal(env[at:at+ed25519.PublicKeySize], offPhoneIdentity().id.SignPub) ||
		!ed25519.Verify(offPhoneIdentity().id.SignPub, append([]byte(phoneoracle.OfflineSigPrefix), body...), sig) {
		t.Fatal("approval is not signed by the phone")
	}
	if bytes.Contains(env, []byte("accept")) {
		t.Fatal("approval payload is in the clear")
	}
}

func TestOfflineFirstReplyWinsAndCaps(t *testing.T) {
	o := grantedOutbox(t, 0, 0)
	if _, err := o.EnqueueApproval("req-1", []byte("accept"), offHour, offT0); err != nil {
		t.Fatal(err)
	}
	if _, err := o.EnqueueApproval("req-1", []byte("deny"), offHour, offT0); !errors.Is(err, ErrOfflineAlreadyAnswered) {
		t.Fatalf("second answer: %v", err)
	}
	for i := 1; i < OfflineMaxQueueEntries; i++ {
		if _, err := o.EnqueueApproval("r-"+strconv.Itoa(i), []byte("ok"), offHour, offT0); err != nil {
			t.Fatalf("entry %d: %v", i, err)
		}
	}
	if o.PendingCount() != OfflineMaxQueueEntries {
		t.Fatalf("pending %d", o.PendingCount())
	}
	if _, err := o.EnqueueApproval("one-more", []byte("ok"), offHour, offT0); !errors.Is(err, ErrOfflineQueueFull) {
		t.Fatalf("257th: %v", err)
	}
	big := grantedOutbox(t, 0, 0)
	if _, err := big.EnqueueApproval("max", make([]byte, OfflineMaxPayload), offHour, offT0); err != nil {
		t.Fatalf("64 KiB: %v", err)
	}
	if _, err := big.EnqueueApproval("over", make([]byte, OfflineMaxPayload+1), offHour, offT0); !errors.Is(err, ErrOfflinePayloadTooLarge) {
		t.Fatalf("64 KiB + 1: %v", err)
	}
	if _, err := newTestOutbox(t, "phone-a", 0, 0).EnqueueApproval("r", []byte("ok"), offHour, offT0); !errors.Is(err, ErrOfflineNoUplinkKey) {
		t.Fatalf("before a grant: %v", err)
	}
}

func TestOfflineExpiryAndLeases(t *testing.T) {
	o := grantedOutbox(t, 0, 0)
	if _, err := o.EnqueueApproval("short", []byte("ok"), 1000, offT0); err != nil {
		t.Fatal(err)
	}
	if _, err := o.EnqueueApproval("long", []byte("ok"), offHour, offT0); err != nil {
		t.Fatal(err)
	}
	if n := o.Purge(offT0 + 1000); n != 1 {
		t.Fatalf("purged %d", n)
	}
	first, _ := o.Lease(10, 5000, offT0+1000)
	if first.Count() != 1 || first.RequestID(0) != "long" {
		t.Fatalf("lease %d", first.Count())
	}
	if l, _ := o.Lease(10, 5000, offT0+2000); l.Count() != 0 {
		t.Fatal("re-leased while the lease holds")
	}
	second, _ := o.Lease(10, 5000, offT0+6000)
	if second.Count() != 1 {
		t.Fatal("not re-leased after the lease ran out")
	}
	if _, err := o.Ack(first.Token(), "2", offT0+6001); !errors.Is(err, ErrOfflineUnknownLease) {
		t.Fatalf("stale ack: %v", err)
	}
	if n, err := o.Ack(second.Token(), "2", offT0+6001); err != nil || n != 1 || o.PendingCount() != 0 {
		t.Fatalf("ack: %d %v", n, err)
	}
}

func TestOfflineRevokeFailsClosed(t *testing.T) {
	o := grantedOutbox(t, 0, 0)
	if _, err := o.EnqueueApproval("req-1", []byte("ok"), offHour, offT0); err != nil {
		t.Fatal(err)
	}
	key := o.st.UplinkKey
	tomb := o.Revoke("ws-4401", offT0+5)
	var got offlineTombstone
	if err := json.Unmarshal([]byte(tomb), &got); err != nil || got.Reason != "ws-4401" || got.AtMs != offT0+5 {
		t.Fatalf("tombstone %q: %v", tomb, err)
	}
	if !bytes.Equal(key, make([]byte, 32)) {
		t.Fatal("uplink key not zeroed")
	}
	if o.PendingCount() != 0 || o.RecipientPublicKey() != nil || o.Tombstone() != tomb {
		t.Fatal("revoked outbox still holds state")
	}
	_, e1 := o.EnqueueApproval("req-2", []byte("ok"), offHour, offT0+6)
	_, e2 := o.OpenDownlink(offUnhex(t, offHostMessage), offT0+6)
	_, e3 := o.Lease(1, 1, offT0+6)
	_, e4 := o.ExportSealedState(make([]byte, 32))
	for i, err := range []error{e1, e2, e3, e4} {
		if !errors.Is(err, ErrOfflineRevoked) {
			t.Fatalf("call %d after revoke: %v", i, err)
		}
	}
	if o.Revoke("again", offT0+7) != tomb {
		t.Fatal("a second revoke rewrote the tombstone")
	}
}

func TestOfflineSealedStateNeedsItsKey(t *testing.T) {
	o := grantedOutbox(t, 0, 0)
	if _, err := o.EnqueueApproval("req-1", []byte("accept"), offHour, offT0); err != nil {
		t.Fatal(err)
	}
	dek := bytes.Repeat([]byte{5}, 32)
	sealed, err := o.ExportSealedState(dek)
	if err != nil {
		t.Fatal(err)
	}
	if bytes.Contains(sealed, []byte("req-1")) {
		t.Fatal("sealed state is readable")
	}
	for _, bad := range [][]byte{nil, bytes.Repeat([]byte{6}, 32)} {
		if _, err := RestoreOfflineOutbox(sealed, bad, offPhoneIdentity()); !errors.Is(err, ErrSealedKeyLost) {
			t.Fatalf("restore with a lost key: %v", err)
		}
	}
	back, err := RestoreOfflineOutbox(sealed, dek, offPhoneIdentity())
	if err != nil {
		t.Fatal(err)
	}
	if back.PendingCount() != 1 || back.UplinkEpoch() != 1 {
		t.Fatalf("restored %d entries, epoch %d", back.PendingCount(), back.UplinkEpoch())
	}
	// first reply wins across the restart; the applied grant stays a replay, an uncommitted message does not
	if _, err := back.OpenDownlink(offUnhex(t, offHostMessage), offT0+2); err != nil {
		t.Fatalf("uncommitted message after restore: %v", err)
	}
	if _, err := back.EnqueueApproval("req-1", []byte("deny"), offHour, offT0+1); !errors.Is(err, ErrOfflineAlreadyAnswered) {
		t.Fatalf("answer after restore: %v", err)
	}
	if _, err := back.OpenDownlink(offUnhex(t, offHostGrant), offT0+2); !errors.Is(err, ErrOfflineReplay) {
		t.Fatalf("grant after restore: %v", err)
	}
}
