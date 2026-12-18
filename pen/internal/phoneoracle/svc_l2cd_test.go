package phoneoracle

import (
	"bytes"
	"crypto/ecdh"
	"crypto/ed25519"
	"encoding/binary"
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"testing"
)

// rust_vectors.json is written by the Rust phone core (crates/goat2-mobile-transport tests/svc_l2cd_go_interop.rs).
// These checks read only its envelopes (the Go phone client that also checked the outbox and sleep queue state in it
// was deleted in mobile Pen L3-B).
const svcL2CDRustVectors = "../../../crates/goat2-mobile-transport/tests/fixtures/svc_l2cd/rust_vectors.json"

type svcL2CDRust struct {
	Sleep struct {
		RecipientScalar string `json:"recipientScalar"`
		SenderPub       string `json:"senderPub"`
		PlaintextV1     string `json:"plaintextV1"`
		EnvelopeV1      string `json:"envelopeV1"`
		PlaintextV2     string `json:"plaintextV2"`
		EnvelopeV2      string `json:"envelopeV2"`
	} `json:"sleep"`
	Outbox struct {
		PhoneScalar       string `json:"phoneScalar"`
		PhoneSeed         string `json:"phoneSeed"`
		HostPub           string `json:"hostPub"`
		DeviceID          string `json:"deviceId"`
		HostNodeID        string `json:"hostNodeId"`
		DownlinkMessage   string `json:"downlinkMessage"`
		DownlinkRequestID string `json:"downlinkRequestId"`
		DownlinkSeq       uint64 `json:"downlinkSeq"`
		DownlinkPayload   string `json:"downlinkPayload"`
		DownlinkGrant     string `json:"downlinkGrant"`
		GrantEpoch        uint32 `json:"grantEpoch"`
		GrantKey          string `json:"grantKey"`
		Approval          string `json:"approval"`
		ApprovalRequestID string `json:"approvalRequestId"`
		ApprovalPayload   string `json:"approvalPayload"`
		ApprovalSeq       uint64 `json:"approvalSeq"`
		UplinkKey         string `json:"uplinkKey"`
	} `json:"outbox"`
}

func readSvcL2CDRust(t *testing.T) svcL2CDRust {
	t.Helper()
	raw, err := os.ReadFile(filepath.FromSlash(svcL2CDRustVectors))
	if err != nil {
		t.Fatalf("rust vectors: %v", err)
	}
	var v svcL2CDRust
	if err := json.Unmarshal(raw, &v); err != nil {
		t.Fatal(err)
	}
	return v
}

// The Rust phone's sleep envelopes open here, and its signed one verifies for the recipient under the sender's key.
func TestRustSleepEnvelopesOpenInTheOracle(t *testing.T) {
	s := readSvcL2CDRust(t).Sleep
	recip, err := ecdh.P256().NewPrivateKey(unhex(t, s.RecipientScalar))
	if err != nil {
		t.Fatal(err)
	}
	for name, c := range map[string]struct{ env, plain string }{"v1": {s.EnvelopeV1, s.PlaintextV1}, "v2": {s.EnvelopeV2, s.PlaintextV2}} {
		e, err := ParseSleepEnvelope(unhex(t, c.env), SleepHardPayloadCap)
		if err != nil {
			t.Fatalf("%s: %v", name, err)
		}
		if pt, err := e.Open(recip, SleepHardPayloadCap); err != nil || string(pt) != c.plain {
			t.Fatalf("%s: opened %q %v", name, pt, err)
		}
	}
	e, _ := ParseSleepEnvelope(unhex(t, s.EnvelopeV2), SleepHardPayloadCap)
	if !bytes.Equal(e.SenderPub, unhex(t, s.SenderPub)) || !e.VerifySender(recip.PublicKey().Bytes()) {
		t.Fatal("the rust v2 envelope does not verify under its sender")
	}
}

