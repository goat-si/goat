// Package conformancevectors verifies and regenerates the shared Go <-> Rust
// Pen 2 Golden Protocol Conformance Vectors in pen/conformance-vectors/.
//
// Run:
//   cd pen && go test ./conformance-vectors ./internal/session
// Regenerate from authoritative Go implementation:
//   cd pen && go test ./internal/session -run TestConformanceNoiseVectors -update-conformance
//   cd pen && go test ./conformance-vectors -update-conformance
package conformancevectors

import (
	"bytes"
	"context"
	"crypto/ed25519"
	"crypto/sha256"
	"encoding/binary"
	"encoding/hex"
	"encoding/json"
	"flag"
	"io"
	"net/netip"
	"os"
	"reflect"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/login"
	"github.com/goat-si/goat/apps/pen/internal/pathrace"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/session"
	"github.com/goat-si/goat/apps/pen/internal/stream"
	"github.com/goat-si/goat/apps/pen/internal/wire"
	"github.com/goat-si/goat/apps/pen/mobile"
)

var updateConformance = flag.Bool("update-conformance", false, "rewrite pen/conformance-vectors/02..05 JSON files")

// ---- 02-wire-frames.json ----

type wireFrameCase struct {
	Name    string `json:"name"`
	Type    byte   `json:"type"`
	SID     uint32 `json:"sid"`
	Payload string `json:"payloadHex"`
	Hex     string `json:"hex"`
	Code    uint16 `json:"closeCode,omitempty"`
}

type wireFrameErrorCase struct {
	Name       string `json:"name"`
	Hex        string `json:"hex"`
	IsReserved bool   `json:"isReserved"`
}

type streamRecordCase struct {
	Meaning string `json:"meaning"`
	Hex     string `json:"hex"`
}

type streamRejectCase struct {
	Why      string   `json:"why"`
	Records  []string `json:"records"`
	Fill     int      `json:"fill,omitempty"`
	FillSize int      `json:"fillSize,omitempty"`
	Code     uint16   `json:"code"`
}

type streamTransitionStep struct {
	Action           string `json:"action"`
	Bytes            int    `json:"bytes,omitempty"`
	ExpectedInflight int    `json:"expectedInflight"`
	ExpectedPending  int    `json:"expectedPending"`
	ExpectedCredit   int    `json:"expectedCredit,omitempty"`
	ExpectedCode     uint16 `json:"expectedCode,omitempty"`
}

type streamStateScenario struct {
	Name  string                 `json:"name"`
	Steps []streamTransitionStep `json:"steps"`
}

type channelLabels struct {
	Proto           string `json:"proto"`
	ProloguePrefix  string `json:"prologuePrefix"`
	JoinInviteLabel string `json:"joinInviteLabel"`
	JoinPskLabel    string `json:"joinPskLabel"`
	SvcInviteLabel  string `json:"serviceInviteLabel"`
	SvcPskLabel     string `json:"servicePskLabel"`
	HybridPQLabel   string `json:"hybridPqLabel"`
}

type wireFramesFile struct {
	Schema          string                `json:"schema"`
	HeaderLen       int                   `json:"headerLen"`
	MaxRelayMessage int                   `json:"maxRelayMessage"`
	MaxStreamData   int                   `json:"maxStreamData"`
	StreamWindow    int                   `json:"streamWindow"`
	CreditEvery     int                   `json:"creditEvery"`
	MuxFrames       []wireFrameCase       `json:"muxFrames"`
	MuxFrameErrors  []wireFrameErrorCase  `json:"muxFrameErrors"`
	StreamRecords   []streamRecordCase    `json:"streamRecords"`
	StreamRejects   []streamRejectCase    `json:"streamRejects"`
	StreamScenarios []streamStateScenario `json:"streamScenarios"`
	Channels        struct {
		Release channelLabels `json:"release"`
		Dev     channelLabels `json:"dev"`
	} `json:"channels"`
}

func makeCredit(n uint32) []byte {
	b := []byte{stream.TypeCredit, 0, 0, 0, 0}
	binary.LittleEndian.PutUint32(b[1:], n)
	return b
}

