# 2026-12-11 Regression audit, Wave 10

Range `36b2e56863c..adc8c9e2f44` on `goat2` (11 PRs): #5184 mobile terminal Hermes fix and multi-machine launcher,
#5179 `goat2-host-mcp-dispatch` (ADR S1+S2), #5191 Mobile-Opt-5 startup imports, #5190 Android `SecureWindowFlag.kt`,
#5189 12-ADE Bundle 2 (MCP `invalid_params` self-healing, native Codex/ACP fork, ACP HTTP/SSE MCP, forge `mergeProof`),
#5187 Media Studio, #5192 Mobile-Opt-6 LegendList, #5193 Pen `penPath` and `awaitingReply` handover, #5194 Mobile-Opt-4A,
#5195 Mobile-Opt-4B, #5196 Cursor unified-Grok notice. Four read-only `gpt-6.1-terra` (high) slices plus a lead read of
the Media Studio host routes; a spot-check from another machine added three candidates. Every P0/P1 candidate was
checked against the source at `adc8c9e2f44` and the pre-PR code.

## Verdict

No proven P0/P1. The owner asked for four of the P2/P3 findings as one fix-forward PR (this branch).

## Fixed on this branch (fix-forward)

- **Library file route loaded the whole file for every request** (#5187, P2).
  `crates/goat2-host-ws/src/media_gen_library_http.rs` `file()` called `MediaLibrary::read_item` (up to 100 MB for
  a video) and then copied the range out of it; the Media page gallery renders every video tile with
  `preload="metadata"`. Now `MediaLibrary::open_item` opens the file through `inputs::open_bounded_file` (the
  anchored, link-refusing walk and size bound `read_item` used, split out of `read_bounded_file`), checks its first
  bytes against the item kind, and the route seeks to the range start and streams the range in 64 KiB chunks.
  Thumbnails stay in memory. RED first: `library_video_range_reads_only_the_requested_bytes` loaded 4194304 bytes
  for a 1 KiB range of a 4 MiB video before the fix.
- **File answers without `nosniff`/sandbox and with an unquoted file name** (#5187, P3). Every 200/206/416 answer now
  carries `X-Content-Type-Options: nosniff` and `Content-Security-Policy: default-src 'none'; sandbox`, and the
  Content-Disposition name keeps only `[A-Za-z0-9._-]`. Not exploitable before (the name is host-made and the type
  comes from a fixed media list). RED first: `library_file_is_served_with_nosniff_sandbox_and_a_safe_file_name`.
- **Unrecorded studio outputs left files behind** (#5187, P2). With 5000 starred items `MediaLibrary::record` refuses
  a new studio output, but `service_persist.rs` had already written its blob, and every retry wrote another one.
  `persist_output` now removes that blob when the record fails; `record` now errs only while the new item is not in
  the index (a failed removal of an evicted older item after the index write is logged). A retry still reuses the
  stashed output without a provider call. RED first: the end of `mock_http_openai_google_xai_end_to_end_and_idempotency`
  ("attempt 0 left a file behind").
- **ACP agents that speak HTTP and SSE got `/sse` servers as HTTP** (#5189, P2). `crates/goat2-engine-acp/src/mcp.rs`
  `external_http_servers` now checks `mcp_sse` with a `/sse` path before `mcp_http`. Not a regression (before #5189
  every user HTTP MCP server was skipped for ACP). RED first: `remote_admission_and_transport_negotiation`.

## Candidates checked and not P0/P1

| Candidate | Verdict | Why |
|---|---|---|
| Library evicts the oldest unstarred item past 5000 and deletes its studio file (`library.rs` `record`) | P2 (design) | Tested on purpose (`library_tests.rs`); thread-less generation is new in #5187; starred items stay; chat outputs keep their thread copy. A retention notice in the UI is a product follow-up. |
| Pen upgrade: a command issued between `adopt` and the relay lease closing fails as result unknown (`connectedLease.ts`) | P2 | The residual recorded in the Wave 9 devlog; a window of a few scheduler steps, narrower than before #5193 on desktop. Closing it needs an admission-and-drain handover on the wire. |
| ACP `/sse` ordering (spot-check) | P2 | Fixed above. |
| Library Range whole-file read (spot-check) | P2 | Fixed above: bounded per request, the browser opens at most 6 per host, chat video cards use the streaming asset route. |
| File headers and file name (spot-check) | P3 | Fixed above. |

## Other fix-forwards (P2)

- `crates/goat2-engine-cursor/src/unified.rs` the 5 s probe timeout leaves the `spawn_blocking` hash in
  `grok_probe_diag.rs` running; repeated probes on slow storage can pile up workers.
- `crates/goat2-engine-acp/src/mcp.rs` picks SSE from the `/sse` suffix alone; a streamable-HTTP-only server at such a
  path on an agent that speaks both now goes as SSE (explicit transport in the server config would remove the guess).
- The route's byte counter (`media_gen_library_http.rs`, test only) counts the bytes the streamed body reads; the
  16-byte type check in the blocking open is not counted.

## Clean

Slices A and D: MCP schema inliner budget and cycle guard, `mcp-dispatch` move (handlers wired, error mapping,
capability checks), Codex/ACP native fork, ACP HTTP/SSE admission (https or loopback http, no userinfo, no CR/LF
headers), forge `mergeProof` scanner; Mobile-Opt-5 lazy requires, Mobile-Opt-6 LegendList rows and lazy Android WebView,
terminal machine routing, Android `FLAG_SECURE` clear scheduling. Slice C: Mobile-Opt-4A/4B timers and off-screen
suppression. Media Studio routes: auth on list/update/delete/upload, 64-hex one-hour file capabilities per data dir,
id and extension checks, one lock per library and atomic index writes.

## Verification

- `cargo test -p goat2-host-media-gen -p goat2-host-ws -p goat2-engine-acp`: all passed on the final head (new tests
  RED before each fix).
- `cargo clippy -p goat2-host-media-gen -p goat2-host-ws -p goat2-engine-acp --all-targets -- -D warnings`,
  `cargo fmt --check` on the three crates, `cargo check -p goat2-host --all-targets`: clean.
- Terra (high) review of the fix commit: 0 P0/P1 (P2s listed above).

NOT RUN: video playback through the new streamed route in the desktop app, the hosted web and the phone (Pen HTTP);
`cargo test --workspace`; the full CI suite.
