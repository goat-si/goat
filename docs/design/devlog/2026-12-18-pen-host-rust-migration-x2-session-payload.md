# Pen host Rust migration, X-2: `SessionPayload` carries `assertion` and `tempWebGrant`

## Goal

Run the PR that follows X-1 in [the Phase 0 blueprint](./2026-12-18-pen-host-rust-migration-phase0.md) ("Phase 2",
lines 508-512): add Go's two client credentials to message 1's payload in `goat2-pen-proto`, with Go's encoding,
decoding and mutual-exclusion rule, and update every exhaustive `SessionPayload` initializer. Lanes P2-G (account) and
P2-H (phones and browsers) build their admission on it.

Class: C4 (a wire schema shared by the phone and the node, and an admission rule for credentials). Base: `goat2` at
`bc2c9baf40` (#6306, P2-F).

## Go source (observed)

- `pen/internal/session/session.go:53-74`: `Payload` members in order `v`, `stream`, `port`, `invite`, `name`,
  `refusal`, `assertion` (`*login.Assertion`, `omitempty`), `tempWebGrant` (`*login.TempWebGrantV1`, `omitempty`),
  `pq`, `rekey`. `decodeLine` reads it with plain `encoding/json`.
- `pen/internal/login/login.go:272-304`: an assertion is written as `{"body":<b64url>,"sig":<b64url>}` and read with
  `strictjson` (exactly those members, once each, an object), raw base64url, a 64-byte signature, a body of at most 2048
  bytes, and the body read again with `strictjson` into `AssertionBody` (exact names, no unknown or repeated member, an
  object, no trailing data; a missing or `null` member keeps its zero value). Any failure fails the whole payload (4400).
- `pen/internal/login/qr_transcript.go:143-163`: `TempWebGrantV1`, read leniently (unknown members ignored, missing or
  `null` members zero, a repeated member's last value, a value of the wrong type an error); `browserLabel` and
  `ipRegion` are `omitempty`.
- `pen/internal/daemon/clients.go:160-163`: the mutual-exclusion rule is an admission rule. Both credentials decode;
  `admitClient` refuses a payload carrying both (plain 4401) before any other check, including the explained
  `unregistered` answer.
- No conformance vector carries a valid credential; `proto-responder.json` has three that Go cannot decode (cases 23 to
  25), which Rust took to admission before this change (P1-A-D3, `RUST_ANSWERS`).

## Decisions

1. **Types live in `login`, the field in `noise`.** `login::Assertion` gains Go's JSON form (`Serialize`,
   `Deserialize`), `login::TempWebGrantV1` is new, and `noise::SessionPayload` gains `assertion` and `temp_web_grant`
   (`tempWebGrant`) between `refusal` and `pq`, skipped when absent. A JSON `null` is absent, as in Go.
2. **Mutual exclusion stays an admission rule.** Rejecting both at decode would close 4400 where Go closes 4401.
   `SessionPayload::client_credential()` returns the one credential, none, or `ConflictingCredentials`; P2-D's
   no-registration answer (`goat2-pen-node` `sessions/desk.rs`) now refuses plainly on a conflict before the explained
   `unregistered`, as Go does. P2-G and P2-H call the same method.
3. **`AssertionBody` reads as Go's `strictjson` does.** The Go vectors showed two gaps in the existing reader: a missing
   or `null` member failed in Rust and is a zero value in Go, and an array body (`[1,"iss"]`) decoded in Rust (serde
   reads a struct from a sequence) and fails in Go. Both are fixed for every caller of `Assertion::parse_b64` (the
   phone's sign-in included); `Assertion::verify` then applies Go's checks to the values, as Go's `Verify` does after
   the same reading.
4. **Objects only; the grant is read member by member.** The assertion's `{body,sig}` reader takes a map only,
   refusing an unknown or repeated member. The grant's reader walks the members in order as Go does: an array fails, a
   wrong-typed value fails even when a later repeat is valid, `null` leaves the member as it was, a repeated member's
   last value wins, and an unknown member is skipped whatever its value (`1e999` included).
5. **Member names match exactly.** Go matches the grant's members case-insensitively; the rest of message 1 is read with
   exact names here (P1-A-D3), and so is the grant. A case-variant grant member (`GrantId`) is ignored and keeps its zero
   value, which admission refuses (fail closed); the case is pinned in `tests/proto_session_payload.rs`. Closing this,
   with the outer payload, is P1-A-D3's raw-payload work.
6. **Debug never shows a credential.** `SessionPayload`'s `Debug` shows each credential only as `<redacted>` (an assertion
   names the account's email); `Assertion` and `AssertionBody` show only the issuer, key id, times and provider, and
   `TempWebGrantV1` omits the session id, nonce and signature. An assertion's wire strings are held in `Zeroizing` from
   the moment they are read, also when the envelope is refused, and while written.
7. **Writing.** Rust writes what Go writes, byte for byte, for every Go-encoded vector. As before, Rust does not apply Go's
   escapes of `<`, `>`, `&`, U+2028 and U+2029; a phone or browser never writes them, the two grant cases are pinned
   (`GO_ESCAPES`), and P2-D never admits a grant through its length check (decision 8).
8. **P2-D's length check refuses every grant (review round 1).** `respond::canonical` proves a payload by its length:
   anything the decoder drops makes the line longer than the payload written back. A grant breaks that, since a missing
   grant member is written back as its zero value: a grant without `"v":0,` (6 bytes) plus a case-variant `,"V":2`
   (6 bytes, dropped here, read last and refused by Go at `session.go:503-504`) kept the length and admitted a member's
   TCP session Go closes 4400. `canonical` is now false for any payload with a grant, which is what every grant got
   before X-2 (dropped, so longer). An assertion is written back from what it read (both members required, strict
   base64url), so it keeps the proof. Client admission with grants (P2-H) needs the raw line.
9. **Inputs Go reads and Rust refuses are pinned (fail closed).** `RUST_REFUSES` in `tests/proto_session_payload.rs`:
   base64url with CR/LF or nonzero tail bits (Go's `RawURLEncoding` takes them, the shared `decode_b64url` refuses),
   `-0` as an integer (serde reads a float), a stray `}` after an assertion body (Go's `strictjson` stops at the
   object), and lone UTF-16 surrogate escapes (Go writes U+FFFD). Each closes 4400 where Go reaches admission.

## Go vectors

`crates/goat2-pen-proto/tests/vectors/session-payload-credentials.json` (73 cases: 5 encoded by Go, 68 decoded, 35 of
them rejected by Go) was written by Go itself without touching `pen/**`, through a test file added with
`go test -overlay` (the overlay maps `pen/internal/session/zz_gen_x2_test.go` to a scratch copy of the file below):

```sh
cd pen && go test -v -overlay <scratch>/overlay.json -run TestZZGenX2 -count=1 ./internal/session/
```

The JSON between `BEGIN-X2` and `END-X2` becomes the vector file's `cases` (one case per line, empty `input` dropped, `out`,
`assertion` and `tempWebGrant` only on accepted cases).

<details><summary>Generator (<code>zz_gen_x2_test.go</code>)</summary>

```go
package session

import (
	"bytes"
	"encoding/base64"
	"encoding/json"
	"fmt"
	"strings"
	"testing"

	"github.com/goat-si/goat/apps/pen/internal/login"
)

type genCase struct {
	Name         string `json:"name"`
	Input        string `json:"input"`
	Ok           bool   `json:"ok"`
	Out          string `json:"out,omitempty"`
	Assertion    bool   `json:"assertion"`
	TempWebGrant bool   `json:"tempWebGrant"`
}

func TestZZGenX2(t *testing.T) {
	b64 := base64.RawURLEncoding.EncodeToString
	k32 := func(c byte) string { return b64(bytes.Repeat([]byte{c}, 32)) }
	body := `{"v":1,"iss":"https://login.example","kid":"k1","sub":"s1","email":"a@example.com","signPub":"` + k32(1) + `","noisePub":"` + k32(2) + `","iat":1000,"exp":1600,"accountId":"acc1","provider":"google"}`
	sig := bytes.Repeat([]byte{7}, 64)
	var a login.Assertion
	if err := json.Unmarshal([]byte(`{"body":"`+b64([]byte(body))+`","sig":"`+b64(sig)+`"}`), &a); err != nil {
		t.Fatal(err)
	}
	g := &login.TempWebGrantV1{V: 1, GrantID: "g1", AccountID: "acc1", MeshID: "m1", TargetNodeID: "n1", SessionID: "s1", Nonce: "nn", Origin: "https://web.example", WebSignPub: k32(3), WebNoisePub: k32(4), Scope: login.TempWebScope, IssuedAtMs: 1700000000000, ExpiresAtMs: 1700000600000, IdleTimeoutMs: 300000, ApproverPhoneID: "p1", ApproverSignPub: k32(5), BrowserLabel: "Firefox on Linux", IPRegion: "KR", Sig: b64(sig)}
	g2 := *g
	g2.BrowserLabel, g2.IPRegion = "", ""
	var out []genCase
	enc := func(name string, p Payload) {
		b, err := EncodePayload(p)
		if err != nil {
			t.Fatal(err)
		}
		out = append(out, genCase{Name: "encode " + name, Ok: true, Out: string(b), Assertion: p.Assertion != nil, TempWebGrant: p.TempWebGrant != nil})
	}
	enc("assertion", Payload{V: 1, Stream: "service", Name: "goat2", Refusal: 1, Assertion: &a, PQ: "mlkem768"})
	enc("grant", Payload{V: 1, Stream: "service", Name: "goat2", TempWebGrant: g, PQ: "mlkem768", Rekey: 65536})
	enc("grant omitempty", Payload{V: 1, Stream: "service", Name: "goat2", TempWebGrant: &g2})
	enc("grant zero", Payload{V: 1, Stream: "service", Name: "goat2", TempWebGrant: &login.TempWebGrantV1{}})
	enc("both", Payload{V: 1, Stream: "service", Name: "goat2", Refusal: 1, Assertion: &a, TempWebGrant: g})
	dec := func(name, in string) {
		var p Payload
		c := genCase{Name: "decode " + name, Input: in}
		if err := json.Unmarshal([]byte(in), &p); err == nil {
			b, err := json.Marshal(p)
			if err != nil {
				t.Fatal(err)
			}
			b = append(b, 10)
			c.Ok, c.Out, c.Assertion, c.TempWebGrant = true, string(b), p.Assertion != nil, p.TempWebGrant != nil
		}
		out = append(out, c)
	}
	pre := `{"v":1,"stream":"service","name":"goat2",`
	ab, as := b64([]byte(body)), b64(sig)
	aj := func(body, sig string) string { return `{"body":"` + body + `","sig":"` + sig + `"}` }
	gj, _ := json.Marshal(g)
	for _, o := range append([]genCase(nil), out[:5]...) {
		dec(strings.TrimPrefix(o.Name, "encode "), strings.TrimSuffix(o.Out, "\n"))
	}
	dec("assertion null", pre+`"assertion":null}`)
	dec("grant null", pre+`"tempWebGrant":null}`)
	dec("both null", pre+`"assertion":null,"tempWebGrant":null}`)
	dec("assertion number", pre+`"assertion":5}`)
	dec("assertion string", pre+`"assertion":"x"}`)
	dec("assertion bad base64", pre+`"assertion":{"body":"!","sig":"!"}}`)
	dec("assertion extra member", pre+`"assertion":{"body":"`+ab+`","sig":"`+as+`","x":1}}`)
	dec("assertion case variant", pre+`"assertion":{"Body":"`+ab+`","sig":"`+as+`"}}`)
	dec("assertion duplicate body", pre+`"assertion":{"body":"`+ab+`","body":"`+ab+`","sig":"`+as+`"}}`)
	dec("assertion missing sig", pre+`"assertion":{"body":"`+ab+`"}}`)
	dec("assertion null body", pre+`"assertion":{"body":null,"sig":"`+as+`"}}`)
	dec("assertion sig 63", pre+`"assertion":`+aj(ab, b64(sig[:63]))+`}`)
	dec("assertion sig padded", pre+`"assertion":`+aj(ab, base64.URLEncoding.EncodeToString(sig))+`}`)
	dec("assertion sig std alphabet", pre+`"assertion":`+aj(ab, base64.RawStdEncoding.EncodeToString(bytes.Repeat([]byte{0xfb}, 64)))+`}`)
	dec("assertion body 2048", pre+`"assertion":`+aj(b64([]byte(`{"v":1,"iss":"`+strings.Repeat("i", 2048-len(`{"v":1,"iss":""}`))+`"}`)), as)+`}`)
	dec("assertion body 2049", pre+`"assertion":`+aj(b64([]byte(`{"v":1,"iss":"`+strings.Repeat("i", 2049-len(`{"v":1,"iss":""}`))+`"}`)), as)+`}`)
	dec("assertion body unknown member", pre+`"assertion":`+aj(b64([]byte(`{"v":1,"x":1}`)), as)+`}`)
	dec("assertion body case variant", pre+`"assertion":`+aj(b64([]byte(`{"V":1}`)), as)+`}`)
	dec("assertion body duplicate", pre+`"assertion":`+aj(b64([]byte(`{"v":1,"v":1}`)), as)+`}`)
	dec("assertion body trailing", pre+`"assertion":`+aj(b64([]byte(`{"v":1,"iss":"x"} {}`)), as)+`}`)
	dec("assertion body not json", pre+`"assertion":`+aj(b64([]byte(`nope`)), as)+`}`)
	dec("assertion body empty", pre+`"assertion":`+aj("", as)+`}`)
	dec("assertion body empty object", pre+`"assertion":`+aj(b64([]byte(`{}`)), as)+`}`)
	dec("assertion body null member", pre+`"assertion":`+aj(b64([]byte(`{"v":1,"email":null}`)), as)+`}`)
	dec("assertion body float iat", pre+`"assertion":`+aj(b64([]byte(`{"iat":1.5}`)), as)+`}`)
	dec("assertion body array", pre+`"assertion":`+aj(b64([]byte(`[]`)), as)+`}`)
	dec("assertion array", pre+`"assertion":[]}`)
	dec("assertion array members", pre+`"assertion":["`+ab+`","`+as+`"]}`)
	dec("assertion body array members", pre+`"assertion":`+aj(b64([]byte(`[1,"https://login.example"]`)), as)+`}`)
	dec("grant array members", pre+`"tempWebGrant":[1,"g1"]}`)
	dec("grant repeated member", pre+`"tempWebGrant":{"grantId":"a","grantId":"b"}}`)
	dec("grant case variant member", pre+`"tempWebGrant":{"GrantId":"x"}}`)
	tail := []byte(as)
	tail[len(tail)-1] = 'J'
	dec("assertion sig newline", pre+`"assertion":`+aj(ab, as[:40]+`\n`+as[40:])+`}`)
	dec("assertion sig nonzero tail bits", pre+`"assertion":`+aj(ab, string(tail))+`}`)
	dec("assertion body negative zero", pre+`"assertion":`+aj(b64([]byte(`{"v":1,"iat":-0}`)), as)+`}`)
	dec("assertion body trailing closer", pre+`"assertion":`+aj(b64([]byte(`{"v":1}}`)), as)+`}`)
	dec("assertion body lone surrogate", pre+`"assertion":`+aj(b64([]byte(`{"v":1,"email":"\ud800"}`)), as)+`}`)
	dec("grant repeated invalid then valid", pre+`"tempWebGrant":{"v":"x","v":1}}`)
	dec("grant repeated value then null", pre+`"tempWebGrant":{"grantId":"a","grantId":null}}`)
	dec("grant unknown huge number", pre+`"tempWebGrant":{"extra":1e999}}`)
	dec("grant unknown lone surrogate", pre+`"tempWebGrant":{"extra":"\ud800"}}`)
	dec("grant lone surrogate", pre+`"tempWebGrant":{"grantId":"\ud800"}}`)
	dec("grant negative zero uint", pre+`"tempWebGrant":{"issuedAtMs":-0}}`)
	dec("grant negative zero v", pre+`"tempWebGrant":{"v":-0}}`)
	dec("grant html", pre+`"tempWebGrant":{"browserLabel":"<a&b>"}}`)
	dec("grant line separator", pre+`"tempWebGrant":{"browserLabel":"a\u2028b"}}`)
	dec("grant string", pre+`"tempWebGrant":"x"}`)
	dec("grant array", pre+`"tempWebGrant":[]}`)
	dec("grant empty object", pre+`"tempWebGrant":{}}`)
	dec("grant unknown member", pre+`"tempWebGrant":{"v":1,"extra":{"a":[1,2]}}}`)
	dec("grant null members", pre+`"tempWebGrant":{"v":null,"grantId":null,"issuedAtMs":null,"browserLabel":null}}`)
	dec("grant negative uint", pre+`"tempWebGrant":{"issuedAtMs":-1}}`)
	dec("grant float uint", pre+`"tempWebGrant":{"issuedAtMs":1.5}}`)
	dec("grant exponent uint", pre+`"tempWebGrant":{"issuedAtMs":1e3}}`)
	dec("grant max uint", pre+`"tempWebGrant":{"expiresAtMs":18446744073709551615}}`)
	dec("grant over uint", pre+`"tempWebGrant":{"expiresAtMs":18446744073709551616}}`)
	dec("grant negative v", pre+`"tempWebGrant":{"v":-2}}`)
	dec("grant string v", pre+`"tempWebGrant":{"v":"1"}}`)
	dec("grant number string member", pre+`"tempWebGrant":{"grantId":5}}`)
	dec("grant bool member", pre+`"tempWebGrant":{"browserLabel":true}}`)
	dec("grant full reordered", pre+`"tempWebGrant":`+string(gj)+`,"pq":"mlkem768"}`)
	dec("both members", pre+`"assertion":`+aj(ab, as)+`,"tempWebGrant":`+string(gj)+`}`)
	dec("both with grant first", pre+`"tempWebGrant":{},"assertion":`+aj(ab, as)+`}`)
	res, _ := json.MarshalIndent(out, "", "  ")
	fmt.Println("BEGIN-X2")
	fmt.Println(string(res))
	fmt.Println("END-X2")
}
```