func buildWireFramesFile() wireFramesFile {
	h := hex.EncodeToString
	var f wireFramesFile
	f.Schema = "pen-conformance/1"
	f.HeaderLen = wire.HeaderLen
	f.MaxRelayMessage = wire.MaxMessage
	f.MaxStreamData = stream.MaxData
	f.StreamWindow = stream.Window
	f.CreditEvery = stream.CreditEvery

	f1 := wire.Frame{Type: wire.FrameOpen, SID: 1}
	f2 := wire.Frame{Type: wire.FrameData, SID: 2, Payload: []byte("hello pen")}
	f3 := wire.CloseFrame(3, wire.CodeOffline)
	f4 := wire.CloseFrame(4, wire.CodeNormal)
	f5 := wire.Frame{Type: wire.FrameData, SID: 0xFFFFFFFF, Payload: []byte{0x00, 0xff}}
	f.MuxFrames = []wireFrameCase{
		{Name: "open_sid_1", Type: f1.Type, SID: f1.SID, Payload: "", Hex: h(f1.Encode())},
		{Name: "data_sid_2", Type: f2.Type, SID: f2.SID, Payload: h(f2.Payload), Hex: h(f2.Encode())},
		{Name: "close_4404", Type: f3.Type, SID: f3.SID, Payload: h(f3.Payload), Hex: h(f3.Encode()), Code: wire.CodeOffline},
		{Name: "close_1000", Type: f4.Type, SID: f4.SID, Payload: h(f4.Payload), Hex: h(f4.Encode()), Code: wire.CodeNormal},
		{Name: "data_max_sid", Type: f5.Type, SID: f5.SID, Payload: h(f5.Payload), Hex: h(f5.Encode())},
	}
	f.MuxFrameErrors = []wireFrameErrorCase{
		{Name: "empty", Hex: ""},
		{Name: "short_4_bytes", Hex: "01010000"},
		{Name: "open_with_payload", Hex: "0101000000aa"},
		{Name: "close_empty_payload", Hex: "0301000000"},
		{Name: "close_1_byte_payload", Hex: "030100000001"},
		{Name: "close_3_byte_payload", Hex: "0301000000341100"},
		{Name: "reserved_type_4", Hex: "0401000000", IsReserved: true},
		{Name: "reserved_type_5", Hex: "0501000000", IsReserved: true},
		{Name: "reserved_type_6", Hex: "0601000000", IsReserved: true},
		{Name: "reserved_type_7", Hex: "0701000000", IsReserved: true},
		{Name: "unknown_type_0", Hex: "0001000000"},
		{Name: "unknown_type_8", Hex: "0801000000"},
		{Name: "unknown_type_255", Hex: "ff01000000"},
	}
	f.StreamRecords = []streamRecordCase{
		{Meaning: "DATA \"hello\"", Hex: h(append([]byte{stream.TypeData}, "hello"...))},
		{Meaning: "DATA empty", Hex: h([]byte{stream.TypeData})},
		{Meaning: "FIN", Hex: h([]byte{stream.TypeFin})},
		{Meaning: "CREDIT 65536 (u32 LE)", Hex: h(makeCredit(65536))},
	}
	f.StreamRejects = []streamRejectCase{
		{Why: "empty record", Records: []string{""}, Code: wire.CodeCrypto},
		{Why: "unknown type", Records: []string{"03"}, Code: wire.CodeCrypto},
		{Why: "FIN with payload", Records: []string{"0100"}, Code: wire.CodeCrypto},
		{Why: "second FIN", Records: []string{"01", "01"}, Code: wire.CodeCrypto},
		{Why: "DATA after FIN", Records: []string{"01", "0061"}, Code: wire.CodeCrypto},
		{Why: "CREDIT 3 bytes", Records: []string{"02000001"}, Code: wire.CodeCrypto},
		{Why: "CREDIT 5 bytes", Records: []string{"020000010000"}, Code: wire.CodeCrypto},
		{Why: "CREDIT exceeds inflight", Records: []string{h(makeCredit(1))}, Code: wire.CodeCrypto},
		{Why: "DATA exceeds 512 KiB window", Records: []string{}, Fill: 9, FillSize: stream.MaxData, Code: wire.CodeTimeout},
	}
	f.StreamScenarios = []streamStateScenario{
		{
			Name: "credit_cadence_and_final_credit_on_fin",
			Steps: []streamTransitionStep{
				{Action: "recv_data", Bytes: 32768, ExpectedInflight: 0, ExpectedPending: 32768},
				{Action: "consume", Bytes: 32768, ExpectedInflight: 0, ExpectedPending: 32768, ExpectedCredit: 0},
				{Action: "recv_data", Bytes: 32768, ExpectedInflight: 0, ExpectedPending: 65536},
				{Action: "consume", Bytes: 32768, ExpectedInflight: 0, ExpectedPending: 0, ExpectedCredit: 65536},
				{Action: "recv_data", Bytes: 1200, ExpectedInflight: 0, ExpectedPending: 1200},
				{Action: "consume", Bytes: 1200, ExpectedInflight: 0, ExpectedPending: 1200, ExpectedCredit: 0},
				{Action: "recv_fin", ExpectedInflight: 0, ExpectedPending: 0, ExpectedCredit: 1200},
			},
		},
		{
			Name: "half_close_credit_after_local_fin",
			Steps: []streamTransitionStep{
				{Action: "send_data", Bytes: 524288, ExpectedInflight: 524288, ExpectedPending: 0},
				{Action: "send_fin", ExpectedInflight: 524288, ExpectedPending: 0},
				{Action: "recv_credit", Bytes: 65536, ExpectedInflight: 458752, ExpectedPending: 0},
				{Action: "recv_credit", Bytes: 458752, ExpectedInflight: 0, ExpectedPending: 0},
				{Action: "recv_fin", ExpectedInflight: 0, ExpectedPending: 0, ExpectedCode: wire.CodeNormal},
			},
		},
		{
			Name: "simultaneous_fin_clean_close",
			Steps: []streamTransitionStep{
				{Action: "send_fin", ExpectedInflight: 0, ExpectedPending: 0},
				{Action: "recv_fin", ExpectedInflight: 0, ExpectedPending: 0, ExpectedCode: wire.CodeNormal},
			},
		},
	}
	f.Channels.Release = channelLabels{
		Proto:           "goat2-pen",
		ProloguePrefix:  "goat2-pen/1",
		JoinInviteLabel: "goat2-pen/1 invite",
		JoinPskLabel:    "goat2-pen/1 join psk",
		SvcInviteLabel:  "goat2-pen/1 service invite",
		SvcPskLabel:     "goat2-pen/1 service psk",
		HybridPQLabel:   "goat2-pen/1 pq mlkem768",
	}
	f.Channels.Dev = channelLabels{
		Proto:           "goat2-dev-pen",
		ProloguePrefix:  "goat2-dev-pen/1",
		JoinInviteLabel: "goat2-dev-pen/1 invite",
		JoinPskLabel:    "goat2-dev-pen/1 join psk",
		SvcInviteLabel:  "goat2-dev-pen/1 service invite",
		SvcPskLabel:     "goat2-dev-pen/1 service psk",
		HybridPQLabel:   "goat2-dev-pen/1 pq mlkem768",
	}
	return f
}

// ---- 03-relay-protocol.json ----

type originCase struct {
	URL     string `json:"url"`
	Origin  string `json:"origin,omitempty"`
	Valid   bool   `json:"valid"`
	WsPath  string `json:"wsPath,omitempty"`
	WsURL   string `json:"wsUrl,omitempty"`
}

type ackCase struct {
	Text  string  `json:"text"`
	Value *uint64 `json:"value"`
}

type controlStreamCase struct {
	Stream    string `json:"stream"`
	Name      string `json:"name,omitempty"`
	IsControl bool   `json:"isControl"`
}

type pairingQRCase struct {
	Name        string   `json:"name"`
	Version     int      `json:"version"`
	PayloadHex  string   `json:"payloadHex"`
	NowSeconds  uint32   `json:"nowSeconds"`
	Valid       bool     `json:"valid"`
	ErrorCode   string   `json:"errorCode,omitempty"`
	NodeID      string   `json:"nodeId,omitempty"`
	Relays      []string `json:"relays"`
	Direct      []string `json:"direct"`
}

type relayProtocolFile struct {
	Schema           string            `json:"schema"`
	AckEvery         int               `json:"ackEvery"`
	MaxAck           uint64            `json:"maxAck"`
	TimeoutsMs       map[string]int64  `json:"timeoutsMs"`
	CloseCodes       map[string]uint16 `json:"closeCodes"`
	UplinkChallenge  struct {
		SignSeed         string `json:"signSeed"`
		NodeID           string `json:"nodeId"`
		RelayOrigin      string `json:"relayOrigin"`
		Challenge        string `json:"challenge"`
		ChallengeMessage string `json:"challengeMessage"`
		Signature        string `json:"signature"`
		Answer           string `json:"answer"`
	} `json:"uplinkChallenge"`
	Origins           []originCase        `json:"origins"`
	Acks              []ackCase           `json:"acks"`
	ControlStreams    []controlStreamCase `json:"controlStreams"`
	RelayReasonRemap  struct {
		RawCode       uint16 `json:"rawCode"`
		Reason        string `json:"reason"`
		EffectiveCode uint16 `json:"effectiveCode"`
	} `json:"relayReasonRemap"`
	CompiledRelays    []string        `json:"compiledRelays"`
	PairingQRs        []pairingQRCase `json:"pairingQRs"`
}

