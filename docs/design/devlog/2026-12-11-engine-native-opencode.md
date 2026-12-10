# Engine native Rust port: OpenCode (`goat2-engine-opencode`)

## Goal

OpenCode 1.x and 2.x run natively in Rust (`crates/goat2-engine-opencode`) with the same streaming, auth,
tool, approval, usage-limit, turn-usage, resume and cancel behavior as the `apps/engine-helper` OpenCode
engines, registered by `crates/goat2-host-engines` only when `GOAT2_OPENCODE_NATIVE=1`. The helper path stays
the default until the native driver is live-verified. Clean-room: ported from GOAT's own TypeScript and the
public OpenCode server API; `goat2-host-core`, `goat2-engine-cursor`, `goat2-engine-muse` and
`goat2-host-channels` are untouched.

## Baseline & Audit Evidence

- Baseline: `origin/goat2` `bba00f340e` (2026-12-11).
- Observed (wc -l): helper `engines/opencode/` 2,184 TS lines (session.ts 851), `engines/opencode2/` 3,180
  (session.ts 998), shared helper modules the engines import (items, failures, redact, usageLimitsCommon,
  textGeneration, catalog, toolImages, screenApproval, rejections, runtimeMode) 1,013. Driver side:
  `crates/goat2-engine-sdk/src/helper/` (factory.rs, session.rs, translator.rs) and `helper_redaction.rs`.
- Observed: the helper drives OpenCode through `@opencode-ai/sdk@1.15.13` (1.x, routes without `/api`, bus on
  `GET /event`) and `@opencode/client@2.0.28` (2.x, `/api/*`, bus on `GET /api/event`), pinned in
  `apps/engine-helper/package.json`. The published packages were unpacked into the lane scratch folder as the
  route and type reference.
- Reported (official docs, opencode.ai/docs/server and the OpenCode web docs, via web search 2026-12-11): HTTP
  Basic auth with user `opencode`; `OPENCODE_SERVER_PASSWORD` (1.x) and `OPENCODE_PASSWORD` (2.x); `/api/info`
  identifies a 2.x server; SSE streams send one JSON object per `data:` field. Aside is not installed on the
  lane host, so the docs were read through web search.
- Inferred from code: the host never calls `HelperFactory::probe_instance_with_catalog` (only the helper factory
  exposes it); every other path goes through `goat2_engine_api::EngineFactory`.

## Decisions

- Layer 0 crate depending on `goat2-contracts`, `goat2-engine-api`, `goat2-engine-sdk` and
  `goat2-secret-redaction`. `goat2-engine-sdk` is reused for `process::ChildProcess` (process group, nice +10,
  npm shims on Windows, host identity scrub, spawns inside `goat2_engine_api::spawn_guard`), `capabilities`,
  `catalog` and the helper event redactor; nothing there is copied.
- Seams (`src/seam.rs`): the generations keep the helper's event vocabulary (`Sink`, one method per helper
  event, items as JSON TurnItems the sink fills and validates) and session shape (`Backend`), so each TS file
  ports one-to-one and the driver-side bookkeeping (ordinals, steer ledger, usage-limit promotion, redaction)
  lives once in the core.
- `src/runtime/` (lead-written): `server.rs` owned/external server lifetime (free loopback port,
  `serve --hostname=127.0.0.1 --port=N`, announcement wait, three tries on address-in-use, strict
  `http://127.0.0.1:<port>` for 2.x, group kill on close or drop), `http.rs` (reqwest, Basic auth, no
  redirects, no system proxy, bounded bodies, errors that never print bodies), `sse.rs` (WHATWG parser).
- Switch: `GOAT2_OPENCODE_NATIVE` exactly `1`; anything else keeps the helper registration.

## Build slices

The first round ran on Terra (`gpt-6.1-terra`, high). Five Terra slices stopped after a few helper modules (and one
on a 429), so the lead wrote the core itself and the three state-machine slices ran on Claude Opus 5.5 (high), as
AGENTS.md allows when Terra cannot do the job. Each slice keeps its own devlog.