// The Rust phone's downlinks (sealed by Rust as the host would) open with the oracle's phone side, and the approval
// it sealed opens with the oracle's host side, with every bound header field intact.
func TestRustOfflineEnvelopesOpenInTheOracle(t *testing.T) {
	o := readSvcL2CDRust(t).Outbox
	recip, err := ecdh.P256().NewPrivateKey(unhex(t, o.PhoneScalar))
	if err != nil {
		t.Fatal(err)
	}
	host := unhex(t, o.HostPub)
	h, pt, err := OpenOfflineDownlink(recip, host, unhex(t, o.DownlinkMessage))
	if err != nil || h.Kind != OfflineKindMessage || h.Seq != o.DownlinkSeq || h.RequestID != o.DownlinkRequestID ||
		h.DeviceID != o.DeviceID || h.HostID != o.HostNodeID || string(pt) != o.DownlinkPayload {
		t.Fatalf("rust downlink: %v %+v %q", err, h, pt)
	}
	h, pt, err = OpenOfflineDownlink(recip, host, unhex(t, o.DownlinkGrant))
	if err != nil || h.Kind != OfflineKindUplinkKeyGrant || h.Epoch != o.GrantEpoch || len(pt) != 4+OfflineUplinkKeyLen ||
		binary.BigEndian.Uint32(pt) != o.GrantEpoch || !bytes.Equal(pt[4:], unhex(t, o.GrantKey)) {
		t.Fatalf("rust grant: %v %+v", err, h)
	}
	phone := ed25519.NewKeyFromSeed(unhex(t, o.PhoneSeed)).Public().(ed25519.PublicKey)
	approval := unhex(t, o.Approval)
	h, pt, err = OpenOfflineUplink(phone, unhex(t, o.UplinkKey), approval)
	if err != nil || h.Kind != OfflineKindApproval || h.Seq != o.ApprovalSeq || h.RequestID != o.ApprovalRequestID ||
		h.DeviceID != o.DeviceID || h.HostID != o.HostNodeID || string(pt) != o.ApprovalPayload {
		t.Fatalf("rust approval: %v %+v %q", err, h, pt)
	}
	if _, _, err := OpenOfflineUplink(phone, unhex(t, o.GrantKey), approval); !errors.Is(err, ErrOfflineTampered) {
		t.Fatalf("the approval opened under another uplink key: %v", err)
	}
}