func encodePairQR(version byte, nodeIDBytes, serverPub, secret []byte, expiresAt uint32, relaysList []string, directAddrs []string) []byte {
	var buf bytes.Buffer
	buf.WriteByte(version)
	buf.Write(nodeIDBytes)
	buf.Write(serverPub)
	buf.Write(secret)
	var exp [4]byte
	binary.BigEndian.PutUint32(exp[:], expiresAt)
	buf.Write(exp[:])
	buf.WriteByte(byte(len(relaysList)))
	for _, r := range relaysList {
		buf.WriteByte(byte(len(r)))
		buf.WriteString(r)
	}
	if version == 2 {
		buf.WriteByte(byte(len(directAddrs)))
		for _, a := range directAddrs {
			ap := netip.MustParseAddrPort(a)
			addr := ap.Addr()
			if addr.Is4() {
				buf.WriteByte(4)
				b4 := addr.As4()
				buf.Write(b4[:])
			} else {
				buf.WriteByte(6)
				b16 := addr.As16()
				buf.Write(b16[:])
			}
			var p [2]byte
			binary.BigEndian.PutUint16(p[:], ap.Port())
			buf.Write(p[:])
		}
	}
	return buf.Bytes()
}

func buildRelayProtocolFile() relayProtocolFile {
	h := hex.EncodeToString
	var f relayProtocolFile
	f.Schema = "pen-conformance/1"
	f.AckEvery = wire.AckEvery
	f.MaxAck = (1 << 53) - 1
	f.TimeoutsMs = map[string]int64{
		"handshakeTimeoutMs":       session.HandshakeTimeout.Milliseconds(),
		"dialRaceTimeoutMs":        relay.DialRaceTimeout.Milliseconds(),
		"pingIntervalMs":           relay.PingInterval.Milliseconds(),
		"inboundSilenceWatchdogMs": (2 * relay.PingInterval).Milliseconds(),
		"tunnelIdleCloseMs":        relay.TunnelIdleClose.Milliseconds(),
	}
	f.CloseCodes = map[string]uint16{
		"normal":        wire.CodeNormal,
		"unsupported":   1003,
		"abnormal":      1006,
		"tooBig":        1009,
		"crypto":        wire.CodeCrypto,
		"notAdmitted":   wire.CodeNotAdmitted,
		"relayProtocol": wire.CodeRelayProtocol,
		"relayAuth":     wire.CodeRelayAuth,
		"offline":       wire.CodeOffline,
		"timeout":       wire.CodeTimeout,
		"replaced":      wire.CodeReplaced,
		"caps":          wire.CodeCaps,
		"overCap":       wire.CodeOverCap,
		"notKept":       wire.CodeNotKept,
		"meshFull":      wire.CodeMeshFull,
		"epoch":         wire.CodeEpoch,
	}

	seed := bytes.Repeat([]byte{0x01}, 32)
	id, _ := ident.FromSeeds(seed, bytes.Repeat([]byte{0x02}, 32))
	chal := make([]byte, 32)
	for i := range chal {
		chal[i] = byte(i)
	}
	origin := "wss://pen-relay.example.workers.dev"
	msg := wire.ChallengeMessage(origin, id.NodeID(), chal)
	sig := ed25519.Sign(id.SignPriv, msg)
	ans := append(append([]byte(nil), id.SignPub...), sig...)
	f.UplinkChallenge.SignSeed = h(seed)
	f.UplinkChallenge.NodeID = id.NodeID()
	f.UplinkChallenge.RelayOrigin = origin
	f.UplinkChallenge.Challenge = h(chal)
	f.UplinkChallenge.ChallengeMessage = h(msg)
	f.UplinkChallenge.Signature = h(sig)
	f.UplinkChallenge.Answer = h(ans)

	originInputs := []struct {
		url    string
		wsPath string
	}{
		{"wss://Pen-Relay.Example.workers.dev:443/v1/node/x", "/v1/client/" + id.NodeID()},
		{"wss://pen-relay.example.workers.dev:8443/v1/node/x", "/v2/tunnel/" + id.NodeID()},
		{"ws://127.0.0.1:8787/v1/node/x", "/v1/client/" + id.NodeID()},
		{"ws://localhost:80/v1/node/x", "/v1/client/" + id.NodeID()},
		{"https://pen-relay.example.workers.dev/v1/node/x", "/v1/client/" + id.NodeID()},
		{"https://[fd7a:115c:a1e0::1]:8443/", "/v1/client/" + id.NodeID()},
		{"ftp://example.com", ""},
		{"https://", ""},
	}
	for _, oi := range originInputs {
		o, err := wire.RelayOrigin(oi.url)
		if err != nil {
			f.Origins = append(f.Origins, originCase{URL: oi.url, Valid: false})
			continue
		}
		wsURL, _ := wire.WebSocketURL(o, oi.wsPath)
		f.Origins = append(f.Origins, originCase{URL: oi.url, Origin: o, Valid: true, WsPath: oi.wsPath, WsURL: wsURL})
	}

	ackTexts := []string{"a:0", "a:65536", "a:9007199254740991", "a:", "a:-1", "a:01", "a:1.5", "a: 1", "b:1", "a:1e3", "a:9007199254740992"}
	for _, txt := range ackTexts {
		n, ok := wire.ParseAck(txt)
		var ptr *uint64
		if ok {
			v := n
			ptr = &v
		}
		f.Acks = append(f.Acks, ackCase{Text: txt, Value: ptr})
	}

	csInputs := []session.Payload{
		{Stream: "service", Name: "goat2"},
		{Stream: "service", Name: "goat2-raft"},
		{Stream: "service", Name: "terminal"},
		{Stream: "tcp", Port: 22},
		{Stream: "mesh"},
		{Stream: "join"},
		{Stream: "service-pair", Name: "goat2"},
		{Stream: "addrs"},
		{Stream: "account"},
		{Stream: "account-phone"},
		{Stream: "account-room-key"},
	}
	for _, p := range csInputs {
		f.ControlStreams = append(f.ControlStreams, controlStreamCase{
			Stream:    p.Stream,
			Name:      p.Name,
			IsControl: pathrace.ControlStream(p),
		})
	}

	f.RelayReasonRemap.RawCode = wire.CodeNotAdmitted
	f.RelayReasonRemap.Reason = "entitlement expired"
	f.RelayReasonRemap.EffectiveCode = wire.CodeRelayAuth

	f.CompiledRelays = []string{
		"wss://158-180-76-7.sslip.io",
		"wss://goat2-pen-relay.pos090001.workers.dev",
		"wss://pen-relay.pos090001.workers.dev",
	}

	// Deterministic Pairing QR v1 & v2 payloads matching packages/pen-protocol/src/client/pairing.ts:291-364
	nodeSum := sha256.Sum256(id.SignPub)
	nodeIDBytes := nodeSum[:16]
	serverPub := id.NoisePub
	zeroPub := make([]byte, 32)
	qrSecret := bytes.Repeat([]byte{0x42}, 32)
	const expTs uint32 = 1794300600

	qrV1 := encodePairQR(1, nodeIDBytes, serverPub, qrSecret, expTs, []string{"https://158-180-76-7.sslip.io"}, nil)
	qrV2RelaysNoDirect := encodePairQR(2, nodeIDBytes, serverPub, qrSecret, expTs, []string{"https://158-180-76-7.sslip.io"}, nil)
	qrV2Mixed := encodePairQR(2, nodeIDBytes, serverPub, qrSecret, expTs, []string{"https://158-180-76-7.sslip.io"}, []string{"100.64.1.2:47021", "[fd7a:115c:a1e0::9]:47021", "192.168.1.50:47021"})
	qrV2Relayless := encodePairQR(2, nodeIDBytes, serverPub, qrSecret, expTs, nil, []string{"10.0.0.5:47021"})
	qrZeroKey := encodePairQR(1, nodeIDBytes, zeroPub, qrSecret, expTs, []string{"https://158-180-76-7.sslip.io"}, nil)
	qrPublicIP := encodePairQR(2, nodeIDBytes, serverPub, qrSecret, expTs, nil, []string{"8.8.8.8:47021"})
	qrLoopback := encodePairQR(2, nodeIDBytes, serverPub, qrSecret, expTs, nil, []string{"127.0.0.1:47021"})
	qrDupDirect := encodePairQR(2, nodeIDBytes, serverPub, qrSecret, expTs, nil, []string{"10.0.0.5:47021", "10.0.0.5:47021"})
	qrDupRelay := encodePairQR(1, nodeIDBytes, serverPub, qrSecret, expTs, []string{"https://158-180-76-7.sslip.io", "wss://158-180-76-7.sslip.io:443"}, nil)
	qrTrailing := append(append([]byte(nil), qrV1...), 0x00)
	qrDisallowedRelay := encodePairQR(1, nodeIDBytes, serverPub, qrSecret, expTs, []string{"https://evil.example.com"}, nil)

	f.PairingQRs = []pairingQRCase{
		{Name: "v1_valid_within_skew", Version: 1, PayloadHex: h(qrV1), NowSeconds: expTs + 60, Valid: true, NodeID: id.NodeID(), Relays: []string{"wss://158-180-76-7.sslip.io"}, Direct: []string{}},
		{Name: "v2_valid_relays_zero_direct", Version: 2, PayloadHex: h(qrV2RelaysNoDirect), NowSeconds: expTs, Valid: true, NodeID: id.NodeID(), Relays: []string{"wss://158-180-76-7.sslip.io"}, Direct: []string{}},
		{Name: "v2_valid_mixed_relays_and_direct", Version: 2, PayloadHex: h(qrV2Mixed), NowSeconds: expTs, Valid: true, NodeID: id.NodeID(), Relays: []string{"wss://158-180-76-7.sslip.io"}, Direct: []string{"100.64.1.2:47021", "[fd7a:115c:a1e0::9]:47021", "192.168.1.50:47021"}},
		{Name: "v2_valid_relayless", Version: 2, PayloadHex: h(qrV2Relayless), NowSeconds: expTs, Valid: true, NodeID: id.NodeID(), Relays: []string{}, Direct: []string{"10.0.0.5:47021"}},
		{Name: "reject_expired_past_skew", Version: 1, PayloadHex: h(qrV1), NowSeconds: expTs + 61, Valid: false, ErrorCode: "expired"},
		{Name: "reject_zero_server_key", Version: 1, PayloadHex: h(qrZeroKey), NowSeconds: expTs, Valid: false, ErrorCode: "server-key"},
		{Name: "reject_public_ip", Version: 2, PayloadHex: h(qrPublicIP), NowSeconds: expTs, Valid: false, ErrorCode: "direct-address"},
		{Name: "reject_loopback_ip", Version: 2, PayloadHex: h(qrLoopback), NowSeconds: expTs, Valid: false, ErrorCode: "direct-address"},
		{Name: "reject_duplicate_direct", Version: 2, PayloadHex: h(qrDupDirect), NowSeconds: expTs, Valid: false, ErrorCode: "direct-duplicate"},
		{Name: "reject_duplicate_relay_origin", Version: 1, PayloadHex: h(qrDupRelay), NowSeconds: expTs, Valid: false, ErrorCode: "relay-duplicate"},
		{Name: "reject_trailing_byte", Version: 1, PayloadHex: h(qrTrailing), NowSeconds: expTs, Valid: false, ErrorCode: "trailing"},
		{Name: "reject_disallowed_relay", Version: 1, PayloadHex: h(qrDisallowedRelay), NowSeconds: expTs, Valid: false, ErrorCode: "relay-not-allowed"},
	}
	return f
}

