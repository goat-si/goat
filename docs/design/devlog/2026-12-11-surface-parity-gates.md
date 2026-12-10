# Surface parity gates (Rust host, Go Pen 2, Web/Desktop, Mobile)

## Goal

A pull request that changes one of GOAT 2's four runtimes (Rust host, Go Pen 2, Electron/Web, Expo Mobile) and lets
another drift fails fast CI with a checklist, while today's `origin/goat2` passes cleanly. Five mechanical gates behind
one command (`pnpm check:parity`, `scripts/check-surface-parity.ts`), run in Repo Hygiene with Node built-ins only.

## Baseline & Audit Evidence

Baseline `origin/goat2` fb05160720 (2026-12-11), rebased onto 613edc4b4b the same day.

- Observed: `scripts/check-ratchets.ts` guards `@goat2/client` purity and host-client size
  (`scripts/lib/ratchet-client-core.ts`); `@goat2/client/testing/coreParity` runs shared scenarios through each
  surface's folds. Nothing stopped a shared constant from being declared again in an app, a wire operation from
  shipping on one surface only, a host rule from changing without its client mirror, or a contract switch from
  swallowing a new variant in `default:`.
- Observed: Repo Hygiene has no `pnpm install` and checked out at depth 1; `Detect changed areas` reads PR diffs as
  `HEAD^1..HEAD` with `fetch-depth: 2`. `scripts/check-discipline.ts` runs only from `scripts/lane-merge.sh`. The Pen
  (Go) jobs run only with `ci:pen` or in full CI; Fast Rust check runs `cargo check`, no tests.
- Observed forks (rg on the baseline): the 32 KiB large-paste threshold in
  `apps/web/src/v1/seam/goat2/composer/largePaste.ts` and `packages/v1/client-runtime/src/textPaste.ts`;
  `utf8ByteLength` re-implemented in `largePaste.ts` and `apps/desktop/src/preview/Downloads.ts` (two
  `device/stream.ts` files declare a same-named per-code-point helper); `resolveAssetUrl` in
  `packages/v1/client-runtime/src/state/assets.ts` and the web's seam copy (they differ on purpose: the GOAT 2 host
  serves assets at its own origin); `isAbsolutePath`/`isWindowsAbsolutePath` in
  `apps/web/src/v1/seam/goat2/pathLinkTarget.ts` and `apps/mobile/src/features/files/filePath.ts` beside
  `@goat2/client`'s `shared/path.ts` (moved there by #5086) and the host's `is_absolute_media_path`
  (`crates/goat2-host-assets/src/assets/thread_media.rs`).
- Observed (gate output on 613edc4b4b): of 291 `ClientFrame` and 69 `HostFrame` operations, 88 surface slots have
  no implementation a surface reaches; e.g. `measure_storage` is sent by `HostClient.measureStorage`, which no web or
  phone code calls. Four operations (`list_bot_proposals`, `resolve_bot_proposal`, `list_bot_work`,
  `watch_thread_pull_request`) are reached by no client at all.
- Observed red, then fixed (golden fixture below): `decodePhoneHello` in `packages/goat2-client/src/wire.ts` says it
  mirrors the host's serde rules, but accepted more than 256 capabilities and control characters in `hostVersion` or
  a capability (refused by the host's `MeshHello` reader, `crates/goat2-contracts/src/machine.rs`, which checks before
  trimming) and returned capabilities untrimmed.
- Observed: five of the thirteen Pen vectors copied into `packages/v1/pen-protocol/vectors/` (mesh, service,
  servicepair, session, token) are signed with GOAT 1's unprefixed labels (`pen/1` prologues, `pen1_` tokens), so the
  TypeScript tests that read them check a different channel than Go's `pen/protocol/vectors/`; the other eight are
  byte-identical. Only `noise.test.ts` also reads Go's `session.json` directly.
