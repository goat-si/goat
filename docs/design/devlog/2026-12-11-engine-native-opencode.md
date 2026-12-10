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

## Build slices (Terra `gpt-6.1-terra`, reasoningEffort high)

| Slice | Owns |
|---|---|
| common | `src/common/`: items, failures, redact, usage-limits common, text-generation common, catalog fields, tool images, screen approval, rejections, runtime mode |
| core | `src/{factory,sink,session,select}.rs`, `goat2-engine-sdk` redactor export, `goat2-host-engines` wiring + tests |
| v1 | `src/v1/`: every `engines/opencode/` file except the launcher and Windows binary code `runtime::server` covers |
| v2 | `src/v2/`: every `engines/opencode2/` file, including the stream reconnect and silence rules |

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `goat2_opencode_native` | lead | scaffold, integration, PR | see PR |

## Verification Proofs

- `cargo test -p goat2-engine-opencode` on the scaffold: 22 passed (runtime http/sse/server, switch).

NOT RUN: everything below until the slices land: clippy, check-layers, ratchets, parity, discipline, live
OpenCode 1.x/2.x run.

## Open Gaps

1. Slices common, core, v1, v2 (in flight).
2. Live verification against real `opencode` 1.x and 2.x before the switch can become the default.