| Slice | Owns | Devlog |
|---|---|---|
| common (Terra) | `src/common/`: items, failures, usage-limits common, text-generation common, catalog fields, tool images, screen approval, runtime mode | this file |
| core (lead) | `src/{factory,sink,session,select}.rs`, `src/runtime/`, the `goat2-engine-sdk` redactor and capability exports, `goat2-host-engines` wiring | this file |
| v1-io (Terra) | `src/v1/{server,probe,catalog,text_generation,usage_limits,config,turn_usage}.rs` | [v1io](./2026-12-11-engine-native-opencode-v1io.md) |
| v1-session (Opus) | `src/v1/session/`, permissions, project, redact, attachments, goat MCP | [v1-session](./2026-12-11-opencode-v1-session.md) |
| v2-io (Terra, then Opus) | `src/v2/{runtime,probe,text_generation,usage_limits,sdk_call,collate}.rs` | [v2-io](./2026-12-11-opencode-v2-io.md) |
| v2-session (Opus) | `src/v2/session/`, events, goat entry, project, attachments, capabilities, timing | [v2-session](./2026-12-11-opencode-v2-session.md) |

## Decisions (integration)

- Generation is picked the way the helper's `opencode/index.ts` did: an external server identifies itself
  (`/api/info`, then `/global/health`), else `<binary> --version`; a local selection failure probes as 1.x (so
  installed/missing stays classified), an external one maps to the helper's fixed external failure texts.
