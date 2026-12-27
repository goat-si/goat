# Web v1 debt: give the web-only shared modules an owner and delete the dead ones

## Goal

Lower three ceilings in `scripts/ratchets.json` by removing the debt they count: `v1-seam-pkg-v1-imports` (31),
`unwired-stub-placeholders` (11) and `host-client-lines` (91). No ceiling goes up and nothing a person sees changes.

Out of scope: Rust, native apps, new npm packages, and anything beyond import lines in `apps/web/src/browser/`,
`apps/web/src/artifacts/` and `apps/web/src/rightPanel/`, where other lanes work.

## Baseline & Audit Evidence

- Base `origin/goat2` `0715624813` (2026-12-27). Work class C3: package boundaries.
- Measured at `7444d9056c`: 31, 1 and 90. `host-core-src-lines` fails on the base (88062 / 88000). It counts Rust, and
  this change does not touch it.
- An import graph over every tracked JS and TS file shows `apps/web` as the only production consumer of the 23
  `@goat2/shared` modules the 31 seam files import. With what they import in turn, that is 62 files.
- 45 production files of `packages/shared` (3296 lines) have no consumer outside their own tests.
- The last placeholder is `crates/goat2-host-ws/src/ws/remote_panel/stream/unary.rs:98`. It matches the message an older
  remote host sends, so that the person is told to update that host. It stays
  ([2026-12-09 audit](./2026-12-09-unwired-stub-placeholders.md)).

## Decisions

### Homes

| Kind of module | New home |
|---|---|
| A one-line forwarder to `@goat2/client` | none: callers name the `@goat2/client` path |
| Logic that imports only `effect`, the contracts and `@goat2/client` | `packages/goat2-client/runtime/shared/` |
| Markdown, composer context and terminal output code that needs remark, rehype or `get-east-asian-width` | `apps/web/src/lib/` |
| A helper with one caller | next to that caller |
| No consumer | deleted with its tests |

### Rules

- Callers name the new path. No forwarder stays at the old one.
- Tests move with the code they cover. A test that covers only deleted code goes with it.
- A file over 1000 lines is split along the concerns it already has, because the lifted-file exemption does not follow it.
- An export only tests call, or that no caller has, is removed or made private.
- A seam entry leaves `apps/web/v1-lift-manifest.json` only when its file is gone. No file changes from seam to lifted.
- `packages/shared/src/artifactLinks.vectors.json` stays in place: Rust, Swift and Kotlin tests read it by path.
- `apps/web/src/host/client.ts` holds the `HostClient` class itself. Types and `newId` come from `@goat2/client`.

### Results

| Item | Before | After |
|---|---|---|
| `v1-seam-pkg-v1-imports` ceiling | 31 | 0 |
| `unwired-stub-placeholders` ceiling | 11 (measured 1) | 1 |
| `host-client-lines` ceiling | 91 (measured 90) | 71 |
| `packages/shared` package exports | 134 | 46 |

- The placeholder count was already 1 on the base. Only its ceiling moves here.
- `host-client-lines` falls because re-exports and one file go. No domain moves. What stays in `host/client/` is browser timers,
  storage and web copy, which `@goat2/client` may not import.
- Functions of `@goat2/client` that only the deleted modules called went too: `opencodexCompat`, `relayUrl`, `mobilePairingLink`,
  `goatBotNames`, `goatBotTemplates`, `dpopCommon`, and single functions of `path`, `htmlRender` and `mobileAppIdentity`. The parity pair of
  `dpopCommon` left `scripts/client-parity-pairs.json`, with its marker line in `cloud_auth/validator.rs`. It had no shared vector.
- The type checks two forwarders carried (contract types fit the client's fields) are now
  `packages/goat2-client/runtime/shared/contractFit.test.ts`.
- The regex scan scope (`scripts/lib/regex-linear-scan.ts`) and the entry isolation rule (`apps/web/entryIsolation.ts`) name the new folders,
  so the moved code stays guarded.
- `src/agents/WorkflowAgentFacts.tsx` (#7563) is added to the manifest. `check-web-flat` failed on `goat2` because Tailwind never generated its
  `gap-y-2`. The row gap it asks for now renders.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `refactor/anti-bloat-web-v1-debt` | anti-bloat web lane | this slice | verified at `68f557e148` (2026-12-27); the commit after it changes only this file |

## Verification Proofs

Run at `68f557e148` (`goat2` `0423c1fc18` merged in) with Node 26.12.1 on Linux.

| Check | Result |
|---|---|
| `pnpm check:ratchets` at `0c718419e5` | exit 0, no ceiling raised. `react-compiler-bailouts` 0, `use-render-phase-calls` 35 / 35 |
| Typecheck of web, client, shared, contracts, usage-model, pen-protocol and desktop at `0c718419e5` | exit 0 each |
| `check-web-flat.mjs` | passed |
| `check:frontend --changed`, `check:parity`, `check-client-parity-pairs`, `check:i18n`, `lint:oxlint` at `0c718419e5` | exit 0 each |
| `node scripts/check-discipline.ts origin/goat2 HEAD` at `0c718419e5` | 0 findings |
| `@goat2/client`, `@goat2/shared`, `@goat2/usage-model` tests | 4770, 491 and 59 passed |
| `@goat2/web` unit tests | 12952 passed, 3 skipped, 0 failed. `unit-compiled` project: 621 passed |
| Web production build and `check-entry-bundle.mjs` | passed |
| Built app opened with demo data in a browser | bot chat, thread view with Markdown and a thread chip, and command palette render |
| Plan audit (gpt-6.1-terra, xhigh) | FAIL with 2 P1, both resolved in the plan before the build |
| Independent review of `146b5f5985` (gpt-6.1-terra, xhigh) | 0 P0, 0 P1. One P2 (terminal output cases dropped with a dead helper), fixed in `772fc6d10f` |

- NOT RUN: Playwright browser suites (`browser`, `browser-perf`) and e2e.
- NOT RUN: `cargo test` and Clippy. The Rust change is one removed comment line, and the machine has no kache.
- NOT RUN: iOS and Android builds. No file they read moved.

## Open Gaps

- 46 exports of `packages/shared` remain, 18 of them one-line forwarders. Lifted files still import them, which this ratchet does not count.
