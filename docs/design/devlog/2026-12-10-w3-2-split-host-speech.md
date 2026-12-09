# PART_HOT W3-2: split goat2-host-speech relay.rs

## Goal
Bring every non-test file over 1,000 lines in `crates/goat2-host-speech/src` under 1,000 lines as
private submodules, with no behavior change, every public and crate item at its old path and the same
test names.

## Baseline & Audit Evidence
Baseline `origin/goat2` 90f815bf78. Observed non-test files over 1,000 lines: `speech/relay.rs` 2,360
(the only one). `speech/tests.rs` (3,572) is a test file, out of scope and unchanged. Observed: no
script, `include_str!`, `#[path]` or ratchet entry names `speech/relay.rs`; the file had no tracing
calls, so no log target moves.

## Decisions
- `relay/mod.rs` (415): constants, route state, auth helpers, routers, the client and server event types,
  the `pub(crate)` event queue helpers (kept here so `super::relay::{OutEventOutcome,
  try_enqueue_server_event}` in tests resolves without a test-only re-export) and `pub use` re-exports
  of the moved public items.
- `relay/http.rs` (458) status, models, catalog and model-action handlers, locale validation, PCM16
  extraction and bounded body reading; `relay/http_transcribe.rs` (422) the HTTP transcription
  endpoint (named so the module does not shadow the `transcribe_http` function);
  `relay/queue.rs` (178) the backpressure queue; `relay/session.rs` (756) the WebSocket upgrade,
  session and consumer; `relay/oneshot.rs` (243) one-shot transcription and WAV parsing.
- Private items that now cross files are `pub(super)`; `super::catalog` became `crate::speech::catalog`.
- `scripts/ratchets.json` untouched.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_w3-2-split-host-speech | W3-2 lane | this split | f59d980802 code, tip carries this entry (2026-12-10), pushed, PR not opened |

## Verification Proofs
On bb5b70667f (observed): `cargo test -p goat2-host-speech` 44 passed, 0 failed; `-- --list` gives the
same 44 test names as 90f815bf78. A multiset line comparison of the six new files against the original
showed only imports, module headers, `pub(super)`, rustfmt rewraps of four widened signatures and the
catalog path.
Gates run fresh on the branch tip that carries this entry (code identical to f59d980802): `cargo test -p goat2-host-speech`,
`cargo clippy -p goat2-host-speech --tests -- -D warnings`, `cargo check --workspace --all-targets --locked`,
`cargo fmt --all --check`, `pnpm check:ratchets`, `python3 scripts/v1-lift.py --check` and
`node scripts/check-discipline.ts <merge-base> HEAD`; results in the PR body.
Clippy on bb5b70667f caught one doc comment left behind at a cut (`ClientControlFrame`); f59d980802 moves it
back, and a check that every doc and attribute run precedes the same item as in the original (62 of 62) passed.
Review (reported, Codex gpt-6.1-terra xhigh): C-Gate PASS on bb5b70667f, no P0/P1/P2/P3; read-only, it did
not compile. The doc comment fix came after the review and is a one-line move.

## Open Gaps
- NOT RUN: macOS and Windows builds (only Linux here); full CI (`scripts/ci-full.sh`).