- The 2.x owned-server announcement accepts `server listening on <url>` as well as the `opencode `-prefixed form.
  Observed live: OpenCode 2.0.28 prints the unprefixed form, so the helper's `opencode2/runtime.ts:135` pattern
  could never start a real owned 2.x server (GOAT 1's `openCodeServerUrl.ts:3` matched both). The URL must still be
  exactly `http://127.0.0.1:<port>` of that launch.
- The SSE reader drains on a background task and counts the 2.x 45 s silence bound from raw bytes, keep-alives
  included (the helper's `onActivity` timer), whether or not the session is reading.
- `goat2-engine-sdk` exports `helper_redaction` (the helper redactor, reused for native events), and
  `capabilities::opencode()` / `opencode2()`. Nothing there is copied.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `goat2_opencode_native` | lead | integration, PR head | see the PR head (review fixes after `2051890370`) |
| `goat2_opencode_native_{common,core,v1,v1io,v1session,v2,v2io,v2session}` | slices | merged into the PR head | merged |

## Verification Proofs (on `2051890370`, lidge, 2026-12-11)

- `cargo test -p goat2-engine-opencode -p goat2-engine-sdk -p goat2-host-engines`: all passed (opencode 462, sdk and
  host-engines suites 0 failed), including `engine::sdk` switch tests (off = unchanged registration; on = native
  opencode with or without the helper).
- `cargo clippy -p goat2-engine-opencode -p goat2-engine-sdk -p goat2-host-engines --all-targets -- -D warnings`: exit 0.
- `cargo fmt --all -- --check`: exit 0. `python3 scripts/check-layers.py --manifests`: ok, 50 crates, 0 violations.
- `pnpm check:ratchets`: exit 0. `pnpm check:parity`: 0 findings.
  `node scripts/check-discipline.ts $(git merge-base origin/goat2 HEAD) HEAD`: 0 findings.
- Load: `cargo test -p goat2-engine-opencode` 10/10 with `RUST_TEST_THREADS=4` and busy loops on all 16 cores.
- Live, ignored test `tests/live_opencode.rs` in scratch XDG folders (the person's OpenCode data untouched):
  OpenCode 1.19.6 probe Ready (12 models), owned server in its own process group, one turn streamed `pong` and
  finished Done with token usage, group gone after shutdown; OpenCode 2.0.28 (`@opencode/cli`, lane scratch) the
  same: probe Ready (12 models), a turn streamed `pong` and finished Done, no process left.
  `tests/live_opencode2_io.rs`: 2.0.28 probe Ready and `generate_text` -> `{"word":"pong"}`.
- Production files have no `unwrap()`/`expect()`/`unreachable!`/`panic!`; the largest `.rs` file is 981 lines.

NOT RUN: Windows and macOS builds and tests (the fake-child tests are `cfg(unix)`; CI's cross-check covers the
Windows build); a live external (`serverUrl`) server; a live approval/question round trip against a real model.

## Review (Terra `gpt-6.1-terra` high, two rounds)

- Round 1 on `2051890370`: P1 a late abandoned memory-bearing goat-entry write could restore memory after a
  successful withdrawal; P1 a v1 session was handed out without a live event stream; P2 native goals advertised
  without `goal_control`; P2 Debug printed whole server URLs. Fixed in `9f6bbe6b87`: the withdrawal rewrites and
  then fails closed (the host stops the session, which closes an owned server); a failed first `/event` subscription
  fails the start; `supportsNativeGoals` stays false until goal control exists (`v2/capabilities.rs`
  `GOAL_CONTROL_IMPLEMENTED`); Debug prints URL origins only.
- Round 2 on `9f6bbe6b87`: P1 a goat-entry write lost in transport was counted as answered; P1 a v1 stream dropped
  mid-session reconnected blind (1.x sends no event ids, so events in the gap were lost). Fixed in `183eee9f92`:
  only a server answer settles a write; a v1 stream that fails or ends after the start breaks the session and the
  next start resumes and reconciles. Each fix has a regression test shown failing without it.
- Round 2 also flagged the external-server case below; no further review round (AGENTS.md: at most two).

## Open Gaps

1. Known limitation, external `serverUrl` only: OpenCode 2's instructions entry API (through 2.5.1, confirmed by the
   coordinator's protocol check) is an unconditional upsert with no precondition or cancel, and DELETE is a soft delete
   the next PUT undoes. A memory-bearing write the client abandoned can therefore land after a withdrawal. The driver
   fails closed (rewrite, then an error that stops the GOAT session), but it cannot stop an external server, whose own
   background work may read the restored entry until the next GOAT start rewrites it. The helper and GOAT 1 have the
   same window. Owned servers are covered (closed with the session).
2. Native goals for OpenCode >= 2.2.1: read `POST /api/rpc/opencode.goal/get`, project `rpc.opencode.goal.changed`
   events, drive changes with `/goal` commands (GOAT 1 `provider-opencode/src/server/v2/adapter.ts:209-376`); then
   set `GOAL_CONTROL_IMPLEMENTED`. The helper advertised the flag without implementing it.
3. The switch stays opt-in (`GOAT2_OPENCODE_NATIVE=1`) until a Dev-app run with real threads; then the helper OpenCode
   engines can be retired in a follow-up.
4. Parity differences recorded by the slices: one v1 admission scenario relies on JS event-loop ordering and is
   covered differently; malformed 1.x bus events end the session at once; a 2.x web preview cut inside a surrogate
   pair reports a fixed error.

## v1-session slice (`goat2_opencode_native_v1session`)

- Ported `engines/opencode/session.ts` to `src/v1/session/` (`start` create/resume, `route` bus events, `turns`
  admission/steer/continuations, `finish` turn ends, `requests` approvals/questions/detached children,
  `control` stream/interrupt/shutdown), plus `permissions.ts`, `project.ts` and `redact.ts`; `v1::start` opens
  the server through `v1::server::open` with `MemoryLimit::Own`. The TS single-thread model became one state lock
  never held across an await, serial numbers for the TS identity checks, and spawned tasks for `void` /
  `setImmediate`. The event stream keeps the pinned SDK's reconnect rule (3 s doubling to 30 s, `Last-Event-ID`).
- Decision: `HttpError::Interrupted` (a dropped connection after the request went out) is split from `Connect`
  (never reached the server), so a prompt lost mid-request stays uncertain as in `promptRejected`.
- Proof: `cargo test -p goat2-engine-opencode` 205 passed (v1 session scenarios against an axum OpenCode 1.x
  double ported from `test/fakes/opencode-sdk.ts`); the v1 session tests 20/20 under CPU load
  (`RUST_TEST_THREADS=4`, busy loops on all 16 cores, lidge); `cargo clippy -p goat2-engine-opencode --all-targets` has no
  finding in the v1 session files (remaining dead code belongs to the v2 slice); `check-layers --manifests` ok.
- Not ported (reason in `src/v1/session/tests/admission.rs`): `busy supersedes an uncertain steer's deferred idle callback`
  depends on JS microtask-before-`setImmediate` ordering; the re-check it guards is covered by another scenario.

NOT RUN: live OpenCode 1.x run of the native session; `cargo clippy -p goat2-host-engines` (untouched by this slice).