// ---- 04-pathrace-selection.json ----

type pathraceDedupCase struct {
	Name        string   `json:"name"`
	DirectIn    []string `json:"directIn"`
	RelaysIn    []string `json:"relaysIn"`
	FallbackIn  []string `json:"fallbackIn"`
	ExpectedOut []struct {
		URL  string `json:"url"`
		Kind string `json:"kind"` // "direct" | "primary_relay" | "secondary_relay" | "fallback"
	} `json:"expectedOut"`
}

type pathraceScheduleCase struct {
	Name                   string `json:"name"`
	RelayWonLast           bool   `json:"relayWonLast"`
	HasDirect              bool   `json:"hasDirect"`
	RelayCount             int    `json:"relayCount"`
	HasFallback            bool   `json:"hasFallback"`
	DirectStartMs          int64  `json:"directStartMs"`
	PrimaryRelayStartMs    int64  `json:"primaryRelayStartMs"`
	SecondaryRelayStartMs  int64  `json:"secondaryRelayStartMs"`
	FallbackStartMs        int64  `json:"fallbackStartMs"`
}

type pathraceTransitionCase struct {
	Name                   string `json:"name"`
	InitialRelayWonLast    bool   `json:"initialRelayWonLast"`
	Events                 []struct {
		Kind           string `json:"kind"` // "direct_win" | "relay_win" | "direct_close" | "relay_close" | "explained_refusal" | "bad_msg2" | "direct_confirm_fail" | "cancel_before_confirm" | "cancel_after_confirm" | "forget_node" | "forget_all"
		PathKind       string `json:"pathKind,omitempty"`
		Code           uint16 `json:"code,omitempty"`
		Reason         string `json:"reason,omitempty"`
	} `json:"events"`
	ExpectedOutcome        string `json:"expectedOutcome"` // "direct" | "relay" | "refused" | "retry_relay_only" | "canceled" | "continue"
	ExpectedRelayWonLast   bool   `json:"expectedRelayWonLast"`
	AbortsRaceImmediately  bool   `json:"abortsRaceImmediately"`
}

type pathraceFile struct {
	Schema              string                   `json:"schema"`
	DirectHeadStartMs   int64                    `json:"directHeadStartMs"`
	PrimaryHeadStartMs  int64                    `json:"primaryHeadStartMs"`
	FallbackHeadStartMs int64                    `json:"fallbackHeadStartMs"`
	MaxRelayWinners     int                      `json:"maxRelayWinners"`
	DedupCases          []pathraceDedupCase      `json:"dedupCases"`
	ScheduleCases       []pathraceScheduleCase   `json:"scheduleCases"`
	TransitionCases     []pathraceTransitionCase `json:"transitionCases"`
}

