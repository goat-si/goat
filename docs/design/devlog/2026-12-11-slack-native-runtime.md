# Native Rust Slack runtime (slack_native)

## Goal
Serve every `slack/*` method the host sends to the Node engine-helper (`apps/engine-helper/src/slack/`) from Rust, in-process,
so the engine-helper's Slack half can be retired. Done = the native runtime answers, emits and ACKs exactly as the
TypeScript `SlackIpc` does, behind `GOAT2_SLACK_NATIVE=1`, with zero changes to `crates/goat2-host-core`.

## Baseline & Audit Evidence
- Baseline: `origin/goat2` `bba00f340e` (after #5093 B10-UX-5), 2026-12-11.
- Observed: `apps/engine-helper/src/slack/` holds 16 files (7,445 lines): Socket Mode sidecar (`socketBridge.ts`), ACK gate
  and chunked delivery (`handoff.ts`), Web API (`webApi.ts`, `messageApi.ts`, `agentApi.ts`, `toolsApi.ts`, `fileDownload.ts`),
  tier rate limiter (`rateLimiter.ts`), event/interaction routing and chunking (`routing.ts`, `agentRouting.ts`, `attachments.ts`),
  streams, manifest and the JSONL dispatcher (`ipc.ts`, 27 methods).
- Observed: the host reaches it only through `SlackTransport` (`crates/goat2-host-channels/src/slack_helper.rs`), built by
  `helper_factory_from_env` (`slack_bridge.rs`), which `goat2-host-core` calls once at install.

## Decisions
- Seam: a second `SlackTransport` implementation (`slack_native::NativeSlackTransport`) selected inside
  `helper_factory_from_env` when `GOAT2_SLACK_NATIVE` is `1`/`true`. Default stays the Node helper until the native path has run
  live; the native path needs no engine helper.
- Same contract, not a new one: params, answers, error frames (mapped through the existing `transport_error`), sidecar events
  and ACK rules are the helper's. A request runs on its own task, so a host timeout never cuts a post off half-sent
  (like a request left in the helper's hands).
- Tokens are taken out of the request params into `SecretToken` (`zeroize` on drop, redacted `Debug`, sensitive Bearer
  header); every outgoing string passes the helper's redaction patterns; network errors drop their URL.
- Hardening beyond the helper: per-request bounds (Web API 60 s, file hops 300 s, connect 15 s) where the helper had none.
- New dependency edges for `goat2-host-channels`: `reqwest`, `tokio-tungstenite` (rustls webpki roots), `zeroize` (already in the
  lockfile; `zeroize` added to workspace dependencies).

## Work
- Branch `goat2_slack_native`. Pure-logic modules (format/manifest, routing/attachments/agent routing) were ported by two
  Codex gpt-6.1-terra (xhigh) workers in their own worktrees and reviewed/merged by the lead; runtime, transport and tests by
  the lead.
- Review round 1 (Codex gpt-6.1-terra, high): 2 P1 fixed: (1) envelope dedup check/claim race across runtime threads
  (now one lock; regression test failed 2/3 runs on the old code, passes 10/10 now); (2) reqwest errors carried signed
  upload/file URLs (now `without_url`, with a test).

## Verification
- `cargo fmt --all --check`, `cargo clippy -p goat2-host-channels --all-targets -- -D warnings`: clean.
- `cargo test -p goat2-host-channels`: 148 passed, including 4 differential parity tests (`slack_native/tests/parity.rs`)
  that run the same scripted Slack conversations through the real TypeScript `SlackIpc` (Node, `parity_harness.ts`) and the
  native runtime against mock Slack servers and assert identical answers, errors, events, ACKs and Slack requests.
- `python3 scripts/check-layers.py --manifests`, `node scripts/check-discipline.ts origin/goat2 HEAD`, `pnpm check:ratchets`: see PR.
- NOT RUN: a live Slack workspace with `GOAT2_SLACK_NATIVE=1` in a packaged app; host-core suites (unchanged code); macOS/Windows runs.

## Open
- Flip the default after a live run; then delete `apps/engine-helper/src/slack/` and the parity harness with it.