</details>

## Code review round 1 (Codex `gpt-6.3-astra`, high, default tier, on `2cee7cb64e`): 0 P0, 1 P1, all accepted

- P1, P2-D length check with a sparse grant: fixed by decision 8, with the reviewer's equal-length case as the
  regression test `a_sparse_grant_cannot_hide_a_dropped_member` (`goat2-pen-node` `sessions/respond.rs`), which
  failed on `2cee7cb64e` at its `!canonical` assertion.
- P2, grant reader lost an earlier invalid value and turned a trailing `null` into a zero: fixed by decision 4 (Go
  vectors `grant repeated invalid then valid`, `grant repeated value then null`, `grant unknown huge number`).
- P2, Go-only inputs (CR/LF and tail bits in base64url, `-0`, a stray `}`, lone surrogates, Go's write escapes): added to
  the Go vectors and pinned (decisions 7 and 9).
- P2, direct `Debug` of an assertion and envelope strings dropped before `Zeroizing` on an error: fixed by decision 6.
- P3, `responder/route.rs` module doc and decision 3 overstated: reworded.
- The reviewer confirmed the conflict ordering against `clients.go:160-163` and found no check of the phone's sign-in
  weakened relative to Go. What Go does that this slice does not: the live-registration, slot, grant and same-account
  admission of `clients.go:180-245`, which P2-G and P2-H own.

## Code review round 2 (same reviewer, on `ddaecf03f5`): 0 P0, 0 P1, approved

The reviewer checked that `canonical` excludes every decoded grant and that `accept.rs` turns such an admission into
4400, and that the assertion side of the length proof holds (both wire members must parse, and the signed bytes are
written back as strict unpadded base64url).

## Verification

Fail first: with only `tests/proto_responder.rs` changed (cases 23 to 25 removed from `RUST_ANSWERS`), the test failed on
`bc2c9baf40` (`payloads Rust answers and Go refuses`, left still listed raw 23, 24 and 25). The first implementation
then failed `rust_decodes_exactly_what_go_decodes` on `decode assertion body array` (Go rejects, Rust decoded), which
led to decision 3's object check.

Gates on the final tree (Linux, 2026-12-18):

- `cargo test --locked -p goat2-pen-proto -p goat2-mobile-transport -p goat2-client-ffi -p goat2-pen-node -p goat2-pen-cli`
  -> exit 0, 78 test binaries, 746 passed, 0 failed, 0 ignored; includes `tests/proto_session_payload.rs` (6 tests),
  `tests/proto_responder.rs` (1), `sessions::desk::tests::both_credentials_are_refused_before_the_unregistered_answer`
  and `sessions::respond::tests::a_sparse_grant_cannot_hide_a_dropped_member`.
- `cargo clippy --locked -p goat2-pen-proto -p goat2-mobile-transport -p goat2-client-ffi --all-targets -- -D warnings`
  -> exit 0; the same for `-p goat2-pen-node` -> exit 0.
- `cargo fmt --all -- --check` -> exit 0.
- `cargo metadata --format-version 1 --no-deps | python3 scripts/check-layers.py` and
  `python3 scripts/check-layers.py --manifests` -> `check-layers: ok, 73 crates, 0 without a layer, 0 layer violations`.
- `pnpm check:ratchets` -> exit 0, no `FAIL` row.
- `node scripts/check-discipline.ts bc2c9baf40 HEAD` -> `discipline: 0 finding(s)`; `git diff --check bc2c9baf40 HEAD` -> clean.

NOT RUN: the Go suites (`pen/**` is unchanged), Windows and macOS builds (no platform code changed).

## Open gaps

1. Case-variant member names (the grant's and the rest of message 1) stay with P1-A-D3's raw-payload work (decision 5).
2. Verifying a credential is P2-G's (assertion, Go `verifySameAccountClientAssertion`) and P2-H's (grant, Go
   `admitTempWeb`, with the transcript already in `goat2-host-mesh` `qr_crypto.rs`).