func buildPathraceFile() pathraceFile {
	dhs := pathrace.DirectHeadStart().Milliseconds()
	phs := pathrace.PrimaryHeadStart().Milliseconds()
	fhs := pathrace.FallbackHeadStart().Milliseconds()
	var f pathraceFile
	f.Schema = "pen-conformance/1"
	f.DirectHeadStartMs = dhs
	f.PrimaryHeadStartMs = phs
	f.FallbackHeadStartMs = fhs
	f.MaxRelayWinners = 1024

	f.DedupCases = []pathraceDedupCase{
		{
			Name:       "dedup_direct_relay_origin_and_fallback",
			DirectIn:   []string{"ws://10.0.0.5:47021", "ws://10.0.0.5:47021"},
			RelaysIn:   []string{"https://158-180-76-7.sslip.io", "wss://158-180-76-7.sslip.io:443", "https://goat2-pen-relay.pos090001.workers.dev"},
			FallbackIn: []string{"https://goat2-pen-relay.pos090001.workers.dev", "https://pen-relay.pos090001.workers.dev"},
			ExpectedOut: []struct {
				URL  string `json:"url"`
				Kind string `json:"kind"`
			}{
				{URL: "ws://10.0.0.5:47021", Kind: "direct"},
				{URL: "https://158-180-76-7.sslip.io", Kind: "primary_relay"},
				{URL: "https://goat2-pen-relay.pos090001.workers.dev", Kind: "secondary_relay"},
				{URL: "https://pen-relay.pos090001.workers.dev", Kind: "fallback"},
			},
		},
		{
			Name:       "relay_free_stays_relay_free",
			DirectIn:   []string{"ws://10.0.0.5:47021"},
			RelaysIn:   []string{},
			FallbackIn: []string{},
			ExpectedOut: []struct {
				URL  string `json:"url"`
				Kind string `json:"kind"`
			}{
				{URL: "ws://10.0.0.5:47021", Kind: "direct"},
			},
		},
	}

	f.ScheduleCases = []pathraceScheduleCase{
		{
			Name:                  "fresh_node_direct_headstart",
			RelayWonLast:          false,
			HasDirect:             true,
			RelayCount:            2,
			HasFallback:           true,
			DirectStartMs:         0,
			PrimaryRelayStartMs:   dhs,
			SecondaryRelayStartMs: dhs + phs,
			FallbackStartMs:       dhs + fhs,
		},
		{
			Name:                  "relay_won_last_zero_direct_headstart",
			RelayWonLast:          true,
			HasDirect:             true,
			RelayCount:            2,
			HasFallback:           true,
			DirectStartMs:         0,
			PrimaryRelayStartMs:   0,
			SecondaryRelayStartMs: phs,
			FallbackStartMs:       fhs,
		},
		{
			Name:                  "relay_only_no_direct",
			RelayWonLast:          false,
			HasDirect:             false,
			RelayCount:            2,
			HasFallback:           true,
			DirectStartMs:         0,
			PrimaryRelayStartMs:   0,
			SecondaryRelayStartMs: phs,
			FallbackStartMs:       fhs,
		},
	}

	f.TransitionCases = []pathraceTransitionCase{
		{
			Name:                "relay_to_direct_upgrade_clears_relay_winner",
			InitialRelayWonLast: true,
			Events: []struct {
				Kind     string `json:"kind"`
				PathKind string `json:"pathKind,omitempty"`
				Code     uint16 `json:"code,omitempty"`
				Reason   string `json:"reason,omitempty"`
			}{
				{Kind: "forget_node"},
				{Kind: "direct_win", PathKind: "direct"},
			},
			ExpectedOutcome:       "direct",
			ExpectedRelayWonLast:  false,
			AbortsRaceImmediately: false,
		},
		{
			Name:                "direct_fails_relay_wins_sets_relay_winner",
			InitialRelayWonLast: false,
			Events: []struct {
				Kind     string `json:"kind"`
				PathKind string `json:"pathKind,omitempty"`
				Code     uint16 `json:"code,omitempty"`
				Reason   string `json:"reason,omitempty"`
			}{
				{Kind: "direct_close", PathKind: "direct", Code: wire.CodeNotAdmitted},
				{Kind: "relay_win", PathKind: "primary_relay"},
			},
			ExpectedOutcome:       "relay",
			ExpectedRelayWonLast:  true,
			AbortsRaceImmediately: false,
		},
		{
			Name:                "direct_unauthenticated_4401_does_not_abort_race",
			InitialRelayWonLast: false,
			Events: []struct {
				Kind     string `json:"kind"`
				PathKind string `json:"pathKind,omitempty"`
				Code     uint16 `json:"code,omitempty"`
				Reason   string `json:"reason,omitempty"`
			}{
				{Kind: "direct_close", PathKind: "direct", Code: wire.CodeNotAdmitted},
			},
			ExpectedOutcome:       "continue",
			ExpectedRelayWonLast:  false,
			AbortsRaceImmediately: false,
		},
		{
			Name:                "relay_4401_aborts_race_immediately",
			InitialRelayWonLast: false,
			Events: []struct {
				Kind     string `json:"kind"`
				PathKind string `json:"pathKind,omitempty"`
				Code     uint16 `json:"code,omitempty"`
				Reason   string `json:"reason,omitempty"`
			}{
				{Kind: "relay_close", PathKind: "primary_relay", Code: wire.CodeNotAdmitted},
			},
			ExpectedOutcome:       "refused",
			ExpectedRelayWonLast:  false,
			AbortsRaceImmediately: true,
		},
		{
			Name:                "explained_refusal_on_direct_aborts_race",
			InitialRelayWonLast: false,
			Events: []struct {
				Kind     string `json:"kind"`
				PathKind string `json:"pathKind,omitempty"`
				Code     uint16 `json:"code,omitempty"`
				Reason   string `json:"reason,omitempty"`
			}{
				{Kind: "explained_refusal", PathKind: "direct", Code: wire.CodeNotAdmitted, Reason: session.RefusedUnlisted},
			},
			ExpectedOutcome:       "refused",
			ExpectedRelayWonLast:  false,
			AbortsRaceImmediately: true,
		},
		{
			Name:                "bad_message2_on_relay_continues_race",
			InitialRelayWonLast: false,
			Events: []struct {
				Kind     string `json:"kind"`
				PathKind string `json:"pathKind,omitempty"`
				Code     uint16 `json:"code,omitempty"`
				Reason   string `json:"reason,omitempty"`
			}{
				{Kind: "bad_msg2", PathKind: "primary_relay", Code: wire.CodeCrypto},
			},
			ExpectedOutcome:       "continue",
			ExpectedRelayWonLast:  false,
			AbortsRaceImmediately: false,
		},
		{
			Name:                "direct_confirm_failure_retries_relay_only",
			InitialRelayWonLast: false,
			Events: []struct {
				Kind     string `json:"kind"`
				PathKind string `json:"pathKind,omitempty"`
				Code     uint16 `json:"code,omitempty"`
				Reason   string `json:"reason,omitempty"`
			}{
				{Kind: "direct_confirm_fail", PathKind: "direct"},
			},
			ExpectedOutcome:       "retry_relay_only",
			ExpectedRelayWonLast:  false,
			AbortsRaceImmediately: false,
		},
		{
			Name:                "cancel_after_confirm_does_not_record_relay_winner",
			InitialRelayWonLast: false,
			Events: []struct {
				Kind     string `json:"kind"`
				PathKind string `json:"pathKind,omitempty"`
				Code     uint16 `json:"code,omitempty"`
				Reason   string `json:"reason,omitempty"`
			}{
				{Kind: "cancel_after_confirm", PathKind: "primary_relay"},
			},
			ExpectedOutcome:       "canceled",
			ExpectedRelayWonLast:  false,
			AbortsRaceImmediately: true,
		},
	}
	return f
}

