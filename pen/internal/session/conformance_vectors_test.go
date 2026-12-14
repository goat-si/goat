package session

import (
	"bytes"
	"context"
	"crypto/mlkem"
	"crypto/mlkem/mlkemtest"
	"encoding/hex"
	"encoding/json"
	"errors"
	"flag"
	"os"
	"path/filepath"
	"reflect"
	"strings"
	"testing"

	"github.com/flynn/noise"
	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

var updateConformance = flag.Bool("update-conformance", false, "rewrite pen/conformance-vectors/01-noise-handshake.json")

const conformanceNoisePath = "../../conformance-vectors/01-noise-handshake.json"

type conformanceTranscript struct {
	Kind              int    `json:"kind"`
	Prologue          string `json:"prologue"`
	PSK               string `json:"psk,omitempty"`
	InitiatorEphPriv  string `json:"initiatorEphemeralPriv"`
	ResponderEphPriv  string `json:"responderEphemeralPriv"`
	Payload1          string `json:"payload1"`
	Message1          string `json:"message1"`
	Payload2          string `json:"payload2"`
	Message2          string `json:"message2"`
	HandshakeHash     string `json:"handshakeHash"`
	SplitKeyI2R       string `json:"splitKeyInitiatorToResponder"`
	SplitKeyR2I       string `json:"splitKeyResponderToInitiator"`
	KeyConfirmation   string `json:"keyConfirmation"`
	InitiatorRecordPT string `json:"initiatorRecordPlaintext"`
	InitiatorRecord   string `json:"initiatorRecord"`
	ResponderRecordPT string `json:"responderRecordPlaintext"`
	ResponderRecord   string `json:"responderRecord"`
	RekeyInterval     uint64 `json:"rekeyInterval"`
	Hybrid            bool   `json:"hybrid"`
	MLKEMSeed         string `json:"mlkemSeed,omitempty"`
	MLKEMRandom       string `json:"mlkemEncapsulationRandom,omitempty"`
	MLKEMEncapKey     string `json:"mlkemEncapsulationKey,omitempty"`
	MLKEMCiphertext   string `json:"mlkemCiphertext,omitempty"`
	KEMRecord         string `json:"kemRecord,omitempty"`
	SharedSecret      string `json:"mlkemSharedSecret,omitempty"`
	HybridKeyI2R      string `json:"hybridKeyInitiatorToResponder,omitempty"`
	HybridKeyR2I      string `json:"hybridKeyResponderToInitiator,omitempty"`
}

type conformanceRekeyVector struct {
	InitialKey     string `json:"initialKey"`
	RekeyedKey     string `json:"rekeyedKey"`
	DoubleRekeyKey string `json:"doubleRekeyKey"`
	Interval65536  uint64 `json:"interval65536"`
	LegacyInterval uint64 `json:"legacyInterval"`
	// Sample ciphertexts proving exact REKEY() at nonce 65536 (first rekey) and 131072 (second rekey)
	// with monotonically increasing nonces (nonce does NOT reset on rekey).
	NonceBeforeFirstRekey uint64 `json:"nonceBeforeFirstRekey"`
	CipherBeforeFirst     string `json:"cipherBeforeFirst"`
	NonceAfterFirstRekey  uint64 `json:"nonceAfterFirstRekey"`
	CipherAfterFirst      string `json:"cipherAfterFirst"`
	NonceAfterSecondRekey uint64 `json:"nonceAfterSecondRekey"`
	CipherAfterSecond     string `json:"cipherAfterSecond"`
	SamplePlaintext       string `json:"samplePlaintext"`
}

type conformancePayloadOverflow struct {
	MaxPayloadBytes     int    `json:"maxPayloadBytes"`
	DroppedRekeyKeptPQ  string `json:"droppedRekeyKeptPQ"`
	DroppedRekeyAndPQ   string `json:"droppedRekeyAndPQ"`
	RequireModeFails    bool   `json:"requireModeFails"`
}

type conformanceExplainedRefusal struct {
	Reason           string `json:"reason"`
	InitiatorEphPriv string `json:"initiatorEphemeralPriv"`
	ResponderEphPriv string `json:"responderEphemeralPriv"`
	Payload1         string `json:"payload1"`
	Message1         string `json:"message1"`
	Payload2         string `json:"payload2"`
	Message2         string `json:"message2"`
	CloseCode        uint16 `json:"closeCode"`
}

type conformanceServicePair struct {
	ServiceName string                `json:"serviceName"`
	Secret      string                `json:"secret"`
	InviteID    string                `json:"inviteId"`
	PSK         string                `json:"psk"`
	Transcript  conformanceTranscript `json:"transcript"`
	SAS         string                `json:"sas"`
	SASText     string                `json:"sasText"`
	Code        string                `json:"code"`
	Boundary    []struct {
		SASPrefix string `json:"sasPrefix"`
		Code      string `json:"code"`
	} `json:"boundaryCodes"`
}

type conformanceNegativeCase struct {
	Name             string `json:"name"`
	Kind             string `json:"kind"`
	InputHex         string `json:"inputHex,omitempty"`
	Payload          string `json:"payload,omitempty"`
	ExpectedCode     uint16 `json:"expectedCode"`
	ExpectedRejected bool   `json:"expectedRejected"`
}

type conformanceNoiseFile struct {
	Schema                  string                        `json:"schema"`
	Description             string                        `json:"description"`
	Responder               keyVector                     `json:"responder"`
	Initiator               keyVector                     `json:"initiator"`
	InviteSecret            string                        `json:"inviteSecret"`
	InviteID                string                        `json:"inviteId"`
	JoinPSK                 string                        `json:"joinPsk"`
	IKClassical             conformanceTranscript         `json:"ikClassical"`
	IKRekey65536            conformanceTranscript         `json:"ikRekey65536"`
	IKHybridMLKEM768        conformanceTranscript         `json:"ikHybridMlkem768"`
	IKHybridRekey65536      conformanceTranscript         `json:"ikHybridRekey65536"`
	IKHybridClassicFallback conformanceTranscript         `json:"ikHybridClassicalFallback"`
	IKpsk2Join              conformanceTranscript         `json:"ikpsk2Join"`
	IKpsk2ServicePair       conformanceServicePair        `json:"ikpsk2ServicePair"`
	RekeyBoundaries         conformanceRekeyVector        `json:"rekeyBoundaries"`
	PayloadOverflow         conformancePayloadOverflow    `json:"payloadOverflow"`
	ExplainedRefusals       []conformanceExplainedRefusal `json:"explainedRefusals"`
	NegativeCases           []conformanceNegativeCase     `json:"negativeCases"`
}

func runConformanceTranscript(
	t *testing.T,
	kind byte,
	resp, init *ident.Identity,
	psk []byte,
	payload Payload,
	ie, re []byte,
	initMode, respMode PQMode,
	kem kemSource,
	offerRekey bool,
	mlkemSeed, mlkemRand []byte,
) conformanceTranscript {
	t.Helper()
	ctx := context.Background()
	a, b := relay.Pipe()
	ra, rb := &recorder{Conn: a}, &recorder{Conn: b}
	rc := make(chan *Secure, 1)
	go func() {
		s, err := respond(ctx, rb, resp, resp.NodeID(), func(byte, []byte, Payload) ([]byte, error) { return psk, nil },
			hsOpts{pq: respMode, rng: bytes.NewReader(re), kem: kem, offerRekey: offerRekey})
		if err != nil {
			t.Error(err)
		}
		rc <- s
	}()
	is, err := initiate(ctx, ra, kind, resp.NodeID(), resp.NoisePub, init, psk, payload,
		hsOpts{pq: initMode, rng: bytes.NewReader(ie), kem: kem, offerRekey: offerRekey})
	if err != nil {
		t.Fatal(err)
	}
	rs := <-rc
	if !bytes.Equal(is.HandshakeHash, rs.HandshakeHash) || len(is.HandshakeHash) != 32 {
		t.Fatalf("handshake hash mismatch")
	}

	// Capture classical Noise Split() keys offline by replaying message1/message2 on the initiator side.
	hsReplay, err := newHS(kind, resp, init, psk, ie)
	if err != nil {
		t.Fatal(err)
	}
	line, _, err := withOffer(payload, initMode, offerRekey)
	if err != nil {
		t.Fatal(err)
	}
	if _, _, _, err := hsReplay.WriteMessage(nil, line); err != nil {
		t.Fatal(err)
	}
	p2Actual, splitI2R, splitR2I, err := hsReplay.ReadMessage(nil, rb.sent[0])
	if err != nil {
		t.Fatal(err)
	}
	skI2R, skR2I := splitI2R.UnsafeKey(), splitR2I.UnsafeKey()

	i2rFinal, r2iFinal := is.send.UnsafeKey(), is.recv.UnsafeKey()
	ipt, rpt := []byte("ping from the initiator"), []byte("pong from the responder")
	if err := is.Send(ipt); err != nil {
		t.Fatal(err)
	}
	if got, err := rs.Recv(ctx); err != nil || !bytes.Equal(got, ipt) {
		t.Fatalf("initiator record failed: %v", err)
	}
	if err := rs.Send(rpt); err != nil {
		t.Fatal(err)
	}
	if got, err := is.Recv(ctx); err != nil || !bytes.Equal(got, rpt) {
		t.Fatalf("responder record failed: %v", err)
	}

	sent := ra.sent[1:]
	tr := conformanceTranscript{
		Kind:              int(kind),
		Prologue:          hex.EncodeToString(Prologue(resp.NodeID(), kind)),
		InitiatorEphPriv:  hex.EncodeToString(ie),
		ResponderEphPriv:  hex.EncodeToString(re),
		Payload1:          string(line),
		Message1:          hex.EncodeToString(ra.sent[0]),
		Payload2:          string(p2Actual),
		Message2:          hex.EncodeToString(rb.sent[0]),
		HandshakeHash:     hex.EncodeToString(is.HandshakeHash),
		SplitKeyI2R:       hex.EncodeToString(skI2R[:]),
		SplitKeyR2I:       hex.EncodeToString(skR2I[:]),
		InitiatorRecordPT: string(ipt),
		ResponderRecordPT: string(rpt),
		ResponderRecord:   hex.EncodeToString(rb.sent[1]),
		RekeyInterval:     is.rekeyEvery(),
		Hybrid:            is.Hybrid,
	}
	if kind == KindJoin {
		tr.PSK = hex.EncodeToString(psk)
	}
	if is.Hybrid {
		tr.KEMRecord = hex.EncodeToString(sent[0])
		sent = sent[1:]
		tr.HybridKeyI2R = hex.EncodeToString(i2rFinal[:])
		tr.HybridKeyR2I = hex.EncodeToString(r2iFinal[:])
		dk, err := mlkem.NewDecapsulationKey768(mlkemSeed)
		if err != nil {
			t.Fatal(err)
		}
		ek := dk.EncapsulationKey()
		ss, ct, err := mlkemtest.Encapsulate768(ek, mlkemRand)
		if err != nil {
			t.Fatal(err)
		}
		tr.MLKEMSeed = hex.EncodeToString(mlkemSeed)
		tr.MLKEMRandom = hex.EncodeToString(mlkemRand)
		tr.MLKEMEncapKey = hex.EncodeToString(ek.Bytes())
		tr.MLKEMCiphertext = hex.EncodeToString(ct)
		tr.SharedSecret = hex.EncodeToString(ss)
	}
	tr.KeyConfirmation = hex.EncodeToString(sent[0])
	tr.InitiatorRecord = hex.EncodeToString(sent[1])
	return tr
}

func runExplainedRefusalVector(t *testing.T, resp, init *ident.Identity, reason string, ie, re []byte) conformanceExplainedRefusal {
	t.Helper()
	ctx := context.Background()
	a, b := relay.Pipe()
	ra, rb := &recorder{Conn: a}, &recorder{Conn: b}
	errCh := make(chan error, 1)
	go func() {
		_, err := respond(ctx, rb, resp, resp.NodeID(), func(byte, []byte, Payload) ([]byte, error) {
			return nil, &Refusal{Reason: reason}
		}, hsOpts{pq: PQPrefer, rng: bytes.NewReader(re), kem: systemKEM, offerRekey: true})
		errCh <- err
	}()
	payload := Payload{V: 1, Stream: "service", Name: "goat2", Refusal: 1}
	_, err := initiate(ctx, ra, KindSession, resp.NodeID(), resp.NoisePub, init, nil, payload,
		hsOpts{pq: PQPrefer, rng: bytes.NewReader(ie), kem: systemKEM, offerRekey: true})
	var refErr *RefusedError
	if !errors.As(err, &refErr) || refErr.Reason != reason {
		t.Fatalf("expected RefusedError(%q), got %v", reason, err)
	}
	<-errCh
	line1, _, _ := withOffer(payload, PQPrefer, true)
	line2, _ := EncodePayload(refusalLine{V: 1, Refused: reason})
	return conformanceExplainedRefusal{
		Reason:           reason,
		InitiatorEphPriv: hex.EncodeToString(ie),
		ResponderEphPriv: hex.EncodeToString(re),
		Payload1:         string(line1),
		Message1:         hex.EncodeToString(ra.sent[0]),
		Payload2:         string(line2),
		Message2:         hex.EncodeToString(rb.sent[0]),
		CloseCode:        wire.CodeNotAdmitted,
	}
}

func buildConformanceNoiseFile(t *testing.T) conformanceNoiseFile {
	t.Helper()
	resp, rv := fixedID(t, 0x11, 0x22)
	init, iv := fixedID(t, 0x33, 0x44)
	joinSecret := bytes.Repeat([]byte{0x55}, 32)
	joinPSK, err := JoinPSK(joinSecret, resp.NodeID(), resp.NoisePub)
	if err != nil {
		t.Fatal(err)
	}
	ie1, re1 := bytes.Repeat([]byte{0x66}, 32), bytes.Repeat([]byte{0x77}, 32)
	ie2, re2 := bytes.Repeat([]byte{0x88}, 32), bytes.Repeat([]byte{0x99}, 32)
	seed, m := bytes.Repeat([]byte{0xab}, mlkem.SeedSize), bytes.Repeat([]byte{0xcd}, 32)

	var ss1, ss2 []byte
	ikClassical := runConformanceTranscript(t, KindSession, resp, init, nil, Payload{V: 1, Stream: "tcp", Port: 22}, ie1, re1, PQOff, PQPrefer, systemKEM, false, nil, nil)
	ikRekey65536 := runConformanceTranscript(t, KindSession, resp, init, nil, Payload{V: 1, Stream: "tcp", Port: 22}, ie1, re1, PQOff, PQPrefer, systemKEM, true, nil, nil)
	ikHybrid := runConformanceTranscript(t, KindSession, resp, init, nil, Payload{V: 1, Stream: "tcp", Port: 22}, ie1, re1, PQPrefer, PQPrefer, fixedKEM(t, seed, m, &ss1), false, seed, m)
	ikHybridRekey := runConformanceTranscript(t, KindSession, resp, init, nil, Payload{V: 1, Stream: "service", Name: "goat2", Refusal: 1}, ie1, re1, PQPrefer, PQPrefer, fixedKEM(t, seed, m, &ss2), true, seed, m)
	ikHybridFallback := runConformanceTranscript(t, KindSession, resp, init, nil, Payload{V: 1, Stream: "service", Name: "goat2", Refusal: 1}, ie1, re1, PQPrefer, PQOff, systemKEM, true, nil, nil)
	ikpsk2Join := runConformanceTranscript(t, KindJoin, resp, init, joinPSK, Payload{V: 1, Stream: "join", Invite: InviteID(joinSecret), Name: "joiner"}, ie2, re2, PQOff, PQPrefer, systemKEM, false, nil, nil)

	// Service pairing (kind 0x03) + SAS + 6-digit codes
	svcSecret := bytes.Repeat([]byte{0x5a}, 32)
	svcName := "goat"
	svcInviteID := ServiceInviteID(svcSecret)
	svcPSK, err := ServicePSK(svcSecret, resp.NodeID(), resp.NoisePub, svcName)
	if err != nil {
		t.Fatal(err)
	}
	ie3, re3 := bytes.Repeat([]byte{0xaa}, 32), bytes.Repeat([]byte{0xbb}, 32)
	svcTr := runConformanceTranscript(t, KindJoin, resp, init, svcPSK, Payload{V: 1, Stream: "service-pair", Invite: svcInviteID, Name: svcName}, ie3, re3, PQOff, PQPrefer, systemKEM, false, nil, nil)
	hBytes, _ := hex.DecodeString(svcTr.HandshakeHash)
	sas := PairSAS(hBytes)
	svcPair := conformanceServicePair{
		ServiceName: svcName,
		Secret:      hex.EncodeToString(svcSecret),
		InviteID:    svcInviteID,
		PSK:         hex.EncodeToString(svcPSK),
		Transcript:  svcTr,
		SAS:         hex.EncodeToString(sas),
		SASText:     ident.B64.EncodeToString(sas),
		Code:        PairCode(sas),
	}
	for _, prefixHex := range []string{"0000000000000000", "ffffffffffffffff", "00000000000f426a", "00000000000f423f", "8000000000000000"} {
		b, _ := hex.DecodeString(prefixHex)
		full := append(b, make([]byte, 24)...)
		svcPair.Boundary = append(svcPair.Boundary, struct {
			SASPrefix string `json:"sasPrefix"`
			Code      string `json:"code"`
		}{SASPrefix: prefixHex, Code: PairCode(full)})
	}

	// Rekey boundary vector: exact Noise REKEY() outputs and boundary ciphertexts at nonces 65535 -> 65536 -> 131072
	var initKey [32]byte
	for i := range initKey {
		initKey[i] = byte(0x10 + i)
	}
	pt := []byte("rekey-boundary-check")
	csBefore := noise.UnsafeNewCipherState(suite, initKey, NegotiatedRekeyInterval-1)
	ctBefore, err := csBefore.Encrypt(nil, nil, pt)
	if err != nil {
		t.Fatal(err)
	}
	// After encrypting nonce 65535, next nonce is 65536 (multiple of 65536) -> Rekey()!
	if csBefore.Nonce() != NegotiatedRekeyInterval {
		t.Fatalf("expected nonce %d, got %d", NegotiatedRekeyInterval, csBefore.Nonce())
	}
	csBefore.Rekey()
	k1 := csBefore.UnsafeKey()
	ctAfterFirst, err := csBefore.Encrypt(nil, nil, pt)
	if err != nil {
		t.Fatal(err)
	}
	// Jump to nonce 131071 -> encrypt -> nonce becomes 131072 -> second Rekey()!
	csSecond := noise.UnsafeNewCipherState(suite, k1, 2*NegotiatedRekeyInterval-1)
	if _, err := csSecond.Encrypt(nil, nil, pt); err != nil {
		t.Fatal(err)
	}
	csSecond.Rekey()
	k2 := csSecond.UnsafeKey()
	ctAfterSecond, err := csSecond.Encrypt(nil, nil, pt)
	if err != nil {
		t.Fatal(err)
	}
	rekeyVec := conformanceRekeyVector{
		InitialKey:            hex.EncodeToString(initKey[:]),
		RekeyedKey:            hex.EncodeToString(k1[:]),
		DoubleRekeyKey:        hex.EncodeToString(k2[:]),
		Interval65536:         NegotiatedRekeyInterval,
		LegacyInterval:        RekeyInterval,
		NonceBeforeFirstRekey: NegotiatedRekeyInterval - 1,
		CipherBeforeFirst:     hex.EncodeToString(ctBefore),
		NonceAfterFirstRekey:  NegotiatedRekeyInterval,
		CipherAfterFirst:      hex.EncodeToString(ctAfterFirst),
		NonceAfterSecondRekey: 2 * NegotiatedRekeyInterval,
		CipherAfterSecond:     hex.EncodeToString(ctAfterSecond),
		SamplePlaintext:       string(pt),
	}

	// Payload overflow vector (2048 byte bound: drop rekey first, then pq under prefer; fail under require)
	// Base {"v":1,"stream":"service","name":"<N>"}\n has overhead 35 bytes; ,"pq":"mlkem768" adds 16 bytes; ,"rekey":65536 adds 14 bytes.
	// Name length 1995 -> base=2030, +pq=2046 (fits <=2048), +pq+rekey=2060 (overflows -> drops rekey, keeps pq!).
	pDropRekey := Payload{V: 1, Stream: "service", Name: strings.Repeat("a", 1995)}
	lineDropRekey, offeredPQ1, err := withOffer(pDropRekey, PQPrefer, true)
	if err != nil || !offeredPQ1 || bytes.Contains(lineDropRekey, []byte(`"rekey"`)) || !bytes.Contains(lineDropRekey, []byte(`"pq":"mlkem768"`)) {
		t.Fatalf("unexpected drop-rekey line: len=%d offered=%v err=%v", len(lineDropRekey), offeredPQ1, err)
	}
	// Name length 2005 -> base=2040 (fits <=2048), +pq=2056 (overflows -> drops pq too under prefer, fails under require!).
	pDropBoth := Payload{V: 1, Stream: "service", Name: strings.Repeat("b", 2005)}
	lineDropBoth, offeredPQ2, err := withOffer(pDropBoth, PQPrefer, true)
	if err != nil || offeredPQ2 || bytes.Contains(lineDropBoth, []byte(`"rekey"`)) || bytes.Contains(lineDropBoth, []byte(`"pq"`)) {
		t.Fatalf("unexpected drop-both line: len=%d offered=%v err=%v", len(lineDropBoth), offeredPQ2, err)
	}
	_, _, reqErr := withOffer(pDropBoth, PQRequire, true)
	overflowVec := conformancePayloadOverflow{
		MaxPayloadBytes:    maxPayload,
		DroppedRekeyKeptPQ: string(lineDropRekey),
		DroppedRekeyAndPQ:  string(lineDropBoth),
		RequireModeFails:   errors.Is(reqErr, ErrPQRequired),
	}

	// Explained refusals (unlisted and unregistered)
	refusals := []conformanceExplainedRefusal{
		runExplainedRefusalVector(t, resp, init, RefusedUnlisted, bytes.Repeat([]byte{0x21}, 32), bytes.Repeat([]byte{0x22}, 32)),
		runExplainedRefusalVector(t, resp, init, RefusedUnregistered, bytes.Repeat([]byte{0x23}, 32), bytes.Repeat([]byte{0x24}, 32)),
	}

	// Negative cases (X25519 low-order/non-canonical, bad kind, bad rekey, unsolicited pq/rekey, bad mlkem key)
	var negatives []conformanceNegativeCase
	for i := 0; i < ident.LowOrderX25519Count(); i++ {
		pt := ident.LowOrderX25519(i)
		negatives = append(negatives, conformanceNegativeCase{
			Name:             "x25519_low_order_" + string(rune('0'+i)),
			Kind:             "x25519_pubkey",
			InputHex:         hex.EncodeToString(pt[:]),
			ExpectedCode:     wire.CodeCrypto,
			ExpectedRejected: !ident.ValidX25519Public(pt[:]),
		})
	}
	highBit := make([]byte, 32)
	highBit[0] = 9
	highBit[31] = 0x80
	negatives = append(negatives,
		conformanceNegativeCase{Name: "x25519_bit255_set", Kind: "x25519_pubkey", InputHex: hex.EncodeToString(highBit), ExpectedCode: wire.CodeCrypto, ExpectedRejected: !ident.ValidX25519Public(highBit)},
		conformanceNegativeCase{Name: "x25519_wrong_len_31", Kind: "x25519_pubkey", InputHex: hex.EncodeToString(make([]byte, 31)), ExpectedCode: wire.CodeCrypto, ExpectedRejected: !ident.ValidX25519Public(make([]byte, 31))},
		conformanceNegativeCase{Name: "rekey_invalid_100", Kind: "rekey_payload", Payload: "{\"v\":1,\"stream\":\"tcp\",\"port\":22,\"rekey\":100}\n", ExpectedCode: wire.CodeCrypto, ExpectedRejected: true},
		conformanceNegativeCase{Name: "rekey_invalid_zero", Kind: "rekey_payload", Payload: "{\"v\":1,\"stream\":\"tcp\",\"port\":22,\"rekey\":0}\n", ExpectedCode: wire.CodeCrypto, ExpectedRejected: true},
		conformanceNegativeCase{Name: "rekey_invalid_string", Kind: "rekey_payload", Payload: "{\"v\":1,\"stream\":\"tcp\",\"port\":22,\"rekey\":\"65536\"}\n", ExpectedCode: wire.CodeCrypto, ExpectedRejected: true},
		conformanceNegativeCase{Name: "bad_kind_0x00", Kind: "kind_byte", InputHex: "00", ExpectedCode: wire.CodeCrypto, ExpectedRejected: true},
		conformanceNegativeCase{Name: "bad_kind_0x02", Kind: "kind_byte", InputHex: "02", ExpectedCode: wire.CodeCrypto, ExpectedRejected: true},
		conformanceNegativeCase{Name: "bad_kind_0x05", Kind: "kind_byte", InputHex: "05", ExpectedCode: wire.CodeCrypto, ExpectedRejected: true},
		conformanceNegativeCase{Name: "mlkem_ek_short", Kind: "mlkem_ek_payload", Payload: "{\"v\":1,\"pq\":\"AAAA\"}\n", ExpectedCode: wire.CodeCrypto, ExpectedRejected: true},
	)

	return conformanceNoiseFile{
		Schema:                  "pen-conformance/1",
		Description:             "Authoritative Go-generated Pen 2 Noise handshake, ML-KEM-768 hybrid, rekey, explained refusal, and negative conformance vectors. Verified identically by Go (internal/session) and Rust (goat2-mobile-transport).",
		Responder:               rv,
		Initiator:               iv,
		InviteSecret:            hex.EncodeToString(joinSecret),
		InviteID:                InviteID(joinSecret),
		JoinPSK:                 hex.EncodeToString(joinPSK),
		IKClassical:             ikClassical,
		IKRekey65536:            ikRekey65536,
		IKHybridMLKEM768:        ikHybrid,
		IKHybridRekey65536:      ikHybridRekey,
		IKHybridClassicFallback: ikHybridFallback,
		IKpsk2Join:              ikpsk2Join,
		IKpsk2ServicePair:       svcPair,
		RekeyBoundaries:         rekeyVec,
		PayloadOverflow:         overflowVec,
		ExplainedRefusals:       refusals,
		NegativeCases:           negatives,
	}
}

func TestConformanceNoiseVectors(t *testing.T) {
	got := buildConformanceNoiseFile(t)
	if *updateConformance {
		if err := os.MkdirAll(filepath.Dir(conformanceNoisePath), 0o755); err != nil {
			t.Fatal(err)
		}
		b, err := json.MarshalIndent(got, "", "  ")
		if err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(conformanceNoisePath, append(b, '\n'), 0o644); err != nil {
			t.Fatal(err)
		}
	}
	raw, err := os.ReadFile(conformanceNoisePath)
	if err != nil {
		t.Fatal(err)
	}
	var want conformanceNoiseFile
	if err := json.Unmarshal(raw, &want); err != nil {
		t.Fatal(err)
	}
	if !reflect.DeepEqual(got, want) {
		t.Fatal("pen/conformance-vectors/01-noise-handshake.json does not match authoritative Go implementation")
	}

	// Verify negative rekey & ML-KEM cases directly against Go helpers.
	for _, nc := range want.NegativeCases {
		switch nc.Kind {
		case "x25519_pubkey":
			b, err := hex.DecodeString(nc.InputHex)
			if err != nil {
				t.Fatal(err)
			}
			if ident.ValidX25519Public(b) == nc.ExpectedRejected {
				t.Errorf("%s: unexpected ValidX25519Public", nc.Name)
			}
		case "rekey_payload":
			_, reject := rekeyOf([]byte(nc.Payload))
			if reject != nc.ExpectedRejected {
				t.Errorf("%s: rekeyOf reject=%v want=%v", nc.Name, reject, nc.ExpectedRejected)
			}
		case "mlkem_ek_payload":
			_, ok := pqAccept([]byte(nc.Payload))
			if ok == nc.ExpectedRejected {
				t.Errorf("%s: pqAccept ok=%v want rejected=%v", nc.Name, ok, nc.ExpectedRejected)
			}
		}
	}

	// Verify classical fallback under PQRequire fails with ErrPQRequired (4400).
	resp, _ := fixedID(t, 0x11, 0x22)
	init, _ := fixedID(t, 0x33, 0x44)
	a, b := relay.Pipe()
	go func() {
		_, _ = respond(context.Background(), b, resp, resp.NodeID(), func(byte, []byte, Payload) ([]byte, error) { return nil, nil },
			hsOpts{pq: PQOff, rng: bytes.NewReader(bytes.Repeat([]byte{0x77}, 32)), kem: systemKEM, offerRekey: true})
	}()
	_, err = initiate(context.Background(), a, KindSession, resp.NodeID(), resp.NoisePub, init, nil, Payload{V: 1, Stream: "service", Name: "goat2"},
		hsOpts{pq: PQRequire, rng: bytes.NewReader(bytes.Repeat([]byte{0x66}, 32)), kem: systemKEM, offerRekey: true})
	if !errors.Is(err, ErrPQRequired) || relay.CodeOf(err) != wire.CodeCrypto {
		t.Fatalf("PQRequire against classical responder: got %v (code %d), want ErrPQRequired (4400)", err, relay.CodeOf(err))
	}
}