// The host side seals what the phone side opens and opens what it seals, in the layout of the host crate's own
// envelope, and refuses the wrong kind, signer, key and any changed byte.
func TestTheHostSideRoundTripsWithThePhoneSide(t *testing.T) {
	recip, err := ecdh.P256().NewPrivateKey(unhex(t, offPhoneScalar))
	if err != nil {
		t.Fatal(err)
	}
	host, phone := seedIdentity(9), seedIdentity(7)
	down := OfflineHeader{Kind: OfflineKindMessage, Seq: 1, IssuedMs: offT0, ExpiresMs: offT0 + offHour,
		DeviceID: "phone-a", HostID: "host-1", RequestID: "msg-interop"}
	env, err := SealOfflineDownlink(host.SignPriv, recip.PublicKey().Bytes(), down, []byte("hello from host"))
	if err != nil {
		t.Fatal(err)
	}
	// the header and signer are deterministic, the ephemeral key, nonce, ciphertext and signature are not
	rustEnv := unhex(t, offHostMessage)
	_, at, err := DecodeOfflineHeader(rustEnv)
	if err != nil {
		t.Fatal(err)
	}
	if len(env) != len(rustEnv) || !bytes.Equal(env[:at+ed25519.PublicKeySize], rustEnv[:at+ed25519.PublicKeySize]) {
		t.Fatal("the host side's downlink layout differs from the host crate's")
	}
	if h, pt, err := OpenOfflineDownlink(recip, host.SignPub, env); err != nil || h != down || string(pt) != "hello from host" {
		t.Fatalf("own downlink: %v %+v %q", err, h, pt)
	}
	if _, err := SealOfflineDownlink(host.SignPriv, recip.PublicKey().Bytes(), OfflineHeader{Kind: OfflineKindApproval, Seq: 1,
		IssuedMs: 1, ExpiresMs: 2, DeviceID: "d", HostID: "h", RequestID: "r"}, nil); !errors.Is(err, ErrOfflineEnvelopeInvalid) {
		t.Fatalf("an uplink kind was sealed as a downlink: %v", err)
	}
	if _, err := SealOfflineDownlink(host.SignPriv, []byte{4, 1, 2}, down, nil); !errors.Is(err, ErrOfflineEnvelopeInvalid) {
		t.Fatalf("a malformed recipient key was accepted: %v", err)
	}

	key := bytes.Repeat([]byte{0x42}, 32)
	up := OfflineHeader{Kind: OfflineKindApproval, Seq: 1, IssuedMs: offT0, ExpiresMs: offT0 + offHour, Epoch: 1,
		DeviceID: "phone-a", HostID: "host-1", RequestID: "req-interop"}
	fresh, err := SealOfflineUplink(phone, key, up, []byte("approve:interop"))
	if err != nil {
		t.Fatal(err)
	}
	for name, approval := range map[string][]byte{"fixture": unhex(t, offGoUplink), "fresh": fresh} {
		if h, pt, err := OpenOfflineUplink(phone.SignPub, key, approval); err != nil || h != up || string(pt) != "approve:interop" {
			t.Fatalf("%s: %v %+v %q", name, err, h, pt)
		}
		if _, _, err := OpenOfflineUplink(host.SignPub, key, approval); !errors.Is(err, ErrOfflineUntrusted) {
			t.Fatalf("%s: another signer: %v", name, err)
		}
		flipped := bytes.Clone(approval)
		flipped[len(flipped)-ed25519.SignatureSize-1] ^= 1
		if _, _, err := OpenOfflineUplink(phone.SignPub, key, flipped); !errors.Is(err, ErrOfflineUntrusted) {
			t.Fatalf("%s: flipped byte: %v", name, err)
		}
		if _, _, err := OpenOfflineUplink(phone.SignPub, key, approval[:len(approval)-len("approve:interop")-1]); !errors.Is(err, ErrOfflineEnvelopeInvalid) {
			t.Fatalf("%s: truncated: %v", name, err)
		}
		for _, n := range []int{OfflineUplinkKeyLen - 1, OfflineUplinkKeyLen + 1} {
			if _, _, err := OpenOfflineUplink(phone.SignPub, append(bytes.Clone(key), 0)[:n], approval); !errors.Is(err, ErrOfflineEnvelopeInvalid) {
				t.Fatalf("%s: a %d-byte uplink key was used: %v", name, n, err)
			}
		}
	}
	if _, _, err := OpenOfflineUplink(phone.SignPub, key, env); !errors.Is(err, ErrOfflineEnvelopeInvalid) {
		t.Fatalf("a downlink opened as an uplink: %v", err)
	}

	// a key grant carries epoch(4) | uplink key(32) and binds the epoch in its header
	grantHdr := OfflineHeader{Kind: OfflineKindUplinkKeyGrant, Seq: 2, IssuedMs: offT0, ExpiresMs: offT0 + offHour, Epoch: 2,
		DeviceID: "phone-a", HostID: "host-1", RequestID: "uplink-key-2"}
	grantPT := append([]byte{0, 0, 0, 2}, bytes.Repeat([]byte{0x43}, OfflineUplinkKeyLen)...)
	grant, err := SealOfflineDownlink(host.SignPriv, recip.PublicKey().Bytes(), grantHdr, grantPT)
	if err != nil {
		t.Fatal(err)
	}
	if h, pt, err := OpenOfflineDownlink(recip, host.SignPub, grant); err != nil || h != grantHdr || !bytes.Equal(pt, grantPT) {
		t.Fatalf("own grant: %v %+v", err, h)
	}
	edited := bytes.Clone(grant)
	edited[26+3] ^= 1 // the header's epoch
	if _, _, err := OpenOfflineDownlink(recip, host.SignPub, edited); !errors.Is(err, ErrOfflineUntrusted) {
		t.Fatalf("a grant with another epoch opened: %v", err)
	}
}