// ---- 05-identity-login.json ----

type validationCase struct {
	Value string `json:"value"`
	Valid bool   `json:"valid"`
}

type proofCase struct {
	Name       string `json:"name"`
	MessageHex string `json:"messageHex"`
	ProofB64   string `json:"proofB64"`
}

type assertionCheckCase struct {
	Name       string `json:"name"`
	BodyB64    string `json:"bodyB64"`
	SigB64     string `json:"sigB64"`
	Iss        string `json:"iss"`
	Sub        string `json:"sub"`
	AccountID  string `json:"accountId,omitempty"`
	Provider   string `json:"provider,omitempty"`
	SignPub    string `json:"signPub"`
	NoisePub   string `json:"noisePub"`
	NowUnix    int64  `json:"nowUnix"`
	ExpectedOK bool   `json:"expectedOk"`
}

type identityLoginFile struct {
	Schema string `json:"schema"`
	Node   struct {
		SignSeed    string `json:"signSeed"`
		NoisePriv   string `json:"noisePriv"`
		SignPubHex  string `json:"signPubHex"`
		SignPubB64  string `json:"signPubB64"`
		NoisePubHex string `json:"noisePubHex"`
		NoisePubB64 string `json:"noisePubB64"`
		NodeID      string `json:"nodeId"`
		Fingerprint string `json:"fingerprint"`
	} `json:"node"`
	PhoneFromNoiseKey struct {
		NoisePrivHex string `json:"noisePrivHex"`
		SignSeedHex  string `json:"signSeedHex"`
		SignPubB64   string `json:"signPubB64"`
		NoisePubB64  string `json:"noisePubB64"`
		NodeID       string `json:"nodeId"`
		Fingerprint  string `json:"fingerprint"`
	} `json:"phoneFromNoiseKey"`
	LoginKey struct {
		SeedHex string `json:"seedHex"`
		PubB64  string `json:"pubB64"`
		Kid     string `json:"kid"`
	} `json:"loginKey"`
	ValidNodeIDs    []validationCase     `json:"validNodeIds"`
	ValidNames      []validationCase     `json:"validNames"`
	ValidAccountIDs []validationCase     `json:"validAccountIds"`
	Proofs          []proofCase          `json:"proofs"`
	AssertionHash   string               `json:"assertionHash"`
	AssertionChecks []assertionCheckCase `json:"assertionChecks"`
}