- Observed: the phone's secure store accepts only canonical node ids (`apps/mobile/src/connection/penSecureItems.ts`,
  last character in `[aeimquy4]`); Go `ident.ValidNodeID`, the Rust phone id rule and `@goat2/client` accept any 26
  lowercase base32 characters. Every minted id is canonical, so this lane records it and leaves the phone as it is.
- Observed: `go test` serves a cached pass after a fixture outside the Pen module changes (three runs, the third with a
  flipped vector, all `(cached)`).

## Decisions

- One manifest, `scripts/surface-parity.json`, one section per gate, every exception with its reason; pure checks in
  `scripts/lib/surface-parity.ts`, I/O in `scripts/check-surface-parity.ts`. Node built-ins only (no TypeScript
  compiler), so Repo Hygiene runs it without `pnpm install` in about 1.5 s.
- Gate 1, shared core: named symbols have one owner in `@goat2/client`; any other declaration under
  `apps/{web,desktop,mobile}/src`, `packages/v1/{client-runtime,shared}/src` fails unless the file imports the
  symbol from `@goat2/client` (a same-named delegating wrapper). Entries without a home yet (`owner: null`, the paste
  threshold, asset URL resolution) freeze their copies. Pre-existing forks sit in a baseline that only shrinks (a
  vanished fork is a note, never a failure, so sibling PRs that remove one stay green).
- Gate 2, capabilities: operations are the top-level members of the generated `ClientFrame` and `HostFrame` unions
  (parser checked against the TypeScript compiler: 291 and 69, equal; an untagged member fails closed). A surface has
  evidence when its own value code names the operation (comments, type aliases and interfaces stripped), or when
  `@goat2/client` code it reaches names it: each literal belongs to its nearest enclosing declaration, and a surface
  reaches the declarations its code names plus everything those name in turn. Without evidence a slot needs
  `na:<reason>` or `tracked:#<issue>`; the 88 gaps found at the baseline are `tracked:baseline` under a ceiling that
  only goes down. Desktop, web and hosted all read `apps/web/src` (desktop adds `apps/desktop/src`), mobile reads
  `apps/mobile/src` and `packages/v1/client-runtime/src`; the web's fake host is excluded.
- Gate 3, paired diff: five domains (`wire-frames`, `phone-wire-rules`, `media-path-rules`, `large-paste-policy`,
  `asset-url-resolution`). A member changes when a non-comment line changes inside one of its `scopes` (declarations
  measured on the new file, with Rust lifetimes and char literals handled) or matches its `focus`; a domain is
  satisfied by a change on another surface, and golden vectors are their own surface, so a decoder change plus a new
  vector passes. The shared core triggers too (review round 1). A `Parity-Waiver: <domain>: <reason>` line counts
  from commit messages, the PR description (`PARITY_PR_BODY`) and comment lines of production sources, never from
  tests or docs. CI deepens the checkout by the PR's commit count so every commit message is read.
- Gate 4, golden registry: every JSON file under `packages/goat2-client/fixtures/golden/` and `pen/protocol/vectors/`
  is listed with the tests that read it (each must still name the file); `goat2-golden/1` files need two runtimes, a
  domain equal to the file name and uniquely named vectors; copies are `identical` or `variant: <reason>`. Go reads a
  byte-identical copy in `pen/internal/ident/testdata/` so its test cache sees changes.
- Gate 5, exhaustive switches: `assertNever` (throws) and `exhaustiveDefault` (compile-time exhaustive, runtime
  fallback for values a newer build sent) in `packages/goat2-client/src/exhaustive.ts`. A switch marked
  `// parity:exhaustive <Union>` on its own line must end in one of them; listed sites (`deriveThread` `toolStep` over
  known turn items, `sanitizeSendTraceEvent`, terminal needs-you `qualify`) must keep their marker. Open contract enums
  (`(string & {})`) are not markable on purpose.
