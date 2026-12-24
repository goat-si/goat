package host

// Lane P1-A (proto) vectors: Go's own session, cli, state and relay packages decide every expected value. With
// -update-host-vectors each test rewrites its proto-*.json file; without it the test regenerates the value and fails
// unless the file on disk is byte-for-byte what Go produces now. Randomness is pinned with cryptotest.SetGlobalRandom, so
// the Go-made handshake messages are the same on every run. crates/goat2-pen-proto/tests/proto_*.rs reads the files.

// Lane P1-A tokens vectors: Go's net/url, wire.RelayOrigin, mesh.ValidRelayList, mesh.ParseToken, mesh.Subject,
// mesh.ValidMintID, login.ValidTempWebOrigin and the daemon's tempWebIdentityLine decide every expected value in
// proto-tokens.json. crates/goat2-pen-proto/tests/proto_tokens.rs checks the Rust port against each entry. Nothing here
// is random: keys are SHA-256 of fixed labels.

import (
	"bytes"
	"context"
	"crypto/sha256"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"go/ast"
	"go/format"
	"go/parser"
	"go/token"
	"net/url"
	"os"
	"path/filepath"
	"reflect"
	"regexp"
	"runtime"
	"slices"
	"strconv"
	"strings"
	"testing"
	"testing/cryptotest"
	"time"
	"unicode"
	"unicode/utf8"
	_ "unsafe" // for go:linkname

	"github.com/goat-si/goat/apps/pen/internal/cli"
	"github.com/goat-si/goat/apps/pen/internal/daemon"
	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/login"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/session"
	"github.com/goat-si/goat/apps/pen/internal/state"
	"github.com/goat-si/goat/apps/pen/internal/strictjson"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// protoCoreToolchain is the Go version pen/go.mod names ("go1.26.0"), the toolchain release and CI build goat2-pen
// with (go-version-file: pen/go.mod), and whether this test runs on it.
func protoCoreToolchain(t *testing.T) (string, bool) {
	t.Helper()
	mod, err := os.ReadFile(filepath.Join("..", "..", "go.mod"))
	if err != nil {
		t.Fatal(err)
	}
	m := regexp.MustCompile(`(?m)^go (\S+)\s*$`).FindSubmatch(mod)
	if m == nil {
		t.Fatal("pen/go.mod names no go version")
	}
	want := "go" + string(m[1])
	return want, runtime.Version() == want
}

// protoCoreCompare writes data to name (with -update-host-vectors) or checks the file against it. The vectors pin the
// Go that builds goat2-pen, so they are written only on pen/go.mod's toolchain, and compared there byte for byte. On
// another Go, mask (when not nil) removes the parts that follow the running toolchain rather than goat2-pen's (its
// Unicode tables, its net/url host rules) from both sides, and everything else must still be equal.
func protoCoreCompare(t *testing.T, name string, data []byte, mask func(map[string]any) int) {
	t.Helper()
	want, shipping := protoCoreToolchain(t)
	if *updateHostVectors {
		if !shipping {
			t.Fatalf("%s: the vectors are written by %s (pen/go.mod), not %s; run GOTOOLCHAIN=%s go test ./conformance-vectors/host -update-host-vectors", name, want, runtime.Version(), want)
		}
		if err := os.WriteFile(name, data, 0o644); err != nil {
			t.Fatal(err)
		}
		return
	}
	disk, err := os.ReadFile(name)
	if err != nil {
		t.Fatalf("%s: %v (run GOTOOLCHAIN=%s go test ./conformance-vectors/host -update-host-vectors)", name, err, want)
	}
	if shipping || mask == nil {
		if !bytes.Equal(disk, data) {
			t.Fatalf("%s differs from what %s produces now; run GOTOOLCHAIN=%s go test ./conformance-vectors/host -update-host-vectors and review the diff", name, runtime.Version(), want)
		}
		return
	}
	var onDisk, now map[string]any
	if err := json.Unmarshal(disk, &onDisk); err != nil {
		t.Fatal(err)
	}
	if err := json.Unmarshal(data, &now); err != nil {
		t.Fatal(err)
	}
	left, right := mask(onDisk), mask(now)
	if !reflect.DeepEqual(onDisk, now) {
		t.Fatalf("%s differs from what %s produces now, outside the parts that follow the toolchain; the vectors are %s's: run GOTOOLCHAIN=%s go test ./conformance-vectors/host", name, runtime.Version(), want, want)
	}
	t.Logf("%s: running %s, not %s (pen/go.mod): compared without the toolchain-dependent parts (%d entries on disk, %d now); CI compares them byte for byte", name, runtime.Version(), want, left, right)
}

// protoCoreFile is protoCoreCompare of v as indented JSON, for vectors that do not depend on the toolchain.
func protoCoreFile(t *testing.T, name string, v any) {
	t.Helper()
	protoCoreFileMasked(t, name, v, nil)
}

// protoCoreFileMasked is protoCoreCompare of v as indented JSON.
func protoCoreFileMasked(t *testing.T, name string, v any, mask func(map[string]any) int) {
	t.Helper()
	b, err := json.MarshalIndent(v, "", "  ")
	if err != nil {
		t.Fatal(err)
	}
	protoCoreCompare(t, name, append(b, '\n'), mask)
}

func protoCoreHex(b []byte) string { return hex.EncodeToString(b) }

// protoCoreConn is a relay.Conn that hands out queued frames, records what is sent and the close, and then reads as a
// clean close (1000).
type protoCoreConn struct {
	in     [][]byte
	sent   [][]byte
	closed uint16
}

func (c *protoCoreConn) Send(p []byte) error {
	c.sent = append(c.sent, append([]byte(nil), p...))
	return nil
}

func (c *protoCoreConn) Recv(context.Context) ([]byte, error) {
	if len(c.in) == 0 {
		return nil, &relay.CloseError{Code: wire.CodeNormal}
	}
	b := c.in[0]
	c.in = c.in[1:]
	return b, nil
}

func (c *protoCoreConn) Close(code uint16) error {
	c.closed = code
	return nil
}

// protoRespNode is the responder of every responder vector.
func protoRespNode(t *testing.T) *ident.Identity {
	id, err := ident.FromSeeds(bytes.Repeat([]byte{0x11}, 32), bytes.Repeat([]byte{0x22}, 32))
	if err != nil {
		t.Fatal(err)
	}
	return id
}

var protoRespModes = map[string]session.PQMode{"prefer": session.PQPrefer, "require": session.PQRequire, "off": session.PQOff}

// protoRespMessage1 is message 1 of Go's initiator under policy pq, for payload p (a session.Payload or raw JSON).
func protoRespMessage1(t *testing.T, node *ident.Identity, kind byte, pq string, psk []byte, p any) []byte {
	t.Helper()
	initiator, err := ident.Generate(nil)
	if err != nil {
		t.Fatal(err)
	}
	session.SetPQMode(protoRespModes[pq])
	c := &protoCoreConn{}
	_, err = session.InitiateHandshake(context.Background(), c, kind, node.NodeID(), node.NoisePub, initiator, psk, p)
	if len(c.sent) == 0 {
		t.Fatalf("initiator sent nothing: %v", err)
	}
	return c.sent[0]
}

// protoRespCase is one responder vector: message 1 and the Go responder's answer to it.
type protoRespCase struct {
	Name string `json:"name"`
	// Canonical is false for a payload Go's initiator would never write (raw JSON); see blueprint X-1.
	Canonical bool   `json:"canonical"`
	Message1  string `json:"message1"`
	PQ        string `json:"pq"`
	// Admit is the admission decision: accept, psk, shortpsk, refuse, caps, or explain:<reason>.
	Admit string `json:"admit"`
	// Close is the code the responder closed with before any confirmation (0: it answered and waited).
	Close uint16 `json:"close"`
	// Message2 is whether a message 2 went out, and Message2Len its length (which tells the classical, rekey-echo and
	// hybrid answers apart).
	Message2    bool `json:"message2"`
	Message2Len int  `json:"message2Len"`
	// Admitted is whether the responder reached the admission decision, and AdmitStream the stream it decoded there
	// (what the node routes on).
	Admitted    bool   `json:"admitted"`
	AdmitStream string `json:"admitStream,omitempty"`
}

func protoRespAdmit(decision string, psk []byte) session.AdmitFunc {
	return func(byte, []byte, session.Payload) ([]byte, error) {
		switch {
		case decision == "accept":
			return nil, nil
		case decision == "psk":
			return psk, nil
		case decision == "shortpsk":
			return psk[:31], nil
		case decision == "refuse":
			return nil, errors.New("not admitted")
		case decision == "caps":
			return nil, &relay.CloseError{Code: wire.CodeCaps}
		case strings.HasPrefix(decision, "explain:"):
			return nil, &session.Refusal{Reason: strings.TrimPrefix(decision, "explain:")}
		}
		panic("decision " + decision)
	}
}

func protoRespRun(t *testing.T, node *ident.Identity, name string, canonical bool, m1 []byte, pq, decision string, psk []byte) protoRespCase {
	session.SetPQMode(protoRespModes[pq])
	c := &protoCoreConn{in: [][]byte{m1}}
	admit := protoRespAdmit(decision, psk)
	admitted, stream := false, ""
	_, _ = session.Respond(context.Background(), c, node, node.NodeID(), func(kind byte, remote []byte, p session.Payload) ([]byte, error) {
		admitted, stream = true, p.Stream
		return admit(kind, remote, p)
	})
	out := protoRespCase{Name: name, Canonical: canonical, Message1: protoCoreHex(m1), PQ: pq, Admit: decision, Close: c.closed,
		Admitted: admitted, AdmitStream: stream}
	if len(c.sent) > 0 {
		out.Message2, out.Message2Len = true, len(c.sent[0])
	}
	return out
}

func TestProtoResponderVectors(t *testing.T) {
	cryptotest.SetGlobalRandom(t, 0x91a1)
	defer session.SetPQMode(session.PQPrefer)
	node := protoRespNode(t)
	psk := bytes.Repeat([]byte{0x5a}, 32)
	long := strings.Repeat("a", 1990)
	type payload struct {
		name string
		kind byte
		p    session.Payload
	}
	payloads := []payload{
		{"tcp", session.KindSession, session.Payload{V: 1, Stream: "tcp", Port: 22}},
		{"mesh", session.KindSession, session.Payload{V: 1, Stream: "mesh"}},
		{"service-asking", session.KindSession, session.Payload{V: 1, Stream: "service", Name: "goat2", Refusal: 1}},
		{"addrs", session.KindSession, session.Payload{V: 1, Stream: "addrs"}},
		{"join-code", session.KindSession, session.Payload{V: 1, Stream: "join-code", Name: "box-1"}},
		{"long-name", session.KindSession, session.Payload{V: 1, Stream: "service", Name: long}},
		{"join", session.KindJoin, session.Payload{V: 1, Stream: "join", Invite: session.InviteID(psk), Name: "joiner"}},
		{"service-pair", session.KindJoin, session.Payload{V: 1, Stream: "service-pair", Invite: session.ServiceInviteID(psk), Name: "goat2"}},
		{"account", session.KindAccount, session.Payload{V: 1, Stream: "account", Name: "box-1"}},
		{"account-phone", session.KindAccount, session.Payload{V: 1, Stream: "account-phone", Name: "Phone"}},
	}
	var cases []protoRespCase
	modes := []string{"prefer", "require", "off"}
	for _, p := range payloads {
		decision := "accept"
		if p.kind == session.KindJoin {
			decision = "psk"
		}
		for _, im := range modes {
			m1 := protoRespMessage1(t, node, p.kind, im, psk, p.p)
			for _, rm := range modes {
				cases = append(cases, protoRespRun(t, node, fmt.Sprintf("%s %s/%s", p.name, im, rm), true, m1, rm, decision, psk))
			}
		}
	}
	// Refusals, explained only on kind 0x01 with refusal 1.
	for _, p := range payloads {
		m1 := protoRespMessage1(t, node, p.kind, "prefer", psk, p.p)
		for _, d := range []string{"refuse", "caps", "explain:unlisted", "explain:unregistered"} {
			cases = append(cases, protoRespRun(t, node, fmt.Sprintf("%s %s", p.name, d), true, m1, "prefer", d, psk))
		}
		if p.kind == session.KindJoin {
			for _, d := range []string{"shortpsk", "accept"} {
				cases = append(cases, protoRespRun(t, node, fmt.Sprintf("%s %s", p.name, d), true, m1, "prefer", d, psk))
			}
		}
	}
	// Payloads Go's initiator never writes (raw JSON, as another implementation might).
	for i, raw := range []string{
		`{"v":1,"Stream":"tcp","port":22}`,
		`{"v":1,"stream":"tcp","port":22,"stream":"mesh"}`,
		`{"v":1,"stream":"tcp","port":70000}`,
		`{"v":1,"stream":"tcp","port":-1}`,
		`{"v":1,"stream":"tcp","port":"22"}`,
		`{"v":1,"port":22}`,
		`{"v":1,"stream":null}`,
		`{"v":1,"stream":"mesh","x":{"y":[1,2]}}`,
		`{"v":2,"stream":"mesh"}`,
		`{"v":"1","stream":"mesh"}`,
		`{"v":1.0,"stream":"mesh"}`,
		`{"v":1,"stream":"mesh","rekey":1024}`,
		`{"v":1,"stream":"mesh","rekey":"65536"}`,
		`{"v":1,"stream":"mesh","rekey":65536.0}`,
		`{"v":1,"stream":"mesh","pq":"x25519"}`,
		`{"v":1,"stream":"mesh","refusal":2}`,
		`{"v":1,"stream":"service","name":"goat2","refusal":1,"name":null}`,
		`[1]`,
		`"mesh"`,
		`{"v":1,"stream":"mesh"} `,
		`{"v":1,"stream":"mesh","V":2}`,
		`{"v":1,"stream":"mesh","Stream":"tcp","port":22}`,
		`{"v":1,"stream":"mesh","STREAM":"nope"}`,
		`{"v":1,"stream":"mesh","assertion":5}`,
		`{"v":1,"stream":"mesh","assertion":{"body":"!","sig":"!"}}`,
		`{"v":1,"stream":"mesh","tempWebGrant":"x"}`,
		`{"v":1,"stream":"mesh","Port":"22"}`,
	} {
		m1 := protoRespMessage1(t, node, session.KindSession, "prefer", nil, json.RawMessage(raw))
		cases = append(cases, protoRespRun(t, node, fmt.Sprintf("raw %d %s", i, raw), false, m1, "prefer", "accept", psk))
	}
	// Message 1 mutations (every one is 4400 in Go).
	base := protoRespMessage1(t, node, session.KindSession, "prefer", nil, payloads[0].p)
	mut := func(name string, b []byte) {
		cases = append(cases, protoRespRun(t, node, "mutation "+name, true, b, "prefer", "accept", psk))
	}
	mut("empty", []byte{})
	mut("kind only", base[:1])
	mut("33 bytes", base[:33])
	mut("96 bytes", base[:96])
	mut("last byte cut", base[:len(base)-1])
	mut("4097 bytes", append(append([]byte(nil), base...), make([]byte, 4097-len(base))...))
	for _, k := range []byte{0x00, 0x02, 0x05, 0xff} {
		b := append([]byte(nil), base...)
		b[0] = k
		mut(fmt.Sprintf("kind %#02x", k), b)
	}
	zero := append([]byte(nil), base...)
	copy(zero[1:33], make([]byte, 32))
	mut("zero ephemeral", zero)
	for _, pos := range []int{1, 40, 80, 81, 90, len(base) - 1} {
		b := append([]byte(nil), base...)
		b[pos] ^= 0x01
		mut(fmt.Sprintf("bit flip at %d", pos), b)
	}
	protoCoreFile(t, "proto-responder.json", map[string]any{
		"description": "Lane P1-A responder vectors: message 1 from Go's initiator (session.InitiateHandshake, policy in the name) and Go's responder (session.Respond) answer under pq and admit. Written by go test ./conformance-vectors/host -update-host-vectors.",
		"node":        map[string]string{"signSeed": protoCoreHex(bytes.Repeat([]byte{0x11}, 32)), "noisePriv": protoCoreHex(bytes.Repeat([]byte{0x22}, 32)), "nodeId": node.NodeID()},
		"psk":         protoCoreHex(psk),
		"cases":       cases,
	})
}

// protoPQValue is ParsePQMode's reading of one GOAT2_PEN_PQ value.
type protoPQValue struct {
	Value string `json:"valueHex"`
	Mode  string `json:"mode"`
	Error string `json:"error,omitempty"`
}

// protoPQMarker is SavedPQRequire's reading of one marker file.
type protoPQMarker struct {
	Contents string `json:"contentsHex"`
	Require  bool   `json:"require"`
}

func TestProtoPQVectors(t *testing.T) {
	var values []protoPQValue
	for _, v := range []string{
		"", "prefer", "PREFER", "on", " On\t", "require", "Require\n", "off", "OFF", "\u00a0off\u3000", "requ\u0130re",
		"\u212aon", "yes", "true", "0", "pq", "off,", "o ff", "\xffoff", "require\x00", "\u200brequire", "pr\u00e9fer",
		"\x85off", "\xc2\x85off", "\x1b[31m", "\"quoted\"", "back\\slash", "\U0001F600", "\ufeffprefer", "\a\b\f\v",
	} {
		m, err := session.ParsePQMode(v)
		row := protoPQValue{Value: protoCoreHex([]byte(v)), Mode: m.String()}
		if err != nil {
			row.Error = err.Error()
		}
		values = append(values, row)
	}
	st, err := state.OpenDir(filepath.Join(t.TempDir(), "home"))
	if err != nil {
		t.Fatal(err)
	}
	var markers []protoPQMarker
	for _, c := range []string{"require\n", "require", " require \r\n", "REQUIRE\n", "requires\n", "", "\n", "prefer\n", "\u00a0require\u2028", "\xffrequire", "require\x00"} {
		if err := os.WriteFile(st.Path("pq-require"), []byte(c), 0o600); err != nil {
			t.Fatal(err)
		}
		markers = append(markers, protoPQMarker{Contents: protoCoreHex([]byte(c)), Require: cli.SavedPQRequire(st)})
	}
	if err := os.Remove(st.Path("pq-require")); err != nil {
		t.Fatal(err)
	}
	if err := cli.SavePQRequire(st); err != nil {
		t.Fatal(err)
	}
	saved, err := os.ReadFile(st.Path("pq-require"))
	if err != nil {
		t.Fatal(err)
	}
	if err := os.Remove(st.Path("pq-require")); err != nil {
		t.Fatal(err)
	}
	upSource, err := os.ReadFile(filepath.Join("..", "..", "internal", "cli", "up.go"))
	if err != nil {
		t.Fatal(err)
	}
	note := regexp.MustCompile(`fmt\.Fprintln\(stderr, "(goat2-pen: --require-pq: [^"]*)"\)`).FindSubmatch(upSource)
	if note == nil {
		t.Fatal("the --require-pq note is no longer in pen/internal/cli/up.go")
	}
	protoCoreFile(t, "proto-pq.json", map[string]any{
		"description":   "Lane P1-A PQ policy vectors: session.ParsePQMode for GOAT2_PEN_PQ values, cli.SavedPQRequire for marker contents, and the marker cli.SavePQRequire writes.",
		"env":           state.Env("PQ"),
		"absentMarker":  cli.SavedPQRequire(st),
		"values":        values,
		"markers":       markers,
		"savedContents": protoCoreHex(saved),
		"requireNote":   string(note[1]),
	})
}

// protoIDCase is LoadIdentity's reading of one identity.json.
type protoIDCase struct {
	Body   string `json:"bodyHex"`
	NodeID string `json:"nodeId,omitempty"`
	// NoisePub is the loaded identity's X25519 public key (base64url), so both keys are pinned.
	NoisePub string `json:"noisePub,omitempty"`
	// Error is "json", "corrupt" or "badKeyLength" by Go's error text.
	Error string `json:"error,omitempty"`
}

func TestProtoIdentityVectors(t *testing.T) {
	st, err := state.OpenDir(filepath.Join(t.TempDir(), "home"))
	if err != nil {
		t.Fatal(err)
	}
	seed := "AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE"
	noise := "AgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgI"
	ok := `{"signSeed":"` + seed + `","noisePriv":"` + noise + `"}`
	var cases []protoIDCase
	for _, body := range []string{
		ok,
		"{\n  \"signSeed\": \"" + seed + "\",\n  \"noisePriv\": \"" + noise + "\"\n}\n",
		`{"SIGNSEED":"x","signseed":"` + seed + `","NoisePriv":"` + noise + `","noisePriv":null,"extra":[1,{"a":2}]}`,
		`{"signSeed":"` + seed[:20] + `\r\n` + seed[20:] + `","noisePriv":"` + noise + `"}`,
		`{"signSeed":"` + seed[:42] + `F","noisePriv":"` + noise + `"}`,
		`{"signSeed":"` + seed + `=","noisePriv":"` + noise + `"}`,
		`{"signSeed":"` + seed + `","noisePriv":"` + noise[:40] + `"}`,
		`{"signSeed":"` + seed + `AA","noisePriv":"` + noise + `"}`,
		`{"signSeed":"` + strings.ReplaceAll(seed, "A", "+") + `","noisePriv":"` + noise + `"}`,
		`{"signSeed":"` + seed + `"}`,
		`{"signSeed":1,"noisePriv":"` + noise + `"}`,
		`{"signSeed":"` + seed + `","noisePriv":"` + noise + `"} x`,
		"null", "{}", "[]", "", "{", "\"str\"",
		`{"si\u0067nSeed":"` + seed + `","noisePriv":"` + noise + `"}`,
		"{\"signSeed\":\"" + seed + "\",\"noisePriv\":\"" + noise + "\",\"bad\":\"\xff\"}",
	} {
		if err := os.WriteFile(st.Path("identity.json"), []byte(body), 0o600); err != nil {
			t.Fatal(err)
		}
		row := protoIDCase{Body: protoCoreHex([]byte(body))}
		id, err := st.LoadIdentity()
		switch {
		case err == nil:
			row.NodeID, row.NoisePub = id.NodeID(), ident.B64.EncodeToString(id.NoisePub)
		case err.Error() == "state: identity.json is corrupt":
			row.Error = "corrupt"
		case err.Error() == "ident: bad key length":
			row.Error = "badKeyLength"
		case strings.HasPrefix(err.Error(), "state: identity.json: "):
			row.Error = "json"
		default:
			t.Fatalf("unclassified error %v", err)
		}
		cases = append(cases, row)
	}
	protoCoreFile(t, "proto-identity.json", map[string]any{
		"description": "Lane P1-A identity.json vectors: state.Store.LoadIdentity on each body; error by Go's text (json: the wrapped encoding/json error).",
		"cases":       cases,
	})
}

// protoChalCase is one uplink challenge answer.
type protoChalCase struct {
	SignSeed  string `json:"signSeed"`
	NodeID    string `json:"nodeId"`
	Origin    string `json:"relayOrigin"`
	Challenge string `json:"challenge"`
	Answer    string `json:"answer"`
}

func TestProtoChallengeVectors(t *testing.T) {
	var cases []protoChalCase
	origins := []string{"wss://pen-relay.example.workers.dev", "ws://127.0.0.1:8787", "wss://[::1]:8443", "wss://158-180-76-7.sslip.io"}
	for i := 0; i < 8; i++ {
		seed := bytes.Repeat([]byte{byte(0x30 + i)}, 32)
		id, err := ident.FromSeeds(seed, bytes.Repeat([]byte{0x02}, 32))
		if err != nil {
			t.Fatal(err)
		}
		challenge := make([]byte, 32)
		for j := range challenge {
			challenge[j] = byte(i*31 + j)
		}
		origin := origins[i%len(origins)]
		cases = append(cases, protoChalCase{SignSeed: protoCoreHex(seed), NodeID: id.NodeID(), Origin: origin,
			Challenge: protoCoreHex(challenge), Answer: protoCoreHex(relay.AnswerChallenge(id, origin, challenge))})
	}
	protoCoreFile(t, "proto-challenge.json", map[string]any{
		"description": "Lane P1-A uplink challenge vectors (relay.AnswerChallenge) and the in-band renewal strings (wire.AuthRefresh*).",
		"cases":       cases,
		"renewal": map[string]string{
			"cap": wire.AuthRefreshCap, "prefix": wire.AuthRefreshPrefix, "ok": wire.AuthRefreshOK, "no": wire.AuthRefreshNo,
		},
	})
}

// The control corpus pins crates/goat2-pen-proto/src/control/** (lane P1-A): the JSON scanner, Request decoding with
// encoding/json's rules (plus the Rust-only continue member), bound-invite ops, registration holder ops,
// traffic.report, join.code follow-ups, strconv.Quote for unknown ops and every reply family, as Go writes them.
//
// Go is the oracle. Where the daemon's helpers are unexported, this file holds copies named with the protoCtl prefix;
// TestProtoControlCopies checks that each copy, with the prefix taken off, prints exactly as the production
// declaration in pen/internal/daemon, so a change there fails here until the copy follows.

type protoControlJSONCase struct {
	Hex   string `json:"hex"`
	Valid bool   `json:"valid"`
}
type protoControlErrorCase struct {
	Input string `json:"input"`
	Line  string `json:"line"`
}

// protoCtlRequest is daemon.Request with the Rust-only continue member of the switch contract: Go's own decoder on
// this struct is the oracle for the Rust Request, which carries continue as its last field.
type protoCtlRequest struct {
	daemon.Request
	Continue bool `json:"continue,omitempty"`
}

type protoCtlRequestCase struct {
	Hex     string `json:"hex"`
	OK      bool   `json:"ok"`
	GoOK    bool   `json:"goOk"`
	Marshal string `json:"marshal,omitempty"`
	Bound   bool   `json:"bound"`
}

type protoCtlQuoteCase struct {
	Hex    string `json:"hex"`
	Quoted string `json:"quoted"`
}

type protoCtlBoundCase struct {
	Hex      string         `json:"hex"`
	Deleting bool           `json:"deleting"`
	IsBound  bool           `json:"isBound"`
	Result   map[string]any `json:"result,omitempty"`
}

type protoCtlHolderCase struct {
	Hex      string         `json:"hex"`
	Goat2    bool           `json:"goat2"`
	Deleting bool           `json:"deleting"`
	Refusal  string         `json:"refusal,omitempty"`
	Op       map[string]any `json:"op,omitempty"`
}

type protoCtlTrafficCase struct {
	Hex    string                `json:"hex"`
	Error  string                `json:"error,omitempty"`
	Report *daemon.TrafficReport `json:"report,omitempty"`
}

type protoCtlFollowUpCase struct {
	Hex *string `json:"hex"`
	Op  string  `json:"op"`
}

type protoCtlReplyCase struct {
	Name string `json:"name"`
	Line string `json:"line"`
}

type protoControlCorpus struct {
	JSON      []protoControlJSONCase  `json:"json"`
	Errors    []protoControlErrorCase `json:"errors"`
	Requests  []protoCtlRequestCase   `json:"requests"`
	UnknownOp []protoControlErrorCase `json:"unknownOp"`
	Quote     []protoCtlQuoteCase     `json:"quote"`
	Print     []rune                  `json:"print"`
	Ops       []string                `json:"ops"`
	Bound     []protoCtlBoundCase     `json:"bound"`
	Holder    []protoCtlHolderCase    `json:"holder"`
	Traffic   []protoCtlTrafficCase   `json:"traffic"`
	FollowUp  []protoCtlFollowUpCase  `json:"followUp"`
	Replies   []protoCtlReplyCase     `json:"replies"`
}

// protoCtlNow is the fixed clock of the bound-invite expiry cases: Unix ms 1700000000000 plus 123456 ns.
var protoCtlNow = time.UnixMilli(1_700_000_000_000).Add(123456 * time.Nanosecond)

// Copies of unexported daemon declarations (checked by TestProtoControlCopies).

var protoCtlErrBadRequest = errors.New("bad request")

const protoCtlMaxBoundExpiry = 24 * time.Hour

var protoCtlStrictB64 = base64.RawURLEncoding.Strict()

var protoCtlJsonInteger = regexp.MustCompile(`^(0|[1-9][0-9]{0,15})$`)

const protoCtlMaxSafeInteger = 1<<53 - 1

// protoCtlEntitlement stands for the relay entitlement JWT a redeem returns; no control reply may carry it.
const protoCtlEntitlement = "entitlement-jwt-secret"

type protoCtlBoundInviteRequest struct {
	Op      string        `json:"op"`
	TTLMs   int64         `json:"ttlMs,omitempty"`
	Wait    bool          `json:"wait,omitempty"`
	Subject *mesh.Subject `json:"subject"`
	MintID  string        `json:"mintId,omitempty"`
	// ExpiresAt is an absolute expiry in Unix milliseconds; it comes with MintID and replaces TTLMs.
	ExpiresAt int64 `json:"expiresAt,omitempty"`
}

type protoCtlInviteRef struct {
	Op       string `json:"op"`
	InviteID string `json:"inviteId,omitempty"`
	MintID   string `json:"mintId,omitempty"`
}

func protoCtlBoundOp(line []byte) bool {
	var head struct {
		Op        string          `json:"op"`
		Subject   json.RawMessage `json:"subject"`
		MintID    json.RawMessage `json:"mintId"`
		ExpiresAt json.RawMessage `json:"expiresAt"`
	}
	if json.Unmarshal(line, &head) != nil {
		return false
	}
	switch head.Op {
	case "invite.cancel", "invite.status", "invite.ack":
		return true
	case "invite":
		// Any subject member at all, null or a string included, asks for a bound invite and is refused there if malformed.
		return len(head.MintID) > 0 || len(head.ExpiresAt) > 0 || len(head.Subject) > 0
	}
	return false
}

func protoCtlBoundExpiry(req protoCtlBoundInviteRequest, has map[string]bool, now time.Time) (time.Time, error) {
	if has["mintId"] != has["expiresAt"] {
		return time.Time{}, errors.New("mintId and expiresAt go together")
	}
	if has["expiresAt"] {
		if has["ttlMs"] {
			return time.Time{}, errors.New("expiresAt replaces ttlMs; send one of them")
		}
		if req.ExpiresAt <= 0 || !mesh.ValidMintID(req.MintID) {
			return time.Time{}, protoCtlErrBadRequest
		}
		t := time.UnixMilli(req.ExpiresAt)
		if t.After(now.Add(protoCtlMaxBoundExpiry)) {
			return time.Time{}, errors.New("expiresAt is more than 24 hours ahead")
		}
		return t, nil
	}
	ttl := time.Duration(req.TTLMs) * time.Millisecond
	if ttl <= 0 {
		ttl = 10 * time.Minute
	}
	return now.Add(ttl), nil
}

func protoCtlPresentMembers(line []byte) (map[string]bool, error) {
	var members map[string]json.RawMessage
	if err := json.Unmarshal(line, &members); err != nil {
		return nil, protoCtlErrBadRequest
	}
	has := map[string]bool{}
	for k, v := range members {
		if string(v) == "null" {
			return nil, protoCtlErrBadRequest
		}
		has[k] = true
	}
	return has, nil
}

func protoCtlValidRef(ref protoCtlInviteRef, has map[string]bool) bool {
	if has["inviteId"] == has["mintId"] {
		return false
	}
	if has["mintId"] {
		return mesh.ValidMintID(ref.MintID)
	}
	b, err := ident.B64.DecodeString(ref.InviteID)
	return err == nil && len(b) == 12 && ident.B64.EncodeToString(b) == ref.InviteID
}

func protoCtlPositiveInteger(raw json.RawMessage) (int64, bool) {
	if raw == nil || !protoCtlJsonInteger.Match(raw) {
		return 0, false
	}
	n, err := strconv.ParseInt(string(raw), 10, 64)
	if err != nil || n < 1 || n > protoCtlMaxSafeInteger {
		return 0, false
	}
	return n, true
}

type protoCtlOpClients struct {
	Op      string            `json:"op"`
	Gen     json.RawMessage   `json:"gen"`
	Clients []json.RawMessage `json:"clients"`
}

type protoCtlOpClient struct {
	ID       string `json:"id"`
	NoisePub string `json:"noisePub"`
	SignPub  string `json:"signPub,omitempty"`
}

func protoCtlDecodeOpClient(b []byte) (protoCtlOpClient, error) {
	var c protoCtlOpClient
	if err := strictjson.Unmarshal(b, &c); err != nil {
		return protoCtlOpClient{}, err
	}
	keys, err := strictjson.Keys(b)
	if err != nil {
		return protoCtlOpClient{}, err
	}
	var hasID, hasNoise bool
	for _, k := range keys {
		switch k {
		case "id":
			hasID = true
		case "noisePub":
			hasNoise = true
		}
	}
	if !hasID || !hasNoise {
		return protoCtlOpClient{}, errors.New("a client must include id and noisePub")
	}
	return c, nil
}

type protoCtlOpVouch struct {
	Op  string          `json:"op"`
	Gen json.RawMessage `json:"gen"`
}

type protoCtlOpInvite struct {
	Op        string          `json:"op"`
	ID        string          `json:"id"`
	PSK       string          `json:"psk"`
	ExpiresAt json.RawMessage `json:"expiresAt"`
}

type protoCtlOpCancel struct {
	Op string `json:"op"`
	ID string `json:"id"`
}

func protoCtlExact(b []byte, v any) error {
	if err := strictjson.Unmarshal(b, v); err != nil {
		return err
	}
	keys, err := strictjson.Keys(b)
	if err != nil {
		return err
	}
	if len(keys) != len(strictjson.Names(v)) {
		return errors.New("a member is missing")
	}
	return nil
}

func protoCtlOpRefusal(op string, extra map[string]any, reason string) []byte {
	m := map[string]any{"t": "refused", "op": op, "reason": reason}
	for k, v := range extra {
		m[k] = v
	}
	return protoCtlJsonLine(m)
}

func protoCtlJsonLine(v any) []byte {
	b, _ := json.Marshal(v)
	return append(b, '\n')
}

func protoCtlEveryMemberSet(line []byte) bool {
	var m map[string]json.RawMessage
	if json.Unmarshal(line, &m) != nil || len(m) != len(strictjson.Names(&protoCtlTrafficReport{})) {
		return false
	}
	for _, v := range m {
		if string(v) == "null" {
			return false
		}
	}
	return true
}

func protoCtlValidID(s string) bool {
	if len(s) != 26 {
		return false
	}
	for _, c := range s {
		if !(c >= 'a' && c <= 'z' || c >= '2' && c <= '7') {
			return false
		}
	}
	return true
}

func protoCtlDecodeKey32(s string) ([]byte, bool) {
	if len(s) != 43 {
		return nil, false
	}
	b, err := protoCtlStrictB64.DecodeString(s)
	if err != nil || len(b) != 32 {
		return nil, false
	}
	return b, true
}

func protoCtlValidInviteID(s string) bool {
	if len(s) != 16 {
		return false
	}
	b, err := protoCtlStrictB64.DecodeString(s)
	return err == nil && len(b) == 12
}

// protoCtlTrafficReport names daemon.TrafficReport as the daemon's own code does (everyMemberSet).
type protoCtlTrafficReport = daemon.TrafficReport

// protoCtlControlBound is controlBound up to the first state it reads (pen/internal/daemon/boundinvite.go:99-160).
func protoCtlControlBound(line []byte, deleting bool) map[string]any {
	var head struct {
		Op string `json:"op"`
	}
	json.Unmarshal(line, &head)
	has, err := protoCtlPresentMembers(line)
	if err != nil {
		return map[string]any{"error": err.Error()}
	}
	if head.Op != "invite" {
		var ref protoCtlInviteRef
		if strictjson.Unmarshal(line, &ref) != nil || !protoCtlValidRef(ref, has) {
			return map[string]any{"error": protoCtlErrBadRequest.Error()}
		}
		return map[string]any{"kind": "ref", "op": head.Op, "ref": map[string]any{"op": ref.Op, "inviteId": ref.InviteID, "mintId": ref.MintID}}
	}
	if deleting {
		return map[string]any{"error": "account deletion is in progress"}
	}
	var req protoCtlBoundInviteRequest
	if err := strictjson.Unmarshal(line, &req); err != nil || req.Subject == nil {
		return map[string]any{"error": protoCtlErrBadRequest.Error()}
	}
	names := []string{}
	for k := range has {
		names = append(names, k)
	}
	slices.Sort(names)
	out := map[string]any{"kind": "invite", "has": names, "request": map[string]any{"op": req.Op, "ttlMs": req.TTLMs, "wait": req.Wait,
		"subject": map[string]any{"signPub": req.Subject.SignPub, "noisePub": req.Subject.NoisePub, "name": req.Subject.Name},
		"mintId":  req.MintID, "expiresAt": req.ExpiresAt}}
	at, err := protoCtlBoundExpiry(req, has, protoCtlNow)
	switch {
	case err != nil:
		out["expiry"] = map[string]any{"error": err.Error()}
	case has["expiresAt"]:
		out["expiry"] = map[string]any{"at": at.UnixMilli()}
	default:
		out["expiry"] = map[string]any{"afterNs": int64(at.Sub(protoCtlNow))}
	}
	return out
}

// protoCtlHandleOp is handleOp and the op functions up to the first registration state they read
// (pen/internal/daemon/clientops.go:226-262, 280-292, 305-345, 459-479, 505-511).
func protoCtlHandleOp(b []byte, goat2, deleting bool) ([]byte, map[string]any) {
	_, err := strictjson.Keys(b)
	var top map[string]json.RawMessage
	if err == nil {
		err = json.Unmarshal(b, &top)
	}
	if err != nil {
		return protoCtlOpRefusal("", nil, "not one JSON object with distinct members"), nil
	}
	var op string
	if json.Unmarshal(top["op"], &op) != nil || (op != "service.clients" && op != "service.invite" && op != "service.invite.cancel" && op != "service.clients.vouch") {
		return protoCtlOpRefusal("", nil, "unknown op"), nil
	}
	extra := map[string]any{}
	switch op {
	case "service.clients", "service.clients.vouch":
		if g, ok := protoCtlPositiveInteger(top["gen"]); ok {
			extra["gen"] = g
		}
	default:
		var id string
		if json.Unmarshal(top["id"], &id) == nil && protoCtlValidInviteID(id) {
			extra["id"] = id
		}
	}
	refuse := func(reason string) ([]byte, map[string]any) { return protoCtlOpRefusal(op, extra, reason), nil }
	if !goat2 {
		return refuse("only the goat2 registration holds clients and invites")
	}
	parsed := map[string]any{"op": op}
	for k, v := range extra {
		parsed["extra_"+k] = v
	}
	switch op {
	case "service.clients.vouch":
		var o protoCtlOpVouch
		if err := protoCtlExact(b, &o); err != nil {
			return refuse("the op's members are not exactly op and gen")
		}
		gen, ok := protoCtlPositiveInteger(o.Gen)
		if !ok {
			return refuse("gen is not an integer from 1 to 2^53-1")
		}
		parsed["gen"] = gen
	case "service.clients":
		var o protoCtlOpClients
		if err := protoCtlExact(b, &o); err != nil || o.Clients == nil {
			return refuse("the op's members are not exactly op, gen and clients")
		}
		gen, ok := protoCtlPositiveInteger(o.Gen)
		if !ok {
			return refuse("gen is not an integer from 1 to 2^53-1")
		}
		if deleting && len(o.Clients) > 0 {
			return refuse("account deletion is in progress")
		}
		if len(o.Clients) > 8 {
			return refuse("a list holds at most 8 clients")
		}
		list := map[string]bool{}
		ids := map[string]bool{}
		signPubs := map[string]bool{}
		clients := []map[string]any{}
		for _, raw := range o.Clients {
			c, err := protoCtlDecodeOpClient(raw)
			if err != nil {
				return refuse("a client must have id, noisePub, and optional signPub")
			}
			if !protoCtlValidID(c.ID) || ids[c.ID] {
				return refuse("a client id is not 26 base32 characters, or repeats")
			}
			if _, ok := protoCtlDecodeKey32(c.NoisePub); !ok {
				return refuse("a client key is not canonical base64url")
			}
			if list[c.NoisePub] {
				return refuse("a client key repeats")
			}
			if c.SignPub != "" {
				if _, ok := protoCtlDecodeKey32(c.SignPub); !ok {
					return refuse("a client signPub is not canonical base64url")
				}
				if signPubs[c.SignPub] {
					return refuse("a client signPub repeats")
				}
				signPubs[c.SignPub] = true
			}
			ids[c.ID] = true
			list[c.NoisePub] = true
			clients = append(clients, map[string]any{"id": c.ID, "noisePub": c.NoisePub, "signPub": c.SignPub})
		}
		parsed["gen"] = gen
		parsed["clients"] = clients
	case "service.invite":
		if deleting {
			return refuse("account deletion is in progress")
		}
		var o protoCtlOpInvite
		if err := protoCtlExact(b, &o); err != nil {
			return refuse("the op's members are not exactly op, id, psk and expiresAt")
		}
		if !protoCtlValidInviteID(o.ID) {
			return refuse("the invite id is not 16 base64url characters")
		}
		psk, ok := protoCtlDecodeKey32(o.PSK)
		if !ok {
			return refuse("the psk is not canonical base64url of 32 bytes")
		}
		at, ok := protoCtlPositiveInteger(o.ExpiresAt)
		if !ok {
			return refuse("expiresAt is not an integer of milliseconds")
		}
		parsed["id"], parsed["psk"], parsed["expiresAt"] = o.ID, hex.EncodeToString(psk), at
	default:
		var o protoCtlOpCancel
		if err := protoCtlExact(b, &o); err != nil || !protoCtlValidInviteID(o.ID) {
			return refuse("the op's members are not exactly op and a 16-character id")
		}
		parsed["id"] = o.ID
	}
	return nil, parsed
}

// protoCtlReportTraffic is reportTraffic up to the view (pen/internal/daemon/traffic.go:61-71).
func protoCtlReportTraffic(line []byte) (*daemon.TrafficReport, error) {
	var r daemon.TrafficReport
	if err := strictjson.Unmarshal(line, &r); err != nil || !protoCtlEveryMemberSet(line) {
		return nil, errors.New("bad traffic report")
	}
	if r.In > daemon.MaxTrafficCount || r.Out > daemon.MaxTrafficCount || len(r.Relay) > 512 || !ident.ValidNodeID(r.Node) {
		return nil, errors.New("bad traffic report")
	}
	return &r, nil
}

// protoCtlFollowUp is the joiner's follow-up reader of codeJoinWait (pen/internal/daemon/codejoin.go:638-651).
func protoCtlFollowUp(p []byte, readErr bool) string {
	if readErr {
		return "cancel"
	}
	var a struct {
		Op string `json:"op"`
	}
	if json.Unmarshal(p, &a) != nil {
		return "invalid"
	}
	return a.Op
}

// protoCtlKey is a canonical base64url 32-byte key of byte b.
func protoCtlKey(b byte) string { return ident.B64.EncodeToString(bytes.Repeat([]byte{b}, 32)) }

const (
	protoCtlNodeA    = "abcdefghijklmnopqrstuvwxyz"
	protoCtlNodeB    = "a234567abcdefghijklmnopqrs"
	protoCtlInviteID = "AAAAAAAAAAAAAAAA"
)

func protoCtlRequestLines() (lines [][]byte) {
	for _, s := range []string{
		"null", "[]", `"op"`, "5", "true", "{}", "{\"op\":\"status\"}\n", " {\"op\":\"status\"} ", "{\"op\":\"status\"}x", "{\"op\":\"status\"} {}",
		`{"op":null}`, `{"op":"a","op":"b"}`, `{"op":"a","op":null}`, `{"OP":"ls"}`, `{"oP":"ls"}`, `{"\u006fp":"ls"}`,
		`{"\u212aey":"k"}`, `{"\u017fubject":"x"}`, `{"addre\u017f\u017f":"a"}`, `{"op":"x","unknown":{"deep":[1,2,{"a":null}]}}`,
		"{\"op\":\"\xff\"}", "{\"op\":\"a\xc3\x28b\"}", `{"op":"\ud800"}`, `{"op":"a\u0000b"}`, `{"port":65536}`, `{"port":-1}`, `{"port":1e2}`, `{"port":1.0}`,
		`{"port":-0}`, `{"port":9223372036854775807}`, `{"port":9223372036854775808}`, `{"port":-9223372036854775809}`, `{"port":"80"}`,
		`{"approvedAtMs":-0}`, `{"approvedAtMs":0}`, `{"approvedAtMs":18446744073709551616}`, `{"approvedAtMs":1e3}`, `{"ttlMs":-9223372036854775808}`,
		`{"relays":["a","b"],"relays":[null]}`, `{"relays":["a","b"],"relays":[null,null,null]}`, `{"relays":["a"],"relays":[]}`,
		`{"relays":["a"],"relays":null}`, `{"relays":[1]}`, `{"relays":[[]]}`, `{"relays":[]}`, `{"relays":{}}`,
		// A later duplicate decodes into the backing array an earlier one left (decode.go array: SetLen, Grow).
		`{"relays":["a","b"],"relays":["c"],"relays":[null,null]}`, `{"relays":["a","b","c"],"relays":["x"],"relays":[null,null,null,null]}`,
		`{"relays":["a","b","c"],"relays":["x"],"relays":["y",null]}`, `{"relays":["a","b"],"relays":[],"relays":[null,null]}`,
		`{"relays":["a","b"],"relays":null,"relays":[null]}`, `{"relays":["a","b"],"RELAYS":["c"],"Relays":[null,null]}`,
		`{"relays":["a","b"],"relays":["c"],"relays":[null,1]}`, `{"relays":["a","b"],"relays":["c"],"relays":[null,null],"relays":["d",null,null]}`,
		`{"deleteAccount":{"pushDeviceIds":["a","b"],"pushDeviceIds":["c"],"pushDeviceIds":[null,null]}}`,
		`{"deleteAccount":{"pushDeviceIds":["a","b"]},"deleteAccount":{"pushDeviceIds":["c"]},"deleteAccount":{"pushDeviceIds":[null,null]}}`,
		`{"deleteAccount":{"pushDeviceIds":["a","b"]},"deleteAccount":{"pushDeviceIds":[]},"deleteAccount":{"pushDeviceIds":[null]}}`,
		`{"deleteAccount":{"pushDeviceIds":["a","b"]},"deleteAccount":null,"deleteAccount":{"pushDeviceIds":[null]}}`,
		`{"revokePhones":{"a":1},"revokePhones":{"b":2}}`, `{"revokePhones":{"a":1},"revokePhones":null,"revokePhones":{"c":3}}`,
		`{"revokePhones":{"a":1.5}}`, `{"revokePhones":{}}`, `{"revokePhones":{"z":null,"<":2}}`, `{"revokePhones":{"a":1,"a":2}}`,
		`{"account":{"sub":"a"},"account":{"loginUrl":"u"}}`, `{"account":null}`, `{"account":{}}`, `{"account":{"loginKey":null}}`,
		`{"account":{"loginKey":{"KID":"x"}}}`, `{"account":{"loginKey":{"kid":"a","kid":"b"}}}`, `{"account":{"loginKey":{"other":1,"kid":"a"}}}`,
		`{"account":{"loginKey":"x"}}`, `{"account":{"loginKey":{"kid":"a"},"loginKey":{"pub":"b"}}}`, `{"account":{"LoginKey":{"kid":"a"}}}`,
		`{"account":{"loginKey":{"\u212aid":"a"}}}`, `{"account":{"loginKey":{"kid":null}}}`, `{"account":{"loginKey":{"kid":1}}}`, `{"account":[]}`,
		`{"account":{"sub":null,"provider":"p"}}`, `{"account":{"loginKey":[]}}`, `{"account":{"loginKey":{}}}`, `{"account":{"loginKey":{"pub":"p","x":{"y":[]}}}}`,
		`{"deleteAccount":{"confirm":true},"deleteAccount":{"confirmPhrase":"x"}}`, `{"deleteAccount":{"pushDeviceIds":["a","b"]},"deleteAccount":{"pushDeviceIds":[null]}}`,
		`{"deleteAccount":null}`, `{"deleteAccount":{}}`, `{"deleteAccount":{"confirm":true},"deleteAccount":null,"deleteAccount":{}}`,
		`{"op":"status","continue":true}`, `{"op":"status","CONTINUE":true}`, `{"op":"status","continue":"yes"}`, `{"op":"status","continue":null}`,
		`{"op":"status","continue":true,"continue":false}`, `{"op":"status","continue":1}`, `{"op":"service.register","continue":true,"name":"goat2"}`,
		`{"name":"a\"b\\c\/d\b\f\n\r\t\u0001\u001f\u007f\u2028<>&"}`, `{"name":"\ud83d\ude00"}`, `{"name":"\udc00"}`, `{"name":"\ud800\ud800"}`,
		`{"name":"\ud800x"}`, `{"name":"\ud800\u0041"}`, `{"name":"\uDBFF\uDFFF"}`, "{\"name\":\"\xed\xa0\x80\"}",
		`{"op":}`, `{"op":"a",}`, `{op:"a"}`, `{"op":'a'}`, `{"op":"a"`, "", "   ", "{\"op\":\"\x01\"}", `{"op":tru}`, `{"op":-}`,
		`{"op":01}`, `{"port":1.}`, `{"port":.5}`, `{"port":1e}`, `{"op":"\u12"}`, `{"op":"\q"}`, `{"op":"x"}}`, `[1,2`,
		`{"op":"invite","subject":null}`, `{"op":"invite.status"}`, `{"OP":"INVITE","MINTID":"x"}`, `{"op":"invite","subject":"node"}`,
		`{"op":"invite","ttlMs":60000,"wait":true}`, `{"op":"invite","subject":5}`,
	} {
		lines = append(lines, []byte(s))
	}
	t := reflect.TypeOf(daemon.Request{})
	for i := 0; i < t.NumField(); i++ {
		f := t.Field(i)
		name, _, _ := strings.Cut(f.Tag.Get("json"), ",")
		good, bad := protoCtlValues(f.Type)
		for _, s := range []string{
			fmt.Sprintf(`{"op":"x","%s":%s}`, name, good),
			fmt.Sprintf(`{"op":"x","%s":%s}`, strings.ToUpper(name), good),
			fmt.Sprintf(`{"op":"x","%s":%s,"%s":null}`, name, good, name),
			fmt.Sprintf(`{"op":"x","%s":%s}`, name, bad),
		} {
			lines = append(lines, []byte(s))
		}
	}
	return lines
}

// protoCtlValues is a valid and a wrongly typed JSON value for a Request field type.
func protoCtlValues(t reflect.Type) (string, string) {
	switch t.Kind() {
	case reflect.String:
		return `"v\u003c&\u00e9<>\u2028"`, "5"
	case reflect.Bool:
		return "true", `"true"`
	case reflect.Int, reflect.Int64:
		return "-42", "1.5"
	case reflect.Uint64:
		return "18446744073709551615", "-1"
	case reflect.Slice:
		return `["a",null,"c"]`, `"x"`
	case reflect.Map:
		return `{"k":1,"j":null,"k":-2}`, "[1]"
	case reflect.Pointer:
		if t.Elem().Name() == "Account" {
			return `{"loginUrl":"https://l","loginKey":{"kid":"k1","pub":"p1"},"sub":"s","accountId":"a","provider":"google"}`, `"x"`
		}
		return `{"accountId":"a","disconnectRelay":true,"pushDeviceIds":["d1"],"confirm":true,"confirmPhrase":"DELETE"}`, "[]"
	}
	panic("protoCtlValues: unexpected field type " + t.String())
}

func protoCtlUnknownOps() []string {
	ops := []string{"", "x", "status ", "Status", `a"b`, `a\b`, "\x7f", "\u00e9", "\ud55c\uae00", "\U0001f600", "\u00ad", "\u200b", "\u2028",
		"\ufeff", "\ue000", "\U0010ffff", "\u0378", "\u0301", "a\u0301", "\ufffd", "\U0001f600x\n", " ", "\u00a0", "\u3000", "\U000e0001", "<script>&",
		"account.delete ", "\u0085", "\u061c", "\U0001d173", "\u2066", "\U000f0000"}
	for c := 0; c < 0x20; c++ {
		ops = append(ops, "op"+string(rune(c)))
	}
	return ops
}

func protoCtlQuoteInputs() [][]byte {
	in := [][]byte{[]byte("\xff"), []byte("a\xffb"), []byte("\xc3"), []byte("\xc3\x28"), []byte("\xed\xa0\x80"), []byte("\xf4\x90\x80\x80"),
		[]byte("\xe2\x82"), []byte("\xc0\xaf"), []byte("\xef\xbf\xbd"), []byte("ok"), []byte("\x00\x07\x08\x0c\x0a\x0d\x09\x0b\x1b\x7f"), []byte("\"\\'"),
		[]byte("\xf0\x9f\x98"), []byte("\xf0\x9f\x98\x80\xff")}
	for _, r := range []rune{0x80, 0x9f, 0xa0, 0xad, 0x34f, 0x61c, 0x1680, 0x2000, 0x2066, 0xd7ff, 0xe000, 0xfff9, 0x1d173, 0xe0100, 0xf0000, 0x10fffd} {
		in = append(in, []byte(string(r)))
	}
	return in
}

func protoCtlPrintRanges() []rune {
	var out []rune
	start := rune(-1)
	for r := rune(0); r <= unicode.MaxRune+1; r++ {
		p := r <= unicode.MaxRune && strconv.IsPrint(r)
		if p && start < 0 {
			start = r
		}
		if !p && start >= 0 {
			out = append(out, start, r-1)
			start = -1
		}
	}
	return out
}

// protoCtlGoOps lists the op names of the switches on Op in handleControl, do (control.go) and boundOp (boundinvite.go).
func protoCtlGoOps(t *testing.T) []string {
	fset := token.NewFileSet()
	var ops []string
	for _, name := range []string{"control.go", "boundinvite.go"} {
		f, err := parser.ParseFile(fset, filepath.Join("..", "..", "internal", "daemon", name), nil, 0)
		if err != nil {
			t.Fatal(err)
		}
		for _, d := range f.Decls {
			fd, ok := d.(*ast.FuncDecl)
			if !ok || !slices.Contains([]string{"handleControl", "do", "boundOp"}, fd.Name.Name) {
				continue
			}
			ast.Inspect(fd, func(n ast.Node) bool {
				sw, ok := n.(*ast.SwitchStmt)
				if !ok {
					return true
				}
				if sel, ok := sw.Tag.(*ast.SelectorExpr); !ok || sel.Sel.Name != "Op" {
					return true
				}
				for _, s := range sw.Body.List {
					for _, e := range s.(*ast.CaseClause).List {
						if lit, ok := e.(*ast.BasicLit); ok && lit.Kind == token.STRING {
							op, _ := strconv.Unquote(lit.Value)
							if !slices.Contains(ops, op) {
								ops = append(ops, op)
							}
						}
					}
				}
				return true
			})
		}
	}
	slices.Sort(ops)
	return ops
}

func protoCtlBoundLines() (cases []protoCtlBoundCase) {
	sub := fmt.Sprintf(`{"signPub":"%s","noisePub":"%s","name":"host-1"}`, protoCtlKey(1), protoCtlKey(2))
	nowMs := protoCtlNow.UnixMilli()
	add := func(deleting bool, s string) {
		cases = append(cases, protoCtlBoundCase{Hex: hex.EncodeToString([]byte(s)), Deleting: deleting})
	}
	for _, s := range []string{
		`{"op":"invite","subject":%[1]s}`, `{"op":"invite","subject":%[1]s,"ttlMs":60000}`, `{"op":"invite","subject":%[1]s,"ttlMs":-5}`,
		`{"op":"invite","subject":%[1]s,"ttlMs":9223372036854775807}`, `{"op":"invite","subject":%[1]s,"ttlMs":0}`, `{"op":"invite","subject":%[1]s,"wait":true}`,
		`{"op":"invite","subject":%[1]s,"mintId":"m-1","expiresAt":%[2]d}`, `{"op":"invite","subject":%[1]s,"mintId":"m-1","expiresAt":%[3]d}`,
		`{"op":"invite","subject":%[1]s,"mintId":"m-1","expiresAt":%[4]d}`, `{"op":"invite","subject":%[1]s,"mintId":"m-1","expiresAt":0}`,
		`{"op":"invite","subject":%[1]s,"mintId":"m-1","expiresAt":-1}`, `{"op":"invite","subject":%[1]s,"mintId":"\u00e9","expiresAt":%[2]d}`,
		`{"op":"invite","subject":%[1]s,"mintId":"m-1"}`, `{"op":"invite","subject":%[1]s,"expiresAt":%[2]d}`,
		`{"op":"invite","subject":%[1]s,"mintId":"m-1","expiresAt":%[2]d,"ttlMs":5}`, `{"op":"invite","subject":%[1]s,"mintId":"","expiresAt":%[2]d}`,
		`{"op":"invite","subject":null}`, `{"op":"invite","subject":"x"}`, `{"op":"invite","subject":{"signPub":"a","noisePub":"b","name":"c","x":1}}`,
		`{"op":"invite","subject":{"SignPub":"a"}}`, `{"op":"invite","subject":{"name":"a","name":"b"}}`, `{"op":"invite","subject":{"name":null}}`,
		`{"op":"invite","subject":{"name":5}}`, `{"op":"invite","subject":[]}`, `{"op":"invite","mintId":"m-1","expiresAt":%[2]d}`, `{"op":"invite","Subject":%[1]s}`,
		`{"op":"invite","subject":%[1]s,"extra":1}`, `{"op":"invite","subject":%[1]s,"subject":%[1]s}`, `{"op":"invite","mintId":null}`,
		`{"op":"invite","subject":%[1]s,"wait":"yes"}`, `{"op":"invite","subject":%[1]s,"ttlMs":1.5}`, `{"OP":"invite","subject":%[1]s}`,
		`{"op":"invite.cancel","inviteId":"%[5]s"}`, `{"op":"invite.cancel","mintId":"m-1"}`, `{"op":"invite.cancel","inviteId":"%[5]s","mintId":"m-1"}`,
		`{"op":"invite.cancel"}`, `{"op":"invite.cancel","inviteId":"AAAAAAAAAAAAAAA"}`, `{"op":"invite.cancel","inviteId":"AAAAAAAAAAAAAAA+"}`,
		`{"op":"invite.status","mintId":"m-1"}`, `{"op":"invite.ack","inviteId":"%[5]s"}`, `{"op":"invite.cancel","inviteId":null}`,
		`{"op":"invite.cancel","inviteId":"%[5]s","x":1}`, `{"OP":"invite.cancel","inviteId":"%[5]s"}`, `{"op":"invite.cancel","inviteId":5}`,
		`{"op":"invite.status","mintId":""}`, `{"op":"invite.ack","inviteId":"%[5]s","inviteId":"%[5]s"}`, `{"op":"invite.status","inviteId":""}`,
		`{"op":"invite"}`, `{"op":"invite","ttlMs":5}`, `{"op":"status","subject":"x"}`, `[]`, `null`, `{"op":5,"subject":1}`, `not json`,
		`{"op":"invite","SUBJECT":1}`, `{"op":"invite","mint\u0130d":1}`, `{"op":"INVITE.ACK","inviteId":"%[5]s"}`,
		`{"op":"invite","subject":%[1]s,"mintId":"m:1.2_3-x","expiresAt":%[2]d,"wait":true}`, `{"op":"invite.ack","mintId":"%[6]s"}`,
	} {
		if strings.Contains(s, "%") {
			s = fmt.Sprintf(s, sub, nowMs+1000, nowMs+24*3600*1000, nowMs+24*3600*1000+1, protoCtlInviteID, strings.Repeat("m", 65))
		}
		add(false, s)
	}
	add(true, fmt.Sprintf(`{"op":"invite","subject":%s}`, sub))
	add(true, fmt.Sprintf(`{"op":"invite.cancel","inviteId":"%s"}`, protoCtlInviteID))
	add(true, `{"op":"invite","subject":null}`)
	return cases
}

func protoCtlHolderLines() (cases []protoCtlHolderCase) {
	k1, k2, k3, k4 := protoCtlKey(1), protoCtlKey(2), protoCtlKey(3), protoCtlKey(4)
	c1 := fmt.Sprintf(`{"id":"%s","noisePub":"%s"}`, protoCtlNodeA, k1)
	c2 := fmt.Sprintf(`{"id":"%s","noisePub":"%s","signPub":"%s"}`, protoCtlNodeB, k2, k3)
	nine := strings.Repeat(c1+",", 8) + c1
	clients := func(list string) string { return fmt.Sprintf(`{"op":"service.clients","gen":3,"clients":[%s]}`, list) }
	invite := func(members string) string { return `{"op":"service.invite",` + members + "}" }
	lines := []string{
		"not json", "[]", "null", `{"op":"service.clients","op":"x"}`, `{}`, `{"op":null}`, `{"op":5}`, `{"op":"service.other"}`, `{"OP":"service.clients"}`,
		`{"op":"service.clients","gen":1,"clients":[]}`, fmt.Sprintf(`{"op":"service.clients","gen":2,"clients":[%s,%s]}`, c1, c2),
		`{"op":"service.clients","gen":0,"clients":[]}`, `{"op":"service.clients","gen":"1","clients":[]}`, `{"op":"service.clients","gen":1.0,"clients":[]}`,
		`{"op":"service.clients","gen":9007199254740991,"clients":[]}`, `{"op":"service.clients","gen":9007199254740992,"clients":[]}`,
		`{"op":"service.clients","gen":1e3,"clients":[]}`, `{"op":"service.clients","gen":-1,"clients":[]}`, `{"op":"service.clients","gen":null,"clients":[]}`,
		`{"op":"service.clients","gen":1,"clients":null}`, `{"op":"service.clients","gen":1}`, `{"op":"service.clients","gen":1,"clients":[],"x":1}`,
		`{"op":"service.clients","gen":12345678901234567,"clients":[]}`, `{"op":"service.clients","gen":1,"clients":{}}`,
		clients(nine), clients(fmt.Sprintf(`{"id":"%s"}`, protoCtlNodeA)), clients("null"), clients("5"),
		clients(fmt.Sprintf(`{"id":"%s","noisePub":"%s","x":1}`, protoCtlNodeA, k1)),
		clients(fmt.Sprintf(`{"id":"ABC","noisePub":"%s"}`, k1)),
		clients(fmt.Sprintf(`%s,{"id":"%s","noisePub":"%s"}`, c1, protoCtlNodeA, k2)),
		clients(fmt.Sprintf(`%s,{"id":"%s","noisePub":"%s"}`, c1, protoCtlNodeB, k1)),
		clients(fmt.Sprintf(`{"id":"%s","noisePub":"%s="}`, protoCtlNodeA, k1)),
		clients(fmt.Sprintf(`{"id":"%s","noisePub":"%s","signPub":"x"}`, protoCtlNodeA, k1)),
		clients(fmt.Sprintf(`%s,{"id":"%s","noisePub":"%s","signPub":"%s"}`, c2, protoCtlNodeA, k4, k3)),
		clients(fmt.Sprintf(`{"id":"%s","noisePub":"%s","signPub":""}`, protoCtlNodeA, k1)),
		clients(fmt.Sprintf(`{"id":null,"noisePub":"%s"}`, k1)),
		clients(fmt.Sprintf(`{"id":"%s","noisePub":"%s","id":"%s"}`, protoCtlNodeA, k1, protoCtlNodeA)),
		clients(fmt.Sprintf(`{"id":"%s","noisePub":5}`, protoCtlNodeA)),
		clients(fmt.Sprintf(`{"ID":"%s","noisePub":"%s"}`, protoCtlNodeA, k1)),
		`{"op":"service.clients.vouch","gen":4}`, `{"op":"service.clients.vouch","gen":0}`, `{"op":"service.clients.vouch","gen":4,"x":1}`,
		`{"op":"service.clients.vouch"}`, `{"op":"service.clients.vouch","gen":"4"}`, `{"op":"service.clients.vouch","gen":4,"gen":5}`,
		invite(fmt.Sprintf(`"id":"%s","psk":"%s","expiresAt":1700000000000`, protoCtlInviteID, k1)),
		invite(fmt.Sprintf(`"id":"AAAA","psk":"%s","expiresAt":1700000000000`, k1)),
		invite(fmt.Sprintf(`"id":"%s","psk":"short","expiresAt":1700000000000`, protoCtlInviteID)),
		invite(fmt.Sprintf(`"id":"%s","psk":"%s","expiresAt":"x"`, protoCtlInviteID, k1)),
		invite(fmt.Sprintf(`"id":"%s","psk":"%s","expiresAt":0`, protoCtlInviteID, k1)),
		invite(fmt.Sprintf(`"id":"%s","expiresAt":1`, protoCtlInviteID)),
		invite(fmt.Sprintf(`"id":"%s","psk":"%s","expiresAt":1,"x":2`, protoCtlInviteID, k1)),
		invite(fmt.Sprintf(`"id":"%sA","psk":"%s","expiresAt":1`, protoCtlInviteID, k1)),
		invite(fmt.Sprintf(`"id":5,"psk":"%s","expiresAt":1`, k1)),
		fmt.Sprintf(`{"op":"service.invite.cancel","id":"%s"}`, protoCtlInviteID),
		`{"op":"service.invite.cancel","id":"bad"}`, `{"op":"service.invite.cancel","id":null}`, `{"op":"service.invite.cancel"}`,
		fmt.Sprintf(`{"op":"service.invite.cancel","id":"%s","x":1}`, protoCtlInviteID),
		fmt.Sprintf(`{"op":"service.invite.cancel","id":"%s"}`+"\n", protoCtlInviteID),
	}
	for _, s := range lines {
		cases = append(cases, protoCtlHolderCase{Hex: hex.EncodeToString([]byte(s)), Goat2: true})
	}
	// Each op kind on another service's registration and during an account deletion.
	for _, i := range []int{9, 10, 41, 47, 56} {
		cases = append(cases, protoCtlHolderCase{Hex: hex.EncodeToString([]byte(lines[i])), Goat2: false})
		cases = append(cases, protoCtlHolderCase{Hex: hex.EncodeToString([]byte(lines[i])), Goat2: true, Deleting: true})
	}
	// Nesting as deep as a 4096-byte op line allows, in each member the decoders read back.
	for _, s := range []string{
		protoCtlDeep(`{"op":"service.clients","gen":1,"clients":[`, `]}`),
		protoCtlDeep(`{"op":"service.clients","gen":`, `,"clients":[]}`),
		protoCtlDeep(`{"op":"service.clients.vouch","gen":`, `}`),
		protoCtlDeep(fmt.Sprintf(`{"op":"service.invite","id":"%s","psk":"%s","expiresAt":`, protoCtlInviteID, k1), `}`),
		protoCtlDeep(`{"op":"service.invite.cancel","id":`, `}`),
		protoCtlDeep(`{"op":"service.clients.vouch","gen":4,"x":`, `}`),
	} {
		cases = append(cases, protoCtlHolderCase{Hex: hex.EncodeToString([]byte(s)), Goat2: true})
	}
	return cases
}

// protoCtlDeep is prefix, arrays nested as deep as fits, and suffix, 4096 bytes with the LF (opLineCap).
func protoCtlDeep(prefix, suffix string) string {
	room := 4096 - 1 - len(prefix) - len(suffix)
	n := room / 2
	return prefix + strings.Repeat("[", n) + strings.Repeat("]", n) + strings.Repeat(" ", room-2*n) + suffix + "\n"
}

func protoCtlTrafficLines() []string {
	report := func(node, relay, counts string) string {
		return fmt.Sprintf(`{"op":"traffic.report","node":"%s","relay":"%s",%s}`, node, relay, counts)
	}
	a := protoCtlNodeA
	return []string{
		report(a, "wss://r", `"in":1,"out":2`), report(a, "wss://r", `"in":1`), report(a, "wss://r", `"in":1,"out":null`),
		report(a, "wss://r", `"in":1,"out":2,"out":3`), report(a, "wss://r", `"in":1,"out":2,"x":0`), report(a, "wss://r", `"In":1,"out":2`),
		report(a, "wss://r", `"in":9007199254740991,"out":0`), report(a, "wss://r", `"in":9007199254740992,"out":0`),
		report(a, "wss://r", `"in":-1,"out":0`), report(a, "wss://r", `"in":1.0,"out":0`), report(a, "wss://r", `"in":"1","out":0`),
		report(a, "wss://r", `"in":18446744073709551616,"out":0`), report(a, strings.Repeat("r", 512), `"in":0,"out":0`),
		report(a, strings.Repeat("r", 513), `"in":0,"out":0`), report(a, strings.Repeat("\xff", 170), `"in":0,"out":0`),
		report(a, strings.Repeat("\xff", 171), `"in":0,"out":0`), report("ABC", "", `"in":0,"out":0`),
		`{"op":"x","node":"a234567abcdefghijklmnopqrs","relay":"","in":0,"out":0}`, `{"op":null,"node":"a234567abcdefghijklmnopqrs","relay":"","in":0,"out":0}`,
		"[]", "null", "{}", `{"op":"traffic.report"} {}`, report(protoCtlNodeB, "", `"in":0,"out":0`) + "\n",
		report(protoCtlNodeB, "wss://r<&>", `"in":5,"out":6`), report(a, `\u0072`, `"in":5,"out":6`),
	}
}

func protoCtlMembers() (mesh.Member, mesh.Member) {
	m1 := mesh.Member{NodeID: protoCtlNodeA, SignPub: protoCtlKey(1), NoisePub: protoCtlKey(2), Name: "host-1", AdmittedBy: protoCtlKey(3),
		HostKeys: []string{"ssh-ed25519 AAAA"}, User: "jun", Addrs: []string{"1.2.3.4:5"}, AddrsN: 3, Since: 1700000000000, Via: "google", Email: "a@b.c"}
	m2 := mesh.Member{NodeID: protoCtlNodeB, SignPub: protoCtlKey(3), NoisePub: protoCtlKey(4), Name: "host<2>", Since: 5}
	return m1, m2
}

// protoCtlCodeJoinRequest has the JSON fields of codeJoinRequest (pen/internal/daemon/codejoin.go:40-46).
type protoCtlCodeJoinRequest struct {
	ID          string `json:"id"`
	Name        string `json:"name"`
	Code        string `json:"code"`
	Fingerprint string `json:"fingerprint"`
	ExpiresAt   int64  `json:"expiresAt"`
	Confirmed   bool   `json:"confirmed"`
}

func protoCtlReplies(t *testing.T) (out []protoCtlReplyCase) {
	add := func(name string, v any) {
		var b bytes.Buffer
		if err := json.NewEncoder(&b).Encode(v); err != nil {
			t.Fatal(err)
		}
		out = append(out, protoCtlReplyCase{name, b.String()})
	}
	m1, m2 := protoCtlMembers()
	yes := true
	add("status_full", daemon.Status{NodeID: protoCtlNodeA, Fingerprint: "fp", Name: "a<b", Relay: "wss://r",
		Relays: []daemon.RelayState{{URL: "wss://r", Uplink: "up", RTTMs: 3, RTTAt: 4, Source: "config"}, {URL: "wss://s", Uplink: "down"}},
		Uplink: "up", MeshID: "mesh", Members: 2, PID: 99, Direct: "off", DirectError: "e", DirectErrorCode: "c", DirectMode: "off", LANAdvice: "lan",
		Version: "1.2.3", Features: daemon.Features, Owner: &daemon.OwnerStatus{OwnerName: "o", AccountID: "acc", UpdatedAt: 7},
		Sessions: []daemon.SessionMeter{{AccountID: "a", PeerID: "p", SessionID: "s", TxBytes: 1, RxBytes: 2, TxPackets: 3, RxPackets: 4, Closed: true}, {SessionID: "t"}}})
	add("status_min", daemon.Status{Relays: []daemon.RelayState{}})
	add("ls_full", daemon.LsReply{Self: protoCtlNodeA, MeshID: "mesh", Relay: "wss://r", Uplink: "up",
		Members: []daemon.LsMember{{Member: m1, Fingerprint: "fp1", Self: true, Online: true, LastSeen: 7, AdmittedByName: "x", Relay: "wss://r",
			Traffic24h: &daemon.MemberTraffic{In: 1, Out: 2, Relays: []daemon.RelayTraffic{{URL: "wss://r", In: 1, Out: 2}}}}, {Member: m2, Fingerprint: "fp2"}},
		Revoked: []daemon.LsRevoked{{Member: m2, Traffic24h: &daemon.MemberTraffic{In: 3, Out: 4, Relays: []daemon.RelayTraffic{{URL: "", In: 3, Out: 4}}}}, {Member: m1}},
		Account: &mesh.Account{LoginURL: "https://l", LoginKey: mesh.LoginKey{Kid: "k", Pub: "p"}, Sub: "s", AccountID: "a", Provider: "google"},
		Locked:  true, Pending: 2, Unforgotten: []daemon.Unforgotten{{NodeID: protoCtlNodeB, Name: "gone", LoginURL: "https://l"}}, SaveError: "disk full",
		Records: 12, HostKeysError: "e", Relays24h: []daemon.RelayTraffic{{URL: "", In: 3, Out: 4}, {URL: "wss://r", In: 1, Out: 2}}, TrafficSince: 99, TrafficReading: 1})
	add("ls_empty", daemon.LsReply{Revoked: []daemon.LsRevoked{}})
	add("watch", daemon.WatchLine{T: "view", At: 5, Members: []daemon.NameRef{{NodeID: protoCtlNodeA, Name: "a"}, {NodeID: protoCtlNodeB, Name: "b&"}}, Revoked: []daemon.NameRef{}})
	add("invite_plain", daemon.InviteReply{Token: "tok", Relay: "wss://r", ExpiresAt: 9, Command: "curl -fsSL https://r | sh -s -- 'tok'", WindowsCommand: "iwr https://r & x"})
	add("invite_bound", daemon.InviteReply{Token: "tok", Relay: "wss://r", ExpiresAt: 9, Command: "c", WindowsCommand: "w", ID: protoCtlInviteID, MintID: "m-1"})
	add("invite_cancel", daemon.InviteCancelReply{T: "invite-cancel", InviteID: protoCtlInviteID, State: "cancelled"})
	add("invite_ack", daemon.InviteCancelReply{T: "invite-ack", MintID: "m-1", State: "settled"})
	add("invite_status", mesh.InviteStatus{T: "invite-status", InviteID: protoCtlInviteID, MintID: "m", State: "burned", ExpiresAt: 5, Nonce: "n", Admit: "a", Member: &yes})
	add("invite_status_min", mesh.InviteStatus{T: "invite-status", State: "absent"})
	add("outcome_admitted", map[string]any{"t": "admitted", "member": m1})
	add("outcome_undelivered", map[string]any{"t": "admitted", "member": m2, "delivered": false})
	add("outcome_burned", map[string]any{"t": "burned"})
	add("outcome_cancelled", map[string]any{"t": "cancelled"})
	add("outcome_expired", map[string]any{"t": "expired"})
	add("expiry_error", map[string]string{"error": "could not record the invite's expiry: " + "disk <full>"})
	add("dial_ready", map[string]string{"t": "ready", "nodeId": protoCtlNodeA, "noisePub": protoCtlKey(2), "path": "pen-path v1 relay wss://r"})
	add("dial_failed", map[string]string{"t": "failed", "error": "node x: no route & <none>"})
	add("dial_failed_code", map[string]string{"t": "failed", "code": "no_direct_path", "error": "node x publishes no direct address"})
	add("dial_busy", map[string]string{"t": "busy", "error": "too many service streams"})
	add("dial_refused", map[string]string{"t": "refused", "error": "this node left the mesh or was revoked"})
	add("registered", map[string]any{"t": "registered", "id": "abc", "name": "goat2", "port": 8080})
	out = append(out, protoCtlReplyCase{"replaced", `{"t":"replaced","id":"` + "abc" + `"}` + "\n"})
	add("code", map[string]string{"t": "code", "code": "123-456", "node": protoCtlNodeA, "path": "relay"})
	add("code_joins", map[string]any{"t": "code-joins", "requests": []protoCtlCodeJoinRequest{
		{ID: "a", Name: "n", Code: "1", Fingerprint: "f", ExpiresAt: 1, Confirmed: true}, {ID: "b", ExpiresAt: 1}, {ID: "a", ExpiresAt: 2}}})
	add("code_joins_empty", map[string]any{"t": "code-joins", "requests": []protoCtlCodeJoinRequest{}})
	add("code_join_answer", map[string]any{"t": "code-join", "id": "a", "state": "accepted"})
	add("rendezvous", daemon.RendezvousResult{T: "code-join-relay", Open: true, Relays: 2, Up: true})
	add("rendezvous_closed", daemon.RendezvousResult{T: "code-join-relay"})
	add("clients", map[string]any{"t": "clients", "gen": int64(7)})
	add("vouched", map[string]any{"t": "vouched", "gen": int64(7)})
	add("holder_invite", map[string]any{"t": "invite", "id": protoCtlInviteID, "direct": []string{"1.2.3.4:5", "[::1]:6"}})
	add("holder_invite_nodirect", map[string]any{"t": "invite", "id": protoCtlInviteID, "direct": []string{}})
	add("invite_cancelled_live", map[string]any{"t": "invite-cancelled", "id": protoCtlInviteID, "was": "live"})
	add("invite_cancelled_absent", map[string]any{"t": "invite-cancelled", "id": protoCtlInviteID, "was": "absent"})
	add("invite_cancelled_burned", map[string]any{"t": "invite-cancelled", "id": protoCtlInviteID, "was": "burned"})
	add("invite_exhausted", map[string]any{"t": "invite-exhausted", "id": protoCtlInviteID})
	add("invite_burned", map[string]any{"t": "invite-burned", "id": protoCtlInviteID})
	out = append(out, protoCtlReplyCase{"refusal_gen", string(protoCtlOpRefusal("service.clients", map[string]any{"gen": int64(3)}, "a client key repeats"))})
	out = append(out, protoCtlReplyCase{"refusal_id", string(protoCtlOpRefusal("service.invite", map[string]any{"id": protoCtlInviteID}, "x<y"))})
	out = append(out, protoCtlReplyCase{"refusal_none", string(protoCtlOpRefusal("", nil, "unknown op"))})
	// watch.snapshot (snapshot.go): json.Marshal plus LF, which is what Encode writes.
	add("snapshot_full", daemon.Snapshot{T: "snapshot", Gen: 7, Mesh: "mesh", Self: protoCtlNodeA,
		Members: []daemon.SnapshotMember{{NodeID: protoCtlNodeA, SignPub: protoCtlKey(1), NoisePub: protoCtlKey(2), Name: "host-1", User: "jun",
			HostKeys: []string{"ssh-ed25519 AAAA", "ssh-rsa <b>"}, Online: true}, {NodeID: protoCtlNodeB, SignPub: protoCtlKey(3), NoisePub: protoCtlKey(4), Name: "host<2>", HostKeys: []string{}}},
		Revoked: []daemon.NameRef{{NodeID: protoCtlNodeB, Name: "b&"}}, Relays: []daemon.SnapshotRelay{{URL: "wss://r", Uplink: "up"}, {URL: "wss://s", Uplink: "connecting", Source: "learned"}},
		Direct: "1.2.3.4:5", DirectError: "e<", DirectErrorCode: "c", DirectMode: "lan", LANAdvice: "lan"})
	add("snapshot_empty", daemon.Snapshot{T: "snapshot", Members: []daemon.SnapshotMember{}, Revoked: []daemon.NameRef{}, Relays: []daemon.SnapshotRelay{}})
	// Daemon.do's answers (control.go:345-590).
	pushes := []daemon.PushResult{{NodeID: protoCtlNodeA, Name: "a", Result: "taken"}, {NodeID: protoCtlNodeB, Name: "b<", Result: "dial: refused & gone"}}
	add("push", map[string]any{"results": pushes})
	add("push_nil", map[string]any{"results": []daemon.PushResult(nil)})
	add("push_empty", map[string]any{"results": []daemon.PushResult{}})
	add("bind", map[string]any{"results": pushes, "status": daemon.Status{NodeID: protoCtlNodeA, Relays: []daemon.RelayState{}}})
	add("lock", map[string]any{"results": []daemon.PushResult(nil), "locked": true})
	add("approve", daemon.ApproveResult{Member: m1, Results: pushes})
	add("approve_nil", daemon.ApproveResult{Member: m2})
	pend := daemon.Pending{ID: "ABCD EFGH", Fingerprint: "fp", Name: "n<", NodeID: protoCtlNodeB, SignPub: protoCtlKey(3), Email: "a@b.c", Sub: "s",
		AccountID: "acc", Kid: "k", Issuer: "https://l", Assertion: "assertion-secret", At: 5, Card: &mesh.Card{Body: []byte(`{"v":1}`), Sig: []byte{1, 2, 3}},
		RequestID: "r", QRChallenge: "challenge-secret", QRExpiresAt: 6, QRUsed: true, VerifyCode: "verify-secret", DeviceOS: "ios", ObservedRemoteAddr: "1.2.3.4:5",
		HostFingerprint: "hf", MeshID: "mesh", ApproverNodeID: protoCtlNodeA, AcctGen: 9}
	add("pending", map[string]any{"pending": []daemon.Pending{pend, {ID: "x"}}})
	add("pending_nil", map[string]any{"pending": []daemon.Pending(nil)})
	view := daemon.PendingView{ID: "ABCD EFGH", Fingerprint: "fp", Name: "n<", NodeID: protoCtlNodeB, Email: "a@b.c", At: 5, ExpiresAt: 6}
	add("account_pending", map[string]any{"requests": []daemon.PendingView{view, {ID: "y"}}})
	add("account_pending_empty", map[string]any{"requests": []daemon.PendingView{}})
	add("deny", map[string]any{"denied": pend})
	add("account_deny", map[string]any{"denied": view})
	add("account_denied", map[string]any{"denied": []daemon.DeniedView{{ID: "ABCD EFGH", Fingerprint: "fp", Name: "n<", DeniedUntilMs: 7, Strikes: 2}, {ID: "y"}}})
	add("account_denied_empty", map[string]any{"denied": []daemon.DeniedView{}})
	add("account_undeny", map[string]bool{"cleared": true})
	add("coded_error", map[string]string{"error": "why<", "code": "recovery_code_required"})
	add("pending_watch", map[string]any{"t": "account-pending", "requests": []daemon.PendingView{view}})
	add("pending_watch_empty", map[string]any{"t": "account-pending", "requests": []daemon.PendingView{}})
	admit := daemon.PhoneAccountAdmitView{ID: "i", DeviceName: "iPhone <15>", Platform: "ios", Email: "e", Code: "code-secret", Fingerprint: "f", At: 1, ExpiresAt: 2}
	add("phone_pending", map[string]any{"requests": []daemon.PhoneAccountAdmitView{admit, {ID: "j"}}})
	add("phone_watch", map[string]any{"t": "phone-account-admits", "requests": []daemon.PhoneAccountAdmitView{admit}})
	add("phone_watch_empty", map[string]any{"t": "phone-account-admits", "requests": []daemon.PhoneAccountAdmitView{}})
	add("phone_answer", daemon.PhoneAccountAdmitAnswer{ID: "i", State: "accepted", MeshID: "m", AcctGen: 3, AccountID: "a", DeviceName: "d", Platform: "p", NoisePub: protoCtlKey(5), Email: "e"})
	add("phone_answer_min", daemon.PhoneAccountAdmitAnswer{ID: "i", State: "absent"})
	zero, two := 0, 2
	join := &daemon.AccountMeshJoinStatus{State: "pending_approval", MeshID: "m", TargetMeshID: "t", RequestID: "r", QueuedBy: "q", Fingerprint: "f", ExpiresAt: 3,
		MemberCount: 4, Reason: "why<", Blocker: "b", CanRetry: true, RequiresSignIn: true, RegistrationPending: true, ListedHostCount: &zero, RefusalCode: "denied_by_member",
		DeniedUntilMs: 8, FleetResetSupported: true, QRRequestID: "qr", QRChallenge: "challenge-secret",
		QRExpiresAt: 5, QRApproverNodeID: protoCtlNodeA, QRPubKeyHash: "h", QRVerifyCode: "verify-secret"}
	early := &daemon.AccountEarlyAccess{Status: "active", RelayAllowed: true, Tier: "pro", HostsUsed: &zero, MaxHosts: 3, PhonesUsed: &two, MaxPhones: 4, AllowProxy: true, MonthlyCapBytes: 5}
	acct := daemon.AccountStatus{Bound: true, SignedIn: true, MeshID: "m", AcctGen: 4, AccountID: "a", Sub: "s", LoginURL: "https://l", Provider: "google", Deleting: true,
		Identities:  []login.AccountIdentity{{Provider: "google", ProviderSub: "ps", Email: "e", DisplayName: "D<", Verified: true, LinkedAt: 5}, {Provider: "github", ProviderSub: "x"}},
		PushDevices: []string{"d1", "d2"}, Uplink: "up", EarlyAccess: early, MeshJoin: join, MeshVouch: &daemon.MeshVouchStatus{Vouched: 1, LimitReached: 2, Pending: 3},
		FleetResetDisplaced: &daemon.FleetDisplaced{DisplacedAtMs: 9, ActorNodeName: "new<"}}
	add("account_status", acct)
	add("account_status_min", daemon.AccountStatus{})
	add("account_status_nil_count", daemon.AccountStatus{EarlyAccess: &daemon.AccountEarlyAccess{}, MeshJoin: &daemon.AccountMeshJoinStatus{}, MeshVouch: &daemon.MeshVouchStatus{}})
	add("join_refresh", join)
	add("join_refresh_nil", (*daemon.AccountMeshJoinStatus)(nil))
	add("account_login", daemon.AccountLoginResult{Provider: "google", LoginURL: "https://l", VerificationURI: "https://v?a=1&b=2", UserCode: "user-secret",
		DeviceCode: "device-secret", Interval: 5, ExpiresIn: 600, ExpiresAt: 7, NativeRequired: true, Intent: "fleet_reset", Message: "m", Account: acct, EarlyAccess: early, MeshJoin: join})
	add("account_login_min", daemon.AccountLoginResult{})
	add("account_logout", daemon.AccountLogoutResult{SignedOut: true, HadAccount: true, MeshBound: true, RelayMode: "account", Account: daemon.AccountStatus{Uplink: "down"}})
	add("account_logout_min", daemon.AccountLogoutResult{})
	redeemed := login.EarlyAccessStatus{Redeemed: true, AccountID: "a", Status: "active", RelayAllowed: true, Tier: "t", CapGibPerMonth: &zero, CapBytes: 1,
		Unmetered: true, MaxHosts: &two, MaxPhones: &two, AllowProxy: true, MaxRateMibS: 3, ActiveHosts: &zero, ActivePhones: &two, RedeemedAt: 9,
		Entitlement: protoCtlEntitlement}
	// The daemon's sanitization before it answers account.early_access.redeem (pen/internal/daemon/account.go:1497-1498):
	// "Never return raw secret JWT bytes back over the control reply."
	redeemed.Entitlement = ""
	add("early_access", redeemed)
	add("early_access_min", login.EarlyAccessStatus{})
	add("delete", daemon.DeleteAccountResult{AccountID: "a", Completed: true, Deleted: true, NeedsApproval: true, Status: "s", Message: "m", Error: "e<",
		Steps: []daemon.DeleteAccountStep{{Step: "relay", Status: "ok"}, {Step: "push", Status: "failed", Detail: "x&y"}}})
	add("delete_min", daemon.DeleteAccountResult{})
	add("qr_inspect", daemon.AccountQRInspectResult{RequestID: "r", AccountID: "a", DeviceName: "d", DeviceOS: "ios", IPRegion: "KR", Email: "e", HostFingerprint: "hf",
		NewDevicePubKeyHash: "h", NewDeviceSignPub: protoCtlKey(6), NewDeviceNoisePub: protoCtlKey(7), MeshID: "m", ApproverNodeID: protoCtlNodeA, QRExpiresAt: 8})
	add("qr_inspect_min", daemon.AccountQRInspectResult{})
	add("temp_web_list", daemon.TempWebListResult{Sessions: []daemon.TempWebSession{{SessionID: "s", GrantID: "g", AccountID: "a", MeshID: "m", Origin: "https://w",
		WebNoisePub: protoCtlKey(8), ApproverPhoneID: "p", BrowserLabel: "Safari <17>", IPRegion: "KR", IssuedAtMs: 1, ExpiresAtMs: 2, IdleTimeoutMs: 3, LastActiveAtMs: 4}, {SessionID: "t"}}})
	add("temp_web_list_empty", daemon.TempWebListResult{Sessions: []daemon.TempWebSession{}})
	add("temp_web_revoke", daemon.TempWebRevokeResult{OK: true, Revoked: 2, Closed: 1})
	add("room_key", daemon.AccountRoomKeyResult{AccountID: "a", MeshID: "m", Epoch: 3, RoomKey: "room-secret", RelayURL: "wss://r"})
	add("room_key_min", daemon.AccountRoomKeyResult{})
	add("room_rotate", daemon.AccountRoomRotateResult{Rotated: true, Epoch: 4})
	add("room_rotate_min", daemon.AccountRoomRotateResult{})
	add("dashboard", daemon.DashboardReply{URL: "http://127.0.0.1:1/#t=token-secret&x", File: "/tmp/d.html", ExpiresAt: 5})
	add("dashboard_stop", map[string]bool{"stopped": true})
	add("direct_set", daemon.DirectSetResult{Direct: "off", DirectError: "e", DirectErrorCode: "c", DirectMode: "off"})
	add("direct_set_min", daemon.DirectSetResult{Direct: "1.2.3.4:5"})
	add("revoke_jwt", map[string]any{"ok": true, "kicked": 2, "event": daemon.RevocationEvent{Epoch: "e", EventID: 3, JTI: "j", Subject: "s", NodeID: protoCtlNodeA,
		Reason: "r<", RevokedAt: time.Unix(1_700_000_000, 123_456_789).UTC(), ExpiresAt: time.Unix(1_700_000_600, 100_000_000).UTC()}})
	add("revoke_jwt_min", map[string]any{"ok": true, "kicked": 0, "event": daemon.RevocationEvent{RevokedAt: time.UnixMilli(1_700_000_000_000).UTC()}})
	add("revoke_jwt_edges", map[string]any{"ok": true, "kicked": 0, "event": daemon.RevocationEvent{RevokedAt: time.Unix(-1, 5).UTC(),
		ExpiresAt: time.Date(9999, 12, 31, 23, 59, 59, 999_999_999, time.UTC)}})
	add("revoke_jwt_year_zero", map[string]any{"ok": true, "kicked": 0, "event": daemon.RevocationEvent{RevokedAt: time.Date(0, 2, 29, 12, 0, 0, 0, time.UTC)}})
	// A year past 9999 fails Time.MarshalJSON; json.Encoder then writes nothing (control.go:278-279).
	var tooLate bytes.Buffer
	if err := json.NewEncoder(&tooLate).Encode(map[string]any{"ok": true, "kicked": 0, "event": daemon.RevocationEvent{RevokedAt: time.Date(10000, 1, 1, 0, 0, 0, 0, time.UTC)}}); err == nil {
		t.Fatal("year 10000 encoded")
	}
	out = append(out, protoCtlReplyCase{"revoke_jwt_year_10000", tooLate.String()})
	add("revocation_status", daemon.RevocationStats{Entries: 1, MaxEntries: 2, TotalRecorded: 3, TotalEvicted: 4, TotalRejectedFull: 5, TotalKicked: 6})
	add("revocation_status_min", daemon.RevocationStats{})
	add("counted", map[string]string{"t": "counted"})
	add("stop", map[string]bool{"ok": true})
	add("bad_request", map[string]string{"error": "bad request"})
	return out
}

func TestProtoControl(t *testing.T) {
	var corpus protoControlCorpus
	inputs := [][]byte{[]byte(`null`), []byte(`[]`), []byte(`{}`), []byte(`{"x":1,"x":null}`), []byte(`"\ud800\u0041"`), {'"', 0xff, 0xfe, '"'}, []byte(`0 1`), []byte(`[1,]`), []byte(`{"a":1,}`), []byte(`1e`), []byte(`01`), []byte(`"\u0000"`)}
	for i := 0; i < 160; i++ {
		inputs = append(inputs, []byte(fmt.Sprintf(`{"op":"x","v":%d,"nested":[null,true,"s"]}`, i)))
	}
	inputs = append(inputs, []byte(bytes.Repeat([]byte("["), 10000)))
	inputs[len(inputs)-1] = append(inputs[len(inputs)-1], bytes.Repeat([]byte("]"), 10000)...)
	inputs = append(inputs, []byte(bytes.Repeat([]byte("["), 10001)))
	inputs[len(inputs)-1] = append(inputs[len(inputs)-1], bytes.Repeat([]byte("]"), 10001)...)
	for _, input := range inputs {
		corpus.JSON = append(corpus.JSON, protoControlJSONCase{hex.EncodeToString(input), json.Valid(input)})
	}
	encodeError := func(s string) string {
		var out bytes.Buffer
		if err := json.NewEncoder(&out).Encode(map[string]string{"error": s}); err != nil {
			t.Fatal(err)
		}
		return out.String()
	}
	for i := 0; i < 128; i++ {
		s := fmt.Sprintf("%c<&>\u2028\u2029", rune(i))
		corpus.Errors = append(corpus.Errors, protoControlErrorCase{s, encodeError(s)})
	}
	for _, line := range protoCtlRequestLines() {
		var ext protoCtlRequest
		var plain daemon.Request
		c := protoCtlRequestCase{Hex: hex.EncodeToString(line), Bound: protoCtlBoundOp(line)}
		c.OK = json.Unmarshal(line, &ext) == nil
		c.GoOK = json.Unmarshal(line, &plain) == nil
		if c.OK {
			b, err := json.Marshal(ext)
			if err != nil {
				t.Fatal(err)
			}
			c.Marshal = string(b)
		}
		corpus.Requests = append(corpus.Requests, c)
	}
	for _, op := range protoCtlUnknownOps() {
		corpus.UnknownOp = append(corpus.UnknownOp, protoControlErrorCase{op, encodeError(fmt.Errorf("unknown op %q", op).Error())})
	}
	for _, in := range protoCtlQuoteInputs() {
		corpus.Quote = append(corpus.Quote, protoCtlQuoteCase{hex.EncodeToString(in), strconv.Quote(string(in))})
	}
	corpus.Print = protoCtlPrintRanges()
	corpus.Ops = protoCtlGoOps(t)
	for _, c := range protoCtlBoundLines() {
		line, _ := hex.DecodeString(c.Hex)
		c.IsBound = protoCtlBoundOp(line)
		if c.IsBound {
			c.Result = protoCtlControlBound(line, c.Deleting)
		}
		corpus.Bound = append(corpus.Bound, c)
	}
	for _, c := range protoCtlHolderLines() {
		line, _ := hex.DecodeString(c.Hex)
		refusal, op := protoCtlHandleOp(line, c.Goat2, c.Deleting)
		c.Refusal, c.Op = string(refusal), op
		corpus.Holder = append(corpus.Holder, c)
	}
	for _, s := range protoCtlTrafficLines() {
		c := protoCtlTrafficCase{Hex: hex.EncodeToString([]byte(s))}
		r, err := protoCtlReportTraffic([]byte(s))
		if err != nil {
			c.Error = err.Error()
		}
		c.Report = r
		corpus.Traffic = append(corpus.Traffic, c)
	}
	corpus.FollowUp = append(corpus.FollowUp, protoCtlFollowUpCase{nil, protoCtlFollowUp(nil, true)})
	for _, s := range []string{`{"op":"confirm"}`, `{"OP":"confirm"}`, `{"op":null}`, `{}`, `x`, `{"op":5}`, `[]`, `null`, `{"op":"cancel"}`,
		`{"op":"confirm","op":"no"}`, `{"op":"confirm"} {}`, `{"op":"a\u0000"}`, `{"\u212a":1,"op":"confirm"}`} {
		h := hex.EncodeToString([]byte(s + "\n"))
		corpus.FollowUp = append(corpus.FollowUp, protoCtlFollowUpCase{&h, protoCtlFollowUp([]byte(s+"\n"), false)})
	}
	corpus.Replies = protoCtlReplies(t)
	if len(corpus.Requests) < 150 || len(corpus.UnknownOp) < 60 {
		t.Fatalf("%d request lines and %d unknown ops, want at least 150 and 60", len(corpus.Requests), len(corpus.UnknownOp))
	}
	data, err := json.MarshalIndent(corpus, "", "  ")
	if err != nil {
		t.Fatal(err)
	}
	data = append(data, '\n')
	protoCoreCompare(t, "proto-control.json", data, protoCtlToolchainMask)
}

// protoCtlToolchainMask removes what follows the running toolchain's Unicode tables: the strconv.IsPrint table.
func protoCtlToolchainMask(m map[string]any) int {
	n := 0
	if p, ok := m["print"].([]any); ok {
		n = len(p)
	}
	delete(m, "print")
	return n
}

// TestProtoControlCopies checks that every protoCtl copy of an unexported daemon declaration prints, with the prefix
// taken off, exactly as the declaration in pen/internal/daemon (comments aside).
func TestProtoControlCopies(t *testing.T) {
	copies := map[string]string{
		"boundOp": "boundinvite.go", "boundExpiry": "boundinvite.go", "presentMembers": "boundinvite.go", "validRef": "boundinvite.go",
		"boundInviteRequest": "boundinvite.go", "inviteRef": "boundinvite.go", "errBadRequest": "boundinvite.go", "maxBoundExpiry": "boundinvite.go",
		"positiveInteger": "clientops.go", "opClients": "clientops.go", "opClient": "clientops.go", "decodeOpClient": "clientops.go",
		"opVouch": "clientops.go", "opInvite": "clientops.go", "opCancel": "clientops.go", "exact": "clientops.go", "opRefusal": "clientops.go",
		"jsonLine": "clientops.go", "jsonInteger": "clientops.go", "maxSafeInteger": "clientops.go", "everyMemberSet": "traffic.go",
		"validID": "services.go", "decodeKey32": "services.go", "strictB64": "services.go", "validInviteID": "identityline.go",
	}
	const prefix = "protoCtl"
	unprefix := func(name string) string {
		if name == "protoCtlTrafficReport" {
			return "TrafficReport"
		}
		if !strings.HasPrefix(name, prefix) || len(name) == len(prefix) {
			return name
		}
		rest := name[len(prefix):]
		if original := strings.ToLower(rest[:1]) + rest[1:]; copies[original] != "" {
			return original
		}
		return name
	}
	mine := protoCtlDecls(t, "proto_test.go", unprefix)
	for name, file := range copies {
		prod := protoCtlDecls(t, filepath.Join("..", "..", "internal", "daemon", file), func(s string) string { return s })
		if prod[name] == "" || mine[name] == "" {
			t.Errorf("%s: declaration missing (production %t, copy %t)", name, prod[name] != "", mine[name] != "")
			continue
		}
		if prod[name] != mine[name] {
			t.Errorf("%s differs from pen/internal/daemon/%s:\ncopy:\n%s\nproduction:\n%s", name, file, mine[name], prod[name])
		}
	}
}

// protoCtlDecls prints every top-level function, type and single-name var or const of a file, without comments,
// after renaming identifiers with rename.
func protoCtlDecls(t *testing.T, path string, rename func(string) string) map[string]string {
	fset := token.NewFileSet()
	f, err := parser.ParseFile(fset, path, nil, 0)
	if err != nil {
		t.Fatal(err)
	}
	ast.Inspect(f, func(n ast.Node) bool {
		if id, ok := n.(*ast.Ident); ok {
			id.Name = rename(id.Name)
		}
		return true
	})
	out := map[string]string{}
	emit := func(name string, node any) {
		var b bytes.Buffer
		if err := format.Node(&b, token.NewFileSet(), node); err != nil {
			t.Fatal(err)
		}
		out[name] = b.String()
	}
	for _, d := range f.Decls {
		switch d := d.(type) {
		case *ast.FuncDecl:
			if d.Recv == nil {
				d.Doc = nil
				emit(d.Name.Name, d)
			}
		case *ast.GenDecl:
			for _, s := range d.Specs {
				switch s := s.(type) {
				case *ast.TypeSpec:
					s.Doc, s.Comment = nil, nil
					if st, ok := s.Type.(*ast.StructType); ok {
						for _, field := range st.Fields.List {
							field.Doc, field.Comment = nil, nil
						}
					}
					emit(s.Name.Name, s)
				case *ast.ValueSpec:
					if len(s.Names) == 1 {
						s.Doc, s.Comment = nil, nil
						emit(s.Names[0].Name, s)
					}
				}
			}
		}
	}
	return out
}

// protoTokensTempWebLine is the daemon's unexported tempWebIdentityLine (pen/internal/daemon/identityline.go:99), so
// the v2 identity line has a Go oracle too.
//
//go:linkname protoTokensTempWebLine github.com/goat-si/goat/apps/pen/internal/daemon.tempWebIdentityLine
func protoTokensTempWebLine(meshID, self, sessionID, noisePub, origin string, expiresAtMs, idleTimeoutMs uint64,
	approverPhoneID, name string) ([]byte, error)

const protoTokensAlphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_"

type protoTokensUser struct {
	Username    string `json:"username"`
	Password    string `json:"password"`
	HasPassword bool   `json:"hasPassword"`
}

// protoTokensParsed is url.Parse's result, every byte string hex-encoded (a Go string may hold any bytes).
type protoTokensParsed struct {
	Scheme     string           `json:"scheme"`
	Opaque     string           `json:"opaque"`
	User       *protoTokensUser `json:"user"`
	Host       string           `json:"host"`
	Path       string           `json:"path"`
	OmitHost   bool             `json:"omitHost"`
	ForceQuery bool             `json:"forceQuery"`
	RawQuery   string           `json:"rawQuery"`
	Fragment   string           `json:"fragment"`
	Hostname   string           `json:"hostname"`
	Port       string           `json:"port"`
}

type protoTokensURL struct {
	URL         string             `json:"url"`
	Parse       *protoTokensParsed `json:"parse"`
	ParseError  string             `json:"parseError,omitempty"`
	Origin      *string            `json:"origin"`
	OriginError string             `json:"originError,omitempty"`
	Single      bool               `json:"single"`
	SingleError string             `json:"singleError,omitempty"`
	Pair        bool               `json:"pair"`
	PairError   string             `json:"pairError,omitempty"`
	Twice       bool               `json:"twice"`
	TwiceError  string             `json:"twiceError,omitempty"`
}

type protoTokensToken struct {
	Name     string   `json:"name"`
	Channel  string   `json:"channel"`
	Token    string   `json:"token"`
	OK       bool     `json:"ok"`
	SignPub  string   `json:"signPub,omitempty"`
	NoisePub string   `json:"noisePub,omitempty"`
	Secret   string   `json:"secret,omitempty"`
	Relays   []string `json:"relays,omitempty"`
	Error    string   `json:"error,omitempty"`
}

type protoTokensSubject struct {
	Body     string `json:"body"`
	OK       bool   `json:"ok"`
	SignPub  string `json:"signPub"`
	NoisePub string `json:"noisePub"`
	Name     string `json:"name"`
	Replaced bool   `json:"replaced"`
	Valid    bool   `json:"valid"`
}

type protoTokensString struct {
	Value string `json:"value"`
	OK    bool   `json:"ok"`
}

type protoTokensOrigin struct {
	Origin   string `json:"origin"`
	Loopback bool   `json:"loopback"`
	Hosted   bool   `json:"hosted"`
}

type protoTokensTempWeb struct {
	Name            string `json:"name"`
	Mesh            string `json:"mesh"`
	Self            string `json:"self"`
	SessionID       string `json:"sessionId"`
	NoisePub        string `json:"noisePub"`
	Origin          string `json:"origin"`
	ExpiresAtMs     uint64 `json:"expiresAtMs"`
	IdleTimeoutMs   uint64 `json:"idleTimeoutMs"`
	ApproverPhoneID string `json:"approverPhoneId"`
	Service         string `json:"service"`
	Line            string `json:"line,omitempty"`
}

type protoTokensFile struct {
	Schema         string               `json:"schema"`
	UnicodeVersion string               `json:"unicodeVersion"`
	Lower          [][2]rune            `json:"lower"`
	Folds          map[string][]rune    `json:"folds"`
	PairRelay      string               `json:"pairRelay"`
	URLs           []protoTokensURL     `json:"urls"`
	Tokens         []protoTokensToken   `json:"tokens"`
	Subjects       []protoTokensSubject `json:"subjects"`
	MintIDs        []protoTokensString  `json:"mintIds"`
	TempWebOrigins []protoTokensOrigin  `json:"tempWebOrigins"`
	TempWebLines   []protoTokensTempWeb `json:"tempWebLines"`
}

const protoTokensPairRelay = "https://pair.example"

func protoTokensKey(label string) []byte {
	sum := sha256.Sum256([]byte("proto-tokens " + label))
	return sum[:]
}

// protoTokensFlip changes the last base64url character's lowest bit: only trailing bits when the length leaves some.
func protoTokensFlip(s string) string {
	return s[:len(s)-1] + string(protoTokensAlphabet[strings.IndexByte(protoTokensAlphabet, s[len(s)-1])^1])
}

// protoTokensURLStrings is the relay URL corpus: hand-picked edge cases, then schemes x hosts and hosts x ports x tails.
func protoTokensURLStrings() []string {
	out := []string{
		"", "*", "https:", "https://", "https:///", "https:///x", "https:relay.example", "//relay.example",
		"relay.example", ":foo", "1https://a", "a:b/c", "/a:b", "./a:b", "https://a\n", "https://a\x7f", "https://a#\n",
		"https://a#%zz", "https://a#%41", "https://a#", "https://a?", "https://a??", "https://a?b?", "https://a/?",
		"https://a/%zz", "https://a/%2f", "https://a/b%20c", "https://a:b:443", "wss://a:b:443", "ws://a:b:c",
		"http://localhost:1:2", "http://::1/", "ws://::1/", "https://[::1]:443", "https://[::1]:x", "https://[::1]x",
		"https://x[::1]", "https://[::1", "https://::1]", "https://host]", "https://[1.2.3.4]", "https://[::ffff:1.2.3.4]",
		"https://[fe80::1%25en0]", "https://[fe80::1%25]", "https://[fe80::1%25en%200]", "https://[fe80::1%25en%2F0]",
		"https://[fe80::1%25en%41]", "https://[fe80::1%25%25]", "https://[fe80::1%en0]", "https://[fe80::1%25en0]:8443",
		"https://[FE80::1%25EN0]", "https://[::1%25lo0]", "http://[::1%25lo0]", "https://[v1.x]", "https://[]",
		"https://[::]", "https://[0:0:0:0:0:0:0:1]", "https://[1:2:3:4:5:6:7:8]", "https://[1:2:3:4:5:6:7:8:9]",
		"https://[1::2::3]", "https://[12345::]", "https://[::1.2.3.4]", "https://[1:2:3:4:5:6:1.2.3.4]",
		"https://[1:2:3:4:5:6:7:1.2.3.4]", "https://[::01.2.3.4]", "https://[1:2:3:4:5:6:7::]", "https://[:1]",
		"https://[fe80::1%25en%c3%a9]", "https://[fe80::1%25\xc3\xa9]", "https://[fe80::1%25a%3Cb]", "https://[%31::1]",
		"https://user@relay.example", "https://u:p@relay.example", "https://u:p:q@relay.example", "https://u@@relay.example",
		"https://a@b@relay.example", "https://u%40x@relay.example", "https://u%zz@relay.example", "https://u%2@relay.example",
		"https://u p@relay.example", "https://\u00fc@relay.example", "https://u/x@relay.example", "https://@relay.example",
		"https://:@relay.example", "https://a%41.example", "https://a%25b", "https://a%c3%a9", "https://a%ff",
		"https://%E2%84%AA.example", "https://a%2", "https://a%", "https://a b", "https://a<b>", "https://a\"b",
		"https://a{b}", "https://a|b", "https://a^b", "https://a`b", "https://a\\b", "https://a!$&'()*+,;=b", "https://a~b_c-d.e",
		"https://\xff.example", "https://\xc3.example", "https://\xed\xa0\x80.example", "https://\u0130.example",
		"https://\u212a.example", "https://\u00c5.example", "https://\u1e9e.example", "https://\u03a3\u03a3.example",
		"http://localho\u017ft", "http://LOCALHO\u017fT", "http://localhost.", "http://localhost:8787", "http://local\u212ahost",
		"http://127.0.0.1", "http://127.1", "http://127.0.0.01", "http://0x7f.0.0.1", "http://127.255.255.255:1",
		"http://[::1]", "http://[::ffff:127.0.0.1]", "http://[::ffff:7f00:1]", "http://[0:0::1]", "http://[::2]",
		"ws://[::ffff:127.0.0.1]:80", "http://[::127.0.0.1]", "http://126.0.0.1", "http://128.0.0.1", "http://localhost%2e",
		"https://relay.example:443", "https://relay.example:0443", "https://relay.example:", "https://relay.example:80",
		"http://relay.example:80", "wss://relay.example:443/", "ws://relay.example:80/x?y#z", "HTTPS://RELAY.EXAMPLE",
		"WsS://Relay.Example:443", "https://relay.example:99999999999999999999999", "https://relay.example:-1",
		"https://relay.example:+1", "https://relay.example: 1", "https://" + strings.Repeat("a", 250) + ".ex",
		"https://" + strings.Repeat("b", 236) + ".example", "ftp://relay.example", "file:///etc", "mailto:a@b",
		"wss+x://relay.example", "h-t.t+p://a", "https://relay.example\\@evil.example", "https://relay.example#@evil",
		"https://relay.example?@evil", "https://relay.example/@evil", "https://evil.example%23@relay.example",
		// One per netip.ParseAddr message and escape-error shape, so every Go error text has an oracle.
		"https://[zz]", "https://[%25en0]", "https://[::1.2.3.256]", "https://[::1.2..3]", "https://[::1.2.3.4.5]",
		"https://[::1.2.3.x]", "https://[::1.2.3]", "https://[1::3:4:5:6:7:8:1.2.3.4]", "https://[1:2x::]", "https://[1:]",
		"https://[1:2:3]", "https://[1:2:3:4::5:6:7:8]", "https://a/%\u20ac", "https://a/%\xe2\x82", "https://a#%e2%8",
	}
	schemes := []string{"https", "wss", "http", "ws", "HTTPS", "Ws", "ftp", "httpss"}
	hosts := []string{
		"relay.example", "Relay.EXAMPLE", "127.0.0.1", "localhost", "LocalHost", "[::1]", "[fd7a:115c:a1e0::1]",
		"10.0.0.5", "[fe80::1%25en0]", "a:b", "%c3%a9.example", "\u00e9.example", "[::ffff:10.0.0.1]",
	}
	for _, s := range schemes {
		for _, h := range hosts {
			out = append(out, s+"://"+h)
		}
	}
	ports := []string{"", ":", ":443", ":80", ":0", ":8787", ":65536", ":x"}
	tails := []string{"", "/", "/p", "?q", "#f"}
	for _, h := range []string{"relay.example", "127.0.0.1", "[::1]", "localhost"} {
		for _, p := range ports {
			out = append(out, "wss://"+h+p, "http://"+h+p)
		}
		for _, t := range tails[1:] {
			out = append(out, "wss://"+h+":443"+t, "http://"+h+":80"+t)
		}
	}
	return out
}

func protoTokensURLCase(raw string) protoTokensURL {
	c := protoTokensURL{URL: protoCoreHex([]byte(raw))}
	errText := func(err error) string {
		if err == nil {
			return ""
		}
		return err.Error()
	}
	u, err := url.Parse(raw)
	c.ParseError = errText(err)
	if err == nil {
		h := func(s string) string { return protoCoreHex([]byte(s)) }
		p := &protoTokensParsed{
			Scheme: h(u.Scheme), Opaque: h(u.Opaque), Host: h(u.Host), Path: h(u.Path), OmitHost: u.OmitHost,
			ForceQuery: u.ForceQuery, RawQuery: h(u.RawQuery), Fragment: h(u.Fragment), Hostname: h(u.Hostname()),
			Port: h(u.Port()),
		}
		if u.User != nil {
			pw, has := u.User.Password()
			p.User = &protoTokensUser{Username: h(u.User.Username()), Password: h(pw), HasPassword: has}
		}
		c.Parse = p
	}
	origin, err := wire.RelayOrigin(raw)
	c.OriginError = errText(err)
	if err == nil {
		c.Origin = &origin
	}
	c.SingleError = errText(mesh.ValidRelayList([]string{raw}))
	c.PairError = errText(mesh.ValidRelayList([]string{raw, protoTokensPairRelay}))
	c.TwiceError = errText(mesh.ValidRelayList([]string{raw, raw}))
	c.Single, c.Pair, c.Twice = c.SingleError == "", c.PairError == "", c.TwiceError == ""
	return c
}

func protoTokensMake(relays []string) string {
	return mesh.Token{SignPub: protoTokensKey("sign"), NoisePub: protoTokensKey("noise"), Secret: protoTokensKey("secret"), Relays: relays}.String()
}

// protoTokensRaw builds a token from a raw body: version byte, keys, secret and relay bytes.
func protoTokensRaw(version byte, relayBytes string) string {
	b := []byte{version}
	b = append(b, protoTokensKey("sign")...)
	b = append(b, protoTokensKey("noise")...)
	b = append(b, protoTokensKey("secret")...)
	b = append(b, relayBytes...)
	return mesh.TokenPrefix() + ident.B64.EncodeToString(b)
}

func protoTokensTokenCase(name, channel, s string) protoTokensToken {
	c := protoTokensToken{Name: name, Channel: channel, Token: s}
	t, err := mesh.ParseToken(s)
	if err != nil {
		c.Error = err.Error()
		return c
	}
	c.OK = true
	c.SignPub, c.NoisePub, c.Secret = protoCoreHex(t.SignPub), protoCoreHex(t.NoisePub), protoCoreHex(t.Secret)
	for _, r := range t.Relays {
		c.Relays = append(c.Relays, protoCoreHex([]byte(r)))
	}
	return c
}

func protoTokensTokens() []protoTokensToken {
	relaySets := map[string][]string{
		"v1":                {"https://pen-relay.example.workers.dev"},
		"v1-loopback":       {"http://127.0.0.1:8787"},
		"v1-public-http":    {"http://relay.example"},
		"v1-zone":           {"https://[fe80::1%25en0]"},
		"v1-escaped-host":   {"https://%c3%a9.example"},
		"v1-ff-host":        {"https://%ff.example"},
		"v1-path":           {"wss://relay.example/x?y#z"},
		"v1-ftp":            {"ftp://relay.example"},
		"v1-long":           {"https://" + strings.Repeat("a", 300)},
		"v1-empty":          {""},
		"v2":                {"https://pen-relay.example.workers.dev", "wss://203-0-113-7.sslip.io"},
		"v2-loopback":       {"http://127.0.0.1:8787", "http://localhost:8788"},
		"v2-long-s":         {"http://localho\u017ft:1", "https://b.example"},
		"v2-eight":          {"https://r1.example", "https://r2.example", "https://r3.example", "https://r4.example", "https://r5.example", "https://r6.example", "https://r7.example", "https://r8.example"},
		"v2-nine":           {"https://r1.example", "https://r2.example", "https://r3.example", "https://r4.example", "https://r5.example", "https://r6.example", "https://r7.example", "https://r8.example", "https://r9.example"},
		"v2-duplicate":      {"https://a.example", "https://a.example"},
		"v2-same-origin":    {"https://a.example", "wss://A.example:443"},
		"v2-port-spelling":  {"https://a.example:0443", "https://a.example"},
		"v2-empty":          {"https://a.example", ""},
		"v2-public-http":    {"https://a.example", "http://b.example"},
		"v2-over-256":       {"https://a.example", "https://" + strings.Repeat("b", 249)},
		"v2-exactly-256":    {"https://a.example", "https://" + strings.Repeat("b", 248)},
		"v2-colons":         {"https://a.example", "wss://a:b:443"},
		"v2-strict-colons":  {"https://a.example", "https://a:b:443"},
		"v2-ff-host":        {"https://a.example", "https://%ff.example"},
		"v2-dotted-i":       {"https://\u0130.example", "https://i.example"},
		"v2-ipv6-mapped":    {"http://[::ffff:127.0.0.1]", "https://a.example"},
		"v2-zone-loopback":  {"http://[::1%25lo0]", "https://a.example"},
		"v2-userinfo":       {"https://u:p@a.example", "https://b.example"},
		"v2-bad-userinfo":   {"https://u p@a.example", "https://b.example"},
		"v2-trailing-empty": {"https://a.example", "https://b.example", ""},
		"v2-control":        {"https://a.example", "https://b\x01.example"},
		"v2-kelvin":         {"http://local\u212ahost", "https://b.example"},
		"v2-opaque":         {"https:a.example", "https://b.example"},
		"v2-no-host":        {"https:///x", "https://b.example"},
	}
	names := make([]string, 0, len(relaySets))
	for n := range relaySets {
		names = append(names, n)
	}
	slices.Sort(names)
	var texts [][2]string
	for _, n := range names {
		texts = append(texts, [2]string{n, protoTokensMake(relaySets[n])})
	}
	texts = append(texts,
		[2]string{"raw-version-0", protoTokensRaw(0, "https://a.example")},
		[2]string{"raw-version-3", protoTokensRaw(3, "https://a.example")},
		[2]string{"raw-v1-97-bytes", protoTokensRaw(1, "")},
		[2]string{"raw-v1-one-byte", protoTokensRaw(1, "x")},
		[2]string{"raw-v1-not-utf8", protoTokensRaw(1, "https://\xff.example")},
		[2]string{"raw-v2-not-utf8", protoTokensRaw(2, "https://a.example\nhttps://\xc3.example")},
		[2]string{"raw-v2-not-utf8-ftp", protoTokensRaw(2, "ftp://\xff\nhttps://a.example")},
		[2]string{"raw-v2-not-utf8-duplicate", protoTokensRaw(2, "https://\xff.example\nhttps://\xfe.example")},
		[2]string{"raw-v1-lf", protoTokensRaw(1, "https://a.example\nhttps://b.example")},
		[2]string{"raw-v2-single", protoTokensRaw(2, "https://a.example")},
		[2]string{"raw-v2-crlf", protoTokensRaw(2, "https://a.example\r\nhttps://b.example")},
		[2]string{"raw-short", mesh.TokenPrefix() + ident.B64.EncodeToString([]byte{1, 2, 3})},
		[2]string{"raw-empty", mesh.TokenPrefix()},
		[2]string{"prefix-only-upper", strings.ToUpper(mesh.TokenPrefix())},
	)
	for i, b := range []string{protoTokensMake(relaySets["v1"]), protoTokensMake(relaySets["v2"]), protoTokensMake(relaySets["v1-loopback"])} {
		body := strings.TrimPrefix(b, mesh.TokenPrefix())
		wrap := func(every int, sep string) string {
			var sb strings.Builder
			for j := 0; j < len(body); j += every {
				sb.WriteString(body[j:min(j+every, len(body))])
				sb.WriteString(sep)
			}
			return mesh.TokenPrefix() + sb.String()
		}
		mutations := [][2]string{
			{"truncated-1", b[:len(b)-1]},
			{"truncated-2", b[:len(b)-2]},
			{"truncated-half", b[:len(b)/2]},
			{"padded-1", b + "="},
			{"padded-2", b + "=="},
			{"crlf-wrapped", wrap(16, "\r\n")},
			{"lf-wrapped", wrap(10, "\n")},
			{"cr-wrapped", wrap(7, "\r")},
			{"space-inside", wrap(30, " ")},
			{"tab-inside", wrap(30, "\t")},
			{"lead-trail-space", " \t\n" + b + "\r\n \v\f"},
			{"nbsp", "\u00a0" + b + "\u00a0"},
			{"ideographic-space", "\u3000" + b + "\u2029"},
			{"nel", "\u0085" + b},
			{"mongolian-vowel-separator", "\u180e" + b},
			{"file-separator", "\x1c" + b},
			{"zero-width-space", "\u200b" + b},
			{"bom", "\ufeff" + b},
			{"dev-prefix", "goat2devpen1_" + body},
			{"v1-prefix", "pen1_" + body},
			{"upper-prefix", strings.ToUpper(mesh.TokenPrefix()) + body},
			{"double-prefix", mesh.TokenPrefix() + b},
			{"no-prefix", body},
			{"trailing-bits", mesh.TokenPrefix() + protoTokensFlip(body)},
			{"std-alphabet", strings.NewReplacer("-", "+", "_", "/").Replace(b)},
			{"bad-char", b[:len(b)-3] + "." + b[len(b)-2:]},
			{"lowercase-all", mesh.TokenPrefix() + strings.ToLower(body)},
		}
		for _, m := range mutations {
			texts = append(texts, [2]string{fmt.Sprintf("base%d-%s", i, m[0]), m[1]})
		}
	}
	var out []protoTokensToken
	for _, t := range texts {
		out = append(out, protoTokensTokenCase(t[0], "release", t[1]))
	}
	old := state.Channel
	state.Channel = "dev"
	defer func() { state.Channel = old }()
	for _, t := range texts {
		out = append(out, protoTokensTokenCase(t[0], "dev", strings.Replace(t[1], "goat2pen1_", "goat2devpen1_", 1)))
	}
	return out
}

func protoTokensSubjects() []protoTokensSubject {
	k1, k2 := ident.B64.EncodeToString(protoTokensKey("subject sign")), ident.B64.EncodeToString(protoTokensKey("subject noise"))
	obj := func(sign, noise, name string) string {
		return `{"signPub":"` + sign + `","noisePub":"` + noise + `","name":"` + name + `"}`
	}
	bodies := []string{
		obj(k1, k2, "host-1"), obj(k1, k2, "a"), obj(k1, k2, "a_b.c-9"), obj(k1, k2, strings.Repeat("a", 32)),
		obj(k1, k2, strings.Repeat("a", 33)), obj(k1, k2, "Host"), obj(k1, k2, "-a"), obj(k1, k2, "_a"), obj(k1, k2, ""),
		obj(k1, k2, "a b"), obj(k1, k2, "\u00e9"), obj(k1, k2, "a\xff"), obj(k1, k2, `a\ud800`), obj(k1, k2, `\u0061`),
		obj(k1+"=", k2, "a"), obj(protoTokensFlip(k1), k2, "a"), obj(k1[:42], k2, "a"), obj(k1+"A", k2, "a"),
		obj(k1[:20]+`\r\n`+k1[20:], k2, "a"), obj(strings.NewReplacer("-", "+", "_", "/").Replace(k1), k2, "a"),
		obj(k1, k1, "same-keys"),
		" \n\t" + obj(k1, k2, "ws") + " \r\n",
		`{"name":"x","noisePub":"` + k2 + `","signPub":"` + k1 + `"}`,
		`{ "signPub" : "` + k1 + `" , "noisePub" : "` + k2 + `" , "name" : "x" }`,
		`{"name":"x"}`, `{"name":null}`, `{"signPub":null,"noisePub":null,"name":null}`, `{}`,
		`{"SignPub":"x"}`, `{"signpub":"x"}`, `{"NAME":"x"}`, `{"name":"a","name":"b"}`,
		`{"name":"a","name":null}`, `{"other":1}`, `{"n\u0061me":"x"}`, `{"name":1}`,
		`{"name":true}`, `{"name":["x"]}`, `{"name":{}}`, `{"name":"x",}`, `{"name":"x"} {}`,
		`{"name":"x"}]`, `{"name":"x"}}`, `{"name":"x"}x`, `{"name":"x"`, `{"name":"x\u0001"}`,
		"{\"name\":\"x\x01\"}", `null`, `[]`, `"x"`, `1`, "", " ", "\ufeff{}",
		`{"name":"[[["}`, `{"name":"\/x"}`, `{"name":"\x"}`,
	}
	var out []protoTokensSubject
	for _, b := range bodies {
		var s mesh.Subject
		c := protoTokensSubject{Body: protoCoreHex([]byte(b))}
		if err := json.Unmarshal([]byte(b), &s); err == nil {
			c.OK = true
			c.SignPub, c.NoisePub, c.Name = protoCoreHex([]byte(s.SignPub)), protoCoreHex([]byte(s.NoisePub)), protoCoreHex([]byte(s.Name))
			c.Replaced = strings.ContainsRune(s.SignPub+s.NoisePub+s.Name, utf8.RuneError)
			c.Valid = s.Valid() == nil
		}
		out = append(out, c)
	}
	return out
}

func protoTokensMintIDs() []protoTokensString {
	ids := []string{
		"", "a", "A", "0", "-", "_", ".", ":", "a-b_c.d:e", strings.Repeat("a", 63), strings.Repeat("a", 64),
		strings.Repeat("a", 65), strings.Repeat("\u00e9", 32), "\u00e9", "a b", "a/b", "a+b", "a=b", "a\nb", "a\x00b",
		"mint:2026-12-18T00:00:00.000Z", "\u212a", "\u017f", "a~b", "a@b", "a%20b", "\uff41",
	}
	var out []protoTokensString
	for _, id := range ids {
		out = append(out, protoTokensString{Value: id, OK: mesh.ValidMintID(id)})
	}
	return out
}

func protoTokensOrigins() []protoTokensOrigin {
	origins := []string{
		"", "https://app.trygoat.ai", "https://nightly.app.trygoat.ai", "https://app.trygoat.ai/", "https://APP.trygoat.ai",
		"https://app.trygoat.ai:443", "http://app.trygoat.ai", "https://evil.trygoat.ai", "http://127.0.0.1",
		"http://127.0.0.1:1", "http://127.0.0.1:5173", "http://127.0.0.1:65535", "http://127.0.0.1:65536",
		"http://127.0.0.1:0", "http://127.0.0.1:080", "http://127.0.0.1:00", "http://127.0.0.1:", "http://127.0.0.1/",
		"http://127.0.0.1?", "http://127.0.0.1?x", "http://127.0.0.1#", "http://127.0.0.1#x", "http://127.0.0.1/x",
		"http://localhost", "http://localhost:3000", "http://LOCALHOST", "http://localhost.", "http://[::1]",
		"http://[::1]:8080", "http://[0::1]", "http://[::1%25lo0]", "http://::1", "http://127.0.0.2", "http://127.1",
		"https://127.0.0.1", "HTTP://127.0.0.1", "http://u@127.0.0.1", "http://u:p@127.0.0.1", "http://127.0.0.1:8080/",
		"http://127.0.0.1:99999999999999999999", "http://127.0.0.1:+80", "http:127.0.0.1", "http:/127.0.0.1",
		"http://127.0.0.1\\", "http://127.0.0.1'", "http://127.0.0.1\"", "http://127.0.0.1 ", "http://\u00e9",
		"http://127.0.0.1%2e", "http://%3127.0.0.1", "http://localhost:" + strings.Repeat("1", 100),
		"http://localhost:" + strings.Repeat("1", 200), "http://127.0.0.1:8080:80", "http://[::1]:080",
	}
	var out []protoTokensOrigin
	for _, o := range origins {
		out = append(out, protoTokensOrigin{Origin: o, Loopback: login.ValidTempWebOrigin(o, true), Hosted: login.ValidTempWebOrigin(o, false)})
	}
	return out
}

func protoTokensTempWebLines() []protoTokensTempWeb {
	base := protoTokensTempWeb{
		Name: "valid", Mesh: "mmmmmmmmmmmmmmmmmmmmmmmmmm", Self: "ssssssssssssssssssssssssss", SessionID: "sess_ion-1",
		NoisePub: ident.B64.EncodeToString(protoTokensKey("web noise")), Origin: "http://localhost:5173",
		ExpiresAtMs: 1797000000000, IdleTimeoutMs: 900000, ApproverPhoneID: "pppppppppppppppppppppppppp", Service: "goat",
	}
	cases := []protoTokensTempWeb{base}
	add := func(name string, f func(*protoTokensTempWeb)) {
		c := base
		c.Name = name
		f(&c)
		cases = append(cases, c)
	}
	add("hosted origin", func(c *protoTokensTempWeb) { c.Origin = "https://app.trygoat.ai" })
	add("nightly origin", func(c *protoTokensTempWeb) { c.Origin = "https://nightly.app.trygoat.ai" })
	add("ipv6 origin", func(c *protoTokensTempWeb) { c.Origin = "http://[::1]:8080" })
	add("bad origin", func(c *protoTokensTempWeb) { c.Origin = "https://evil.example" })
	add("origin slash", func(c *protoTokensTempWeb) { c.Origin = "http://localhost:5173/" })
	add("session 64", func(c *protoTokensTempWeb) { c.SessionID = strings.Repeat("A", 64) })
	add("session 65", func(c *protoTokensTempWeb) { c.SessionID = strings.Repeat("A", 65) })
	add("session empty", func(c *protoTokensTempWeb) { c.SessionID = "" })
	add("session dot", func(c *protoTokensTempWeb) { c.SessionID = "a.b" })
	add("session quote", func(c *protoTokensTempWeb) { c.SessionID = "a\"b" })
	add("key padded", func(c *protoTokensTempWeb) { c.NoisePub += "=" })
	add("key short", func(c *protoTokensTempWeb) { c.NoisePub = c.NoisePub[:42] })
	add("key trailing bits", func(c *protoTokensTempWeb) { c.NoisePub = protoTokensFlip(c.NoisePub) })
	add("expires 0", func(c *protoTokensTempWeb) { c.ExpiresAtMs = 0 })
	add("idle 0", func(c *protoTokensTempWeb) { c.IdleTimeoutMs = 0 })
	add("expires max safe", func(c *protoTokensTempWeb) { c.ExpiresAtMs = 1<<53 - 1 })
	add("expires over max safe", func(c *protoTokensTempWeb) { c.ExpiresAtMs = 1 << 53 })
	add("idle over max safe", func(c *protoTokensTempWeb) { c.IdleTimeoutMs = 1<<64 - 1 })
	add("approver upper", func(c *protoTokensTempWeb) { c.ApproverPhoneID = strings.ToUpper(c.ApproverPhoneID) })
	add("approver short", func(c *protoTokensTempWeb) { c.ApproverPhoneID = c.ApproverPhoneID[:25] })
	add("mesh bad", func(c *protoTokensTempWeb) { c.Mesh = "m" })
	add("self bad", func(c *protoTokensTempWeb) { c.Self = "ssssssssssssssssssssssssS1" })
	add("service pen", func(c *protoTokensTempWeb) { c.Service = "pen" })
	add("service upper", func(c *protoTokensTempWeb) { c.Service = "Goat" })
	for i := range cases {
		c := &cases[i]
		line, err := protoTokensTempWebLine(c.Mesh, c.Self, c.SessionID, c.NoisePub, c.Origin, c.ExpiresAtMs, c.IdleTimeoutMs, c.ApproverPhoneID, c.Service)
		if err == nil {
			c.Line = string(line)
		}
	}
	return cases
}

func TestProtoTokens(t *testing.T) {
	f := protoTokensFile{Schema: "pen-proto-tokens/1", UnicodeVersion: unicode.Version, PairRelay: protoTokensPairRelay, Folds: map[string][]rune{}}
	for r := rune(0); r <= unicode.MaxRune; r++ {
		if l := unicode.ToLower(r); l != r {
			f.Lower = append(f.Lower, [2]rune{r, l})
		}
	}
	for c := 'a'; c <= 'z'; c++ {
		orbit := []rune{}
		for r := unicode.SimpleFold(c); r != c; r = unicode.SimpleFold(r) {
			if r >= utf8.RuneSelf {
				orbit = append(orbit, r)
			}
		}
		f.Folds[string(c)] = orbit
	}
	for _, raw := range protoTokensURLStrings() {
		f.URLs = append(f.URLs, protoTokensURLCase(raw))
	}
	f.Tokens = protoTokensTokens()
	f.Subjects = protoTokensSubjects()
	f.MintIDs = protoTokensMintIDs()
	f.TempWebOrigins = protoTokensOrigins()
	f.TempWebLines = protoTokensTempWebLines()
	if len(f.URLs) < 200 || len(f.Tokens) < 100 {
		t.Fatalf("corpus too small: %d URLs, %d tokens", len(f.URLs), len(f.Tokens))
	}
	if f.TempWebLines[0].Line == "" {
		t.Fatal("the valid temp web line was refused")
	}
	protoCoreFileMasked(t, "proto-tokens.json", f, protoTokensToolchainMask)
}

// protoTokensToolchainMask removes what follows the running toolchain rather than goat2-pen's: the Unicode version and
// lowercase table, and every URL and token whose result depends on url.parseHost rules later Go changed (a '[' after the
// start of the host, two or more colons outside brackets).
func protoTokensToolchainMask(m map[string]any) int {
	n := 0
	if l, ok := m["lower"].([]any); ok {
		n += len(l)
	}
	delete(m, "lower")
	delete(m, "unicodeVersion")
	keep := func(key string, sensitive func(map[string]any) bool) {
		list, _ := m[key].([]any)
		var kept []any
		for _, e := range list {
			if entry, ok := e.(map[string]any); ok && sensitive(entry) {
				n++
				continue
			}
			kept = append(kept, e)
		}
		m[key] = kept
	}
	keep("urls", func(e map[string]any) bool {
		raw, err := hex.DecodeString(fmt.Sprint(e["url"]))
		return err == nil && protoTokensHostRuleSensitive(raw)
	})
	keep("tokens", func(e map[string]any) bool {
		token := fmt.Sprint(e["token"])
		for _, prefix := range []string{"goat2pen1_", "goat2devpen1_"} {
			rest, ok := strings.CutPrefix(strings.TrimSpace(token), prefix)
			if !ok {
				continue
			}
			b, err := base64.RawURLEncoding.DecodeString(rest)
			if err != nil || len(b) < 98 {
				return false
			}
			for _, relay := range bytes.Split(b[97:], []byte{'\n'}) {
				if protoTokensHostRuleSensitive(relay) {
					return true
				}
			}
		}
		return false
	})
	return n
}

// protoTokensHostRuleSensitive reports a URL whose host has a '[' after its start or two colons outside brackets:
// url.parseHost of Go 1.26.0 and of later Go disagree on those.
func protoTokensHostRuleSensitive(raw []byte) bool {
	s := string(raw)
	i := strings.Index(s, "://")
	if i < 0 {
		return false
	}
	auth := s[i+3:]
	if j := strings.IndexAny(auth, "/?#"); j >= 0 {
		auth = auth[:j]
	}
	if j := strings.LastIndex(auth, "@"); j >= 0 {
		auth = auth[j+1:]
	}
	if k := strings.LastIndex(auth, "["); k >= 0 {
		return k > 0
	}
	return strings.Count(auth, ":") >= 2
}