func buildIdentityLoginFile(t *testing.T) identityLoginFile {
	t.Helper()
	h := hex.EncodeToString
	var f identityLoginFile
	f.Schema = "pen-conformance/1"

	// Node identity
	signSeed := bytes.Repeat([]byte{0x41}, 32)
	noisePriv := bytes.Repeat([]byte{0x42}, 32)
	nodeID, err := ident.FromSeeds(signSeed, noisePriv)
	if err != nil {
		t.Fatal(err)
	}
	f.Node.SignSeed = h(signSeed)
	f.Node.NoisePriv = h(noisePriv)
	f.Node.SignPubHex = h(nodeID.SignPub)
	f.Node.SignPubB64 = ident.B64.EncodeToString(nodeID.SignPub)
	f.Node.NoisePubHex = h(nodeID.NoisePub)
	f.Node.NoisePubB64 = ident.B64.EncodeToString(nodeID.NoisePub)
	f.Node.NodeID = nodeID.NodeID()
	f.Node.Fingerprint = ident.Fingerprint(nodeID.NoisePub)

	// Phone identity derived from raw unclamped X25519 private key alone
	phoneNoisePriv := bytes.Repeat([]byte{0x7a}, 32)
	phoneID, err := mobile.IdentityFromNoiseKey(phoneNoisePriv)
	if err != nil {
		t.Fatal(err)
	}
	phoneSecret := phoneID.Secret()
	phoneSignPub, _ := ident.DecodeKey(phoneID.SignPub())
	phoneNoisePub, _ := ident.DecodeKey(phoneID.NoisePub())
	f.PhoneFromNoiseKey.NoisePrivHex = h(phoneNoisePriv)
	f.PhoneFromNoiseKey.SignSeedHex = h(phoneSecret[:32])
	f.PhoneFromNoiseKey.SignPubB64 = phoneID.SignPub()
	f.PhoneFromNoiseKey.NoisePubB64 = phoneID.NoisePub()
	f.PhoneFromNoiseKey.NodeID = ident.NodeID(phoneSignPub)
	f.PhoneFromNoiseKey.Fingerprint = ident.Fingerprint(phoneNoisePub)

	// Login key
	loginSeed := bytes.Repeat([]byte{0x4c}, 32)
	loginPriv := ed25519.NewKeyFromSeed(loginSeed)
	loginPub := loginPriv.Public().(ed25519.PublicKey)
	loginKey := login.Key{Kid: login.Kid(loginPub), Pub: ident.B64.EncodeToString(loginPub)}
	f.LoginKey.SeedHex = h(loginSeed)
	f.LoginKey.PubB64 = loginKey.Pub
	f.LoginKey.Kid = loginKey.Kid

	// Validation vectors
	for _, s := range []string{nodeID.NodeID(), "gr2q7gf5lh6pzfdnurnkvputhm", "short", "GR2Q7GF5LH6PZFDNURNKVPUTHM", "gr2q7gf5lh6pzfdnurnkvputh8", "gr2q7gf5lh6pzfdnurnkvputhm!"} {
		f.ValidNodeIDs = append(f.ValidNodeIDs, validationCase{Value: s, Valid: ident.ValidNodeID(s)})
	}
	for _, s := range []string{"box-1", "a", "my_mac.01", "", "-bad", "Bad", "has space", "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"} {
		f.ValidNames = append(f.ValidNames, validationCase{Value: s, Valid: ident.ValidName(s)})
	}
	for _, s := range []string{"acct_123:abc-1.0", "112233", "", "-bad", "acct..evil", "has space"} {
		f.ValidAccountIDs = append(f.ValidAccountIDs, validationCase{Value: s, Valid: login.ValidAccountID(s)})
	}

	// Issue a valid assertion with accountId + provider and one legacy (empty provider defaults to google)
	const iss = "https://auth.trygoat.ai"
	const sub = "112233445566778899000"
	const email = "person@example.com"
	const acctID = "acct_01JSTAGE4TEST"
	const issuedAt int64 = 1794300000
	aModern, err := login.IssueWithAccount(loginPriv, iss, sub, email, acctID, login.ProviderGitHub, nodeID.SignPub, nodeID.NoisePub, time.Unix(issuedAt, 0))
	if err != nil {
		t.Fatal(err)
	}
	aLegacy, err := login.Issue(loginPriv, iss, sub, email, nodeID.SignPub, nodeID.NoisePub, time.Unix(issuedAt, 0))
	if err != nil {
		t.Fatal(err)
	}
	f.AssertionHash = aModern.Hash()

	// All login proof messages & Ed25519 signatures
	deviceCodeRaw := make([]byte, 32)
	for i := range deviceCodeRaw {
		deviceCodeRaw[i] = byte(0xa0 + i)
	}
	deviceCodeB64 := ident.B64.EncodeToString(deviceCodeRaw)
	const tsMs uint64 = 1794300000123
	const meshID = "aaaaaaaaaaaaaaaaaaaaaaaaaa"
	signProof := func(name string, msg []byte) proofCase {
		sig := ed25519.Sign(nodeID.SignPriv, msg)
		return proofCase{Name: name, MessageHex: h(msg), ProofB64: ident.B64.EncodeToString(sig)}
	}
	f.Proofs = []proofCase{
		signProof("start", login.StartMessage(nodeID.SignPub, nodeID.NoisePub, "box-1")),
		signProof("poll", login.PollMessage(deviceCodeB64)),
		signProof("forget", login.ForgetMessage(nodeID.NodeID(), tsMs)),
		signProof("register", login.RegisterMessage(aModern.Body, meshID)),
		signProof("entitlement_refresh", login.EntitlementRefreshMessage(acctID, tsMs)),
		signProof("delete_account", login.DeleteAccountMessage(acctID, tsMs)),
		signProof("early_access_redeem", login.RedeemEarlyAccessMessage(acctID, " goat-ab12-cd34 ", tsMs)),
		signProof("mesh_vouch", login.VouchMessage(acctID, meshID, nodeID.SignPub, nodeID.NoisePub, tsMs)),
		signProof("link_identity", login.LinkIdentityMessage(aModern.Body, login.ProviderGoogle, "id-token-sample")),
		signProof("apple_signin", login.AppleSignInMessage(nodeID.SignPub, nodeID.NoisePub, "iphone-1", "apple-jwt-sample", "nonce-123")),
	}

	// Assertion verification cases including exact 600s lifetime, skew boundaries, accountId/provider binding, legacy google default, control chars, duplicate JSON key
	signBody := func(body []byte) (string, string) {
		sum := sha256.Sum256(body)
		digest := append([]byte("pen-login/1 assertion"), sum[:]...)
		sig := ed25519.Sign(loginPriv, digest)
		return ident.B64.EncodeToString(body), ident.B64.EncodeToString(sig)
	}
	modBodyB64, modSigB64 := ident.B64.EncodeToString(aModern.Body), ident.B64.EncodeToString(aModern.Sig)
	legBodyB64, legSigB64 := ident.B64.EncodeToString(aLegacy.Body), ident.B64.EncodeToString(aLegacy.Sig)
	badLifetimeBody, badLifetimeSig := signBody([]byte(`{"v":1,"iss":"` + iss + `","kid":"` + loginKey.Kid + `","sub":"` + sub + `","email":"` + email + `","signPub":"` + f.Node.SignPubB64 + `","noisePub":"` + f.Node.NoisePubB64 + `","iat":1794300000,"exp":1794300601}`))
	dupKeyBody, dupKeySig := signBody([]byte(`{"v":1,"v":1,"iss":"` + iss + `","kid":"` + loginKey.Kid + `","sub":"` + sub + `","email":"` + email + `","signPub":"` + f.Node.SignPubB64 + `","noisePub":"` + f.Node.NoisePubB64 + `","iat":1794300000,"exp":1794300600}`))
	ctrlEmailBody, ctrlEmailSig := signBody([]byte(`{"v":1,"iss":"` + iss + `","kid":"` + loginKey.Kid + `","sub":"` + sub + `","email":"a\u001b[2Jb@example.com","signPub":"` + f.Node.SignPubB64 + `","noisePub":"` + f.Node.NoisePubB64 + `","iat":1794300000,"exp":1794300600}`))
	badSig := append([]byte(nil), aModern.Sig...)
	badSig[0] ^= 0xff

	f.AssertionChecks = []assertionCheckCase{
		{Name: "modern_valid_at_iat", BodyB64: modBodyB64, SigB64: modSigB64, Iss: iss, Sub: sub, AccountID: acctID, Provider: login.ProviderGitHub, SignPub: f.Node.SignPubB64, NoisePub: f.Node.NoisePubB64, NowUnix: issuedAt, ExpectedOK: true},
		{Name: "modern_valid_59s_after_exp", BodyB64: modBodyB64, SigB64: modSigB64, Iss: iss, Sub: sub, AccountID: acctID, Provider: login.ProviderGitHub, SignPub: f.Node.SignPubB64, NoisePub: f.Node.NoisePubB64, NowUnix: issuedAt + 659, ExpectedOK: true},
		{Name: "modern_valid_60s_before_iat", BodyB64: modBodyB64, SigB64: modSigB64, Iss: iss, Sub: sub, AccountID: acctID, Provider: login.ProviderGitHub, SignPub: f.Node.SignPubB64, NoisePub: f.Node.NoisePubB64, NowUnix: issuedAt - 60, ExpectedOK: true},
		{Name: "modern_expired_60s_after_exp", BodyB64: modBodyB64, SigB64: modSigB64, Iss: iss, Sub: sub, AccountID: acctID, Provider: login.ProviderGitHub, SignPub: f.Node.SignPubB64, NoisePub: f.Node.NoisePubB64, NowUnix: issuedAt + 660, ExpectedOK: false},
		{Name: "modern_future_61s_before_iat", BodyB64: modBodyB64, SigB64: modSigB64, Iss: iss, Sub: sub, AccountID: acctID, Provider: login.ProviderGitHub, SignPub: f.Node.SignPubB64, NoisePub: f.Node.NoisePubB64, NowUnix: issuedAt - 61, ExpectedOK: false},
		{Name: "modern_wrong_account_id", BodyB64: modBodyB64, SigB64: modSigB64, Iss: iss, Sub: sub, AccountID: "acct_OTHER", Provider: login.ProviderGitHub, SignPub: f.Node.SignPubB64, NoisePub: f.Node.NoisePubB64, NowUnix: issuedAt, ExpectedOK: false},
		{Name: "modern_bad_signature", BodyB64: modBodyB64, SigB64: ident.B64.EncodeToString(badSig), Iss: iss, Sub: sub, AccountID: acctID, Provider: login.ProviderGitHub, SignPub: f.Node.SignPubB64, NoisePub: f.Node.NoisePubB64, NowUnix: issuedAt, ExpectedOK: false},
		{Name: "legacy_empty_provider_defaults_google", BodyB64: legBodyB64, SigB64: legSigB64, Iss: iss, Sub: sub, Provider: login.ProviderGoogle, SignPub: f.Node.SignPubB64, NoisePub: f.Node.NoisePubB64, NowUnix: issuedAt, ExpectedOK: true},
		{Name: "legacy_wrong_provider_github", BodyB64: legBodyB64, SigB64: legSigB64, Iss: iss, Sub: sub, Provider: login.ProviderGitHub, SignPub: f.Node.SignPubB64, NoisePub: f.Node.NoisePubB64, NowUnix: issuedAt, ExpectedOK: false},
		{Name: "reject_lifetime_601s", BodyB64: badLifetimeBody, SigB64: badLifetimeSig, Iss: iss, Sub: sub, SignPub: f.Node.SignPubB64, NoisePub: f.Node.NoisePubB64, NowUnix: issuedAt, ExpectedOK: false},
		{Name: "reject_duplicate_json_key", BodyB64: dupKeyBody, SigB64: dupKeySig, Iss: iss, Sub: sub, SignPub: f.Node.SignPubB64, NoisePub: f.Node.NoisePubB64, NowUnix: issuedAt, ExpectedOK: false},
		{Name: "reject_control_char_email", BodyB64: ctrlEmailBody, SigB64: ctrlEmailSig, Iss: iss, Sub: sub, SignPub: f.Node.SignPubB64, NoisePub: f.Node.NoisePubB64, NowUnix: issuedAt, ExpectedOK: false},
	}

	return f
}