- `decodePhoneHello` follows the host's `MeshHello` reader, with one written exception: the phone still reads protocol
  version 0, so `acceptPhoneHello` can tell the person to update the host (`server_too_old`; the phone runtime's own
  test depends on it). A malformed `push` target is also still dropped instead of refusing the frame.
- CI: Repo Hygiene (checkout depth 2) runs the gate tests and the gate (paired diff on pull requests), and the Go golden
  test when a PR touches `pen/internal/ident` or the vectors; Fast Rust check runs the Rust golden test when
  `goat2-contracts`, the workspace or the vectors change; Fast TypeScript checks already run the `@goat2/client`
  suite that holds the TypeScript reader.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_surface_parity_gates` | surface parity lane | gates, manifest, golden vectors, exhaustive helpers, CI | code 77ff3a5879 on 613edc4b4b (2026-12-11) |

## Verification Proofs

Observed on 2026-12-11, base `origin/goat2` 613edc4b4b, code tree of 77ff3a5879 (the pushed head differs from it
only in this section):

- `node scripts/check-surface-parity.ts`, `--no-diff` and the CI form `--base HEAD^1 --head HEAD` -> 0 findings,
  about 1.7 s (360 operations x 4 surfaces, 88 tracked:baseline, 12 baseline forks, 16 vector files, 3 sites).
- `node --test scripts/check-surface-parity.test.ts` -> 24 passed (each gate red on synthetic drift, green on clean
  input; the paired diff also against a throw-away git history).
- Real-tree drift probes (made, checked, restored): a forked `RECONNECT_MAX_DELAY_MS` in `apps/web`, a new
  `ClientFrame` member, a web-only paste threshold change (and green with a waiver), a drifted copy of
  `relay.json`, a swallowing `default:` in `deriveThread`, a deleted `valid_id26`, an edit inside
  `clean_mesh_text` -> each 1+ finding; a removed `case` in `toolStep` -> TS2345 from `tsc`; a vector-only change
  with its Pen copy -> 0 findings.
- Golden vectors: a flipped `pen-node-id` vector fails Go (`go test -count=1`), Rust and Vitest; before the
  `wire.ts` fix the phone-hello vectors failed in Vitest on exactly the five drift cases.
- `pnpm --filter @goat2/client test` 1208 passed; web `coreParity` + `embeddedScriptTokens` 11 passed; mobile
  `coreParity` + `highlights.parity` + `penSocket` 32 passed; phone runtime `phoneHello`, `hermes`,
  `phoneSessionE2e` 12 passed.
- `cargo test -p goat2-contracts` 784 passed in 142 test binaries (0 `.dSYM`); `go vet` + `go test -count=1
  ./internal/ident/` ok; `gofmt -l` clean.
- `pnpm -r typecheck`, `pnpm check:ratchets`, `pnpm check:i18n`, `python3 scripts/v1-lift.py --check` (0 problems),
  `node scripts/check-discipline.ts origin/goat2 HEAD` (0 findings), `actionlint` 1.7.11 with shellcheck 0.10.0,
  `python3 scripts/check-workflow-pins.py`, `git diff --check` -> all pass.
- Independent review: three rounds (high effort); rounds 1 and 2 found P1s, all fixed with tests; round 3 PASS.

NOT RUN: the hosted Repo Hygiene, Fast TypeScript and Fast Rust jobs (they run on the pull request), the
`git fetch --deepen` of a real pull request ref, and full CI (`scripts/ci-full.sh`).

## Open Gaps

- 88 `tracked:baseline` capability slots and 12 baseline forks: each needs an owner decision (implement, move into
  `@goat2/client`, or classify `na:` with a reason). The gate prints a note when one closes.
- Known leniencies (review round 3, P3): any `.name` property access counts as reaching a shared declaration of that
  name; capability evidence is a string literal, so a reference that never runs still counts.
- The phone's canonical node id check and the GOAT 1 label variants of five Pen vectors are recorded, not changed
  (`packages/v1/` and `apps/mobile/src` product behavior are outside this lane).
