package phoneoracle

import (
	"bytes"
	"crypto/ecdh"
	"crypto/ed25519"
	"encoding/hex"
	"errors"
	"strings"
	"testing"

	"github.com/goat-si/goat/apps/pen/internal/ident"
)

const (
	offT0   uint64 = 1800000000000
	offHour uint64 = 3600000
	// The phone's P-256 scalar the host fixture below is sealed to.
	offPhoneScalar = "066c7132fdcd49a12430a0d32ab64f397a2c6d887ceb517890471d7a54f14a58"
	// Host Ed25519 public key for seed [9; 32] (crates/goat2-host-mesh offline_trust).
	offHostPub = "fd1724385aa0c75b64fb78cd602fa1d991fdebf76b13c58ed702eac835e9f618"
)

var (
	// Sealed by the host crate (offline_trust::envelope::seal_downlink, host seed [9; 32]): the message "hello from
	// host", sequence 1, request "msg-interop", for device "phone-a" on host "host-1", issued at offT0 for an hour
	// (crates/goat2-host-mesh/src/offline_trust/interop_tests.rs RUST_DOWNLINK_MESSAGE).
	offHostMessage = strings.Join([]string{
		"03010000000000000001000001a3185c5000000001a318933e8000000000000770686f6e652d610006686f73742d3100",
		"0b6d73672d696e7465726f70fd1724385aa0c75b64fb78cd602fa1d991fdebf76b13c58ed702eac835e9f61804fe17dc",
		"7247512e6561e5052d49267d33747160bc70856a3ad8060ff12ad313532659ab27e79997a64366349aff1a75990c24c2",
		"d23d13e660625ac21cb38704643b156a8e3050fd7f481879a42a1f663d89d9a33cf596327eaafc52a34c70047b024edb",
		"2662856ae4a85cfe06c56d48ba4461e88e4bfb0bce6ee0cab7e1aaf5405578b3acb4f845b0c0e3c722cdc7e681ad22a2",
		"7e189f04b3b465d674b2a1891a9a4c05c0886904bfdee404",
	}, "")
	// Sealed by the Go phone (phone seed [7; 32], uplink key [0x42; 32], epoch 1, sequence 1, device "phone-a", host
	// "host-1", request "req-interop", payload "approve:interop"); the host crate opens it in interop_tests.rs
	// (GO_UPLINK).
	offGoUplink = strings.Join([]string{
		"03030000000000000001000001a3185c5000000001a318933e8000000001000770686f6e652d610006686f73742d3100",
		"0b7265712d696e7465726f70ea4a6c63e29c520abef5507b132ec5f9954776aebebe7b92421eea691446d22c62221caa",
		"5c575be9a0956584a33402e6d50c5ce27b6b240c0c9209f8cdff6dbf9dceea8f78c774c4fdf228e0e20d74b2298684df",
		"90d603cb6cc4dc61ae1330c90f3d3a622a69b35e501b582476c87421e4b70f7545a108c420501c6e8cba39d1c8631cb9",
		"adbd8c0e78df5d44526d3b6072838d208ce8f10c2a4cded85d867519c3f7df5a15dfa157495f02",
	}, "")
)

func unhex(t *testing.T, s string) []byte {
	t.Helper()
	b, err := hex.DecodeString(s)
	if err != nil {
		t.Fatal(err)
	}
	return b
}

func seedIdentity(b byte) *ident.Identity {
	sk := ed25519.NewKeyFromSeed(bytes.Repeat([]byte{b}, 32))
	return &ident.Identity{SignPriv: sk, SignPub: sk.Public().(ed25519.PublicKey)}
}

// A downlink the Rust host sealed opens here; any flipped byte or another pinned host is refused.
func TestTheHostsDownlinkOpensAndTamperingIsRefused(t *testing.T) {
	recip, err := ecdh.P256().NewPrivateKey(unhex(t, offPhoneScalar))
	if err != nil {
		t.Fatal(err)
	}
	env, host := unhex(t, offHostMessage), unhex(t, offHostPub)
	h, pt, err := OpenOfflineDownlink(recip, host, env)
	if err != nil {
		t.Fatal(err)
	}
	want := OfflineHeader{Kind: OfflineKindMessage, Seq: 1, IssuedMs: offT0, ExpiresMs: offT0 + offHour,
		DeviceID: "phone-a", HostID: "host-1", RequestID: "msg-interop"}
	if h != want || string(pt) != "hello from host" {
		t.Fatalf("opened %+v %q", h, pt)
	}
	flipped := bytes.Clone(env)
	flipped[len(flipped)-80] ^= 1
	if _, _, err := OpenOfflineDownlink(recip, host, flipped); !errors.Is(err, ErrOfflineUntrusted) {
		t.Fatalf("flipped byte: %v", err)
	}
	if _, _, err := OpenOfflineDownlink(recip, seedIdentity(8).SignPub, env); !errors.Is(err, ErrOfflineUntrusted) {
		t.Fatalf("another host: %v", err)
	}
}

// An approval the phone seals carries the bound header and the phone's signature: the fixture the host crate opens
// and a fresh one are both checked against the header codec and signature rule here.
func TestPhoneApprovalsAreBoundAndSigned(t *testing.T) {
	phone := seedIdentity(7)
	fresh, err := SealOfflineUplink(phone, bytes.Repeat([]byte{0x42}, 32), OfflineHeader{Kind: OfflineKindApproval, Seq: 1,
		IssuedMs: offT0, ExpiresMs: offT0 + offHour, Epoch: 1, DeviceID: "phone-a", HostID: "host-1", RequestID: "req-interop"},
		[]byte("approve:interop"))
	if err != nil {
		t.Fatal(err)
	}
	for name, env := range map[string][]byte{"fixture": unhex(t, offGoUplink), "fresh": fresh} {
		h, at, err := DecodeOfflineHeader(env)
		if err != nil {
			t.Fatalf("%s: %v", name, err)
		}
		want := OfflineHeader{Kind: OfflineKindApproval, Seq: 1, IssuedMs: offT0, ExpiresMs: offT0 + offHour, Epoch: 1,
			DeviceID: "phone-a", HostID: "host-1", RequestID: "req-interop"}
		body, sig := env[:len(env)-ed25519.SignatureSize], env[len(env)-ed25519.SignatureSize:]
		if h != want || !bytes.Equal(env[at:at+ed25519.PublicKeySize], phone.SignPub) ||
			!ed25519.Verify(phone.SignPub, append([]byte(OfflineSigPrefix), body...), sig) {
			t.Fatalf("%s: header %+v or signature not the phone's", name, h)
		}
		if len(env) != len(fresh) || bytes.Contains(env, []byte("approve:interop")) {
			t.Fatalf("%s: %d bytes, payload in the clear or another layout", name, len(env))
		}
	}
	if _, err := SealOfflineUplink(phone, make([]byte, 32), OfflineHeader{Kind: OfflineKindMessage, Seq: 1, IssuedMs: 1,
		ExpiresMs: 2, DeviceID: "d", HostID: "h", RequestID: "r"}, nil); !errors.Is(err, ErrOfflineEnvelopeInvalid) {
		t.Fatalf("a downlink kind was sealed as an uplink: %v", err)
	}
	if _, err := (OfflineHeader{Kind: OfflineKindApproval, Seq: 1, IssuedMs: 1, ExpiresMs: 2 + uint64(OfflineMaxTTLMs),
		DeviceID: "d", HostID: "h", RequestID: "r"}).Encode(); !errors.Is(err, ErrOfflineEnvelopeInvalid) {
		t.Fatalf("a lifetime over seven days was encoded: %v", err)
	}
}