func checkOrWriteJSON[T any](t *testing.T, path string, got T) T {
	t.Helper()
	if *updateConformance {
		b, err := json.MarshalIndent(got, "", "  ")
		if err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(path, append(b, '\n'), 0o644); err != nil {
			t.Fatal(err)
		}
	}
	raw, err := os.ReadFile(path)
	if err != nil {
		t.Fatalf("read %s: %v", path, err)
	}
	var want T
	if err := json.Unmarshal(raw, &want); err != nil {
		t.Fatalf("unmarshal %s: %v", path, err)
	}
	if !reflect.DeepEqual(got, want) {
		t.Fatalf("%s does not match authoritative Go implementation", path)
	}
	return want
}

func TestConformanceNoiseFileSchema(t *testing.T) {
	raw, err := os.ReadFile("01-noise-handshake.json")
	if err != nil {
		t.Fatal(err)
	}
	var meta struct {
		Schema string `json:"schema"`
	}
	if err := json.Unmarshal(raw, &meta); err != nil {
		t.Fatal(err)
	}
	if meta.Schema != "pen-conformance/1" {
		t.Fatalf("unexpected schema %q", meta.Schema)
	}
}

func TestConformanceWireFrames(t *testing.T) {
	want := checkOrWriteJSON(t, "02-wire-frames.json", buildWireFramesFile())
	for _, f := range want.MuxFrames {
		raw, err := hex.DecodeString(f.Hex)
		if err != nil {
			t.Fatal(err)
		}
		dec, err := wire.DecodeFrame(raw)
		if err != nil {
			t.Fatalf("%s: decode failed: %v", f.Name, err)
		}
		if dec.Type != f.Type || dec.SID != f.SID || hex.EncodeToString(dec.Payload) != f.Payload {
			t.Fatalf("%s: mismatch %+v", f.Name, dec)
		}
		if f.Type == wire.FrameClose && dec.CloseCode() != f.Code {
			t.Fatalf("%s: close code %d want %d", f.Name, dec.CloseCode(), f.Code)
		}
	}
	for _, e := range want.MuxFrameErrors {
		raw, _ := hex.DecodeString(e.Hex)
		_, err := wire.DecodeFrame(raw)
		if err == nil {
			t.Fatalf("%s: expected decode error", e.Name)
		}
		if e.IsReserved && err != wire.ErrReserved {
			t.Fatalf("%s: expected ErrReserved, got %v", e.Name, err)
		}
	}
	// Verify all 9 stream reject vectors live against stream.Splice.
	for _, r := range want.StreamRejects {
		near, far := relay.Pipe()
		in, unused := io.Pipe()
		stalled, out := io.Pipe()
		done := make(chan error, 1)
		go func() { done <- stream.Splice(context.Background(), near, in, out, nil) }()
		for range r.Fill {
			if far.Send(append([]byte{stream.TypeData}, make([]byte, r.FillSize)...)) != nil {
				break
			}
		}
		for _, recHex := range r.Records {
			b, _ := hex.DecodeString(recHex)
			if far.Send(b) != nil {
				break
			}
		}
		gotCode := relay.CodeOf(<-done)
		_ = in.Close()
		_ = unused.Close()
		_ = stalled.Close()
		_ = out.Close()
		if gotCode != r.Code {
			t.Fatalf("%s: stream.Splice closed %d want %d", r.Why, gotCode, r.Code)
		}
	}
}

func TestConformanceRelayProtocol(t *testing.T) {
	want := checkOrWriteJSON(t, "03-relay-protocol.json", buildRelayProtocolFile())
	for _, a := range want.Acks {
		n, ok := wire.ParseAck(a.Text)
		if ok != (a.Value != nil) || (ok && n != *a.Value) {
			t.Fatalf("ParseAck(%q) = (%d, %v)", a.Text, n, ok)
		}
	}
	for _, c := range want.ControlStreams {
		if got := pathrace.ControlStream(session.Payload{Stream: c.Stream, Name: c.Name}); got != c.IsControl {
			t.Fatalf("ControlStream(%+v) = %v want %v", c, got, c.IsControl)
		}
	}
}

func TestConformancePathraceSelection(t *testing.T) {
	want := checkOrWriteJSON(t, "04-pathrace-selection.json", buildPathraceFile())
	if want.DirectHeadStartMs != pathrace.DirectHeadStart().Milliseconds() ||
		want.PrimaryHeadStartMs != pathrace.PrimaryHeadStart().Milliseconds() ||
		want.FallbackHeadStartMs != pathrace.FallbackHeadStart().Milliseconds() {
		t.Fatal("pathrace headstart constants drifted")
	}
	// Verify NodeRefused helper matches vector expectations.
	if !pathrace.NodeRefused(&relay.CloseError{Code: wire.CodeNotAdmitted}) {
		t.Fatal("NodeRefused must be true for relay 4401")
	}
	if pathrace.NodeRefused(session.ErrBadMessage2) {
		t.Fatal("NodeRefused must be false for ErrBadMessage2")
	}
}

func TestConformanceIdentityLogin(t *testing.T) {
	want := checkOrWriteJSON(t, "05-identity-login.json", buildIdentityLoginFile(t))
	loginKey := login.Key{Kid: want.LoginKey.Kid, Pub: want.LoginKey.PubB64}
	for _, c := range want.AssertionChecks {
		wireJSON, _ := json.Marshal(map[string]string{"body": c.BodyB64, "sig": c.SigB64})
		var a login.Assertion
		err := json.Unmarshal(wireJSON, &a)
		if err == nil {
			b := login.Binding{LoginURL: c.Iss, Key: loginKey, Sub: c.Sub, AccountID: c.AccountID, Provider: c.Provider}
			err = a.Check(b, time.Unix(c.NowUnix, 0))
		}
		if (err == nil) != c.ExpectedOK {
			t.Fatalf("%s: got ok=%v (err=%v), want ok=%v", c.Name, err == nil, err, c.ExpectedOK)
		}
	}
}
