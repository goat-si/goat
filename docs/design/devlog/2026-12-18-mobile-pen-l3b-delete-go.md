# Mobile Pen L3-B: Go Pen deleted from the phone

Lane L3-B of the mobile Go to Rust Pen plan (Phase 3), on `origin/goat2` 942a252e8b (after #6302 L3-A, #6252 L3-C).
Class C4: a native module, its build artifacts and a Go package are deleted, and release, CI and dev scripts change.
L3-A left `apps/mobile/modules/goat-pen` linked but unreachable at runtime, and L3-C moved every Go check of the Rust phone
transport into `pen/internal/phoneoracle`, so this lane is a deletion plus the cleanup of everything that named the
deleted code.

## Deleted

- `apps/mobile/modules/goat-pen/**` (68 files): the `@goat/mobile-pen-native` Expo module (`GoatPenModule`,
  `GoatPenAppleSignInModule`, `GoatPenStartupSubscriber` / `GoatPenStartupPackage`, `PenRelayStartup`, the gomobile
  `go/` bridge, `GoatPenNative.podspec`, `build-pen-mobile.sh`, its Vitest, Swift and JVM tests).
- `pen/mobile/**` (41 files), `conformance_direct_hints_test.go` included. `pen/internal/phoneoracle`,
  `pen/internal/interoptest`, `pen/conformance-vectors` and the `goat2-pen` binary are unchanged in behavior.
- `PenGoUse` (`goat-native-controls`, iOS and Android) with `GoatPenShell.goTransportUsed` / `goNativeEntries`, the
  JS `penShell.goNativeEntries` and `platform.ts` `reportPenGoUse` (`[pen-go-use]`): only the deleted Go module ever
  wrote that record.
- `withGoatPenRs.cjs`'s `GoatPenRsLinked` Info.plist key and `si.goat.pen.rs_linked` manifest meta-data: only the
  deleted Go startup hooks read them. The plugin still decides in required mode and strips an older exclude.
- The R8 keeps for the gomobile classes (`go.**`, `mobile.**`, `penbridge.**`) in `app.config.ts`.
- `@goat/mobile-pen-native` from `apps/mobile/package.json`; `pnpm install` removed exactly its 8 lockfile lines.

## Scripts and CI

- `scripts/android-build.sh`: no AAR build or cleanup, no `~/go/bin` on `PATH`; goat-pen-rs is still required.
- `scripts/mobile-testflight.ts`: `resolvePenChannel` and `assertGoatPenXcframework` removed, `PEN_CHANNEL` no
  longer set. The Rust Pen takes its channel from the bundle id (`GoatPenRsModule` `channel()`), so the variable had no
  reader left.
- `scripts/mobile-dev-client.ts` / `scripts/lib/mobile-dev-client.ts`: the `bind-pen` step, the Go source hash in the
  fingerprint (Android), the framework marker, the `pen` field of the status line and `PEN_CHANNEL` removed. The Go hash
  also covered the relay lists Rust embeds (`pen/internal/relays/*.txt`), so both platforms' keys now take goat-pen-rs's
  own source fingerprint (`link-state.cjs` `sourceFingerprint`: its crates, the relay lists, the toolchain); Expo's hash
  leaves the built Rust artifacts out. The status line keeps its schema name; `pen` and `inputs.pen` are gone and
  `inputs.penRs` is new.
- `scripts/lane-merge.sh`: the `pen/mobile` cross-build in `pen_gate` and the whole `goat_pen_gate` removed.
- `scripts/ci-select-rust-crates.py`, `.github/dependabot.yml` (gomod `/apps/mobile/modules/goat-pen/go`),
  `docs/operations/dependabot.md`, `docs/operations/landing-speed.md`, `docs/operations/mobile-testflight-goat2.md`,
  `docs/structure/40_deps.md`, `.agents/skills/test-goat-mobile/SKILL.md`,
  `.agents/skills/goat2/references/mobile-native-boundary.md`. No workflow under `.github/workflows` named the Go
  module or `pen/mobile`, so the Pen (Go) job and the goat-pen-rs checks are untouched.
- `.github/scripts/pr-evidence.cjs` keeps its `modules/*/go` exemption (`AGENTS.md` names it); only its comments and
  test fixtures stop naming the deleted module.

## Comments that cited the Go code

Rust (`goat2-mobile-transport`, `goat2-client-ffi`, `goat2-pen-proto`, `goat2-host-mesh`, `goat2-mesh`), the mobile
sources, `packages/client-runtime`, `packages/goat2-client`, `pen/README.md`, `pen/protocol/CONTRACT.md` (pointer
only), the conformance vectors README and `pen/internal` comments now cite `pen/internal/phoneoracle` where the code
moved there (identity, direct candidates, admission, sign-in, offline and sleep envelopes, dial), the Rust port, or the
deleted Go client by name where neither exists (socket, failback, MagicDNS, push, account room, media proxy, pool).
Historical records keep their citations: devlogs, `docs/PROVENANCE.md`, `docs/lanes/**`, `docs/backlog/**`,
`docs/parity/**` and design documents.

## Guard

`apps/mobile/src/pen-go-free.test.ts` scans every file under `apps/mobile` that git tracks or would add
(`git ls-files -co --exclude-standard`, so only ignored build output is skipped) and asserts: `apps/mobile/modules/goat-pen` and `pen/mobile` are absent and
`pen/internal/phoneoracle` is present; no dependency field of `apps/mobile/package.json` and no line of
`pnpm-lock.yaml` names the package; no scanned file (sources, tests, native modules, plugins, config) names `@goat/mobile-pen-native` as a module specifier (imports of any kind, `require`, `vi.mock`, manifests),
looks up `GoatPen` / `GoatPenAppleSignIn` or a lazy Go bridge; and no `.go` or `go.mod` ships under `apps/mobile`.
The guard and `startupModuleGraph.test.ts` are the only files allowed to name the package.
`pen/internal/phoneoracle` `TestTheOracleAndItsConsumersDoNotNeedThePhoneBindings` keeps the old import path out of the
Go build.

## Review

- 2026-12-18 Codex `gpt-6.3-astra` (high, default tier) code review round 1 at 2759c139f1: PASS, 0 P0 / 0 P1 / 2 P2 /
  2 P3, all fixed forward. P2: the dev-client cache key lost the relay lists the Go hash had covered (now the goat-pen-rs
  source fingerprint, with a test that a relay-list edit moves it); the guard skipped every directory named `build` or
  `bindings` (now the git file list; a `src/bindings/foo.go` fails it). P3: `directRoutes.ts` cites the Rust MagicDNS
  handling for names, and the socket refusal comments cite `penTransportBridge.ts` `buildRustPenOpenError`. The
  reviewer found no remaining build or runtime dependency on the deleted module, flags or shell functions, and no GOAT 1
  capability lost through this lane.

## Verification (this Mac, head of the lane)

See the PR body for the exact head SHA and every result. NOT RUN here: the Android Gradle build and Kotlin compile (no
Android SDK or JDK on this Mac), the iOS app build and Release Hermes simulator pairing (coordinator, lidge and the local
Mac), and the iOS Simulator typecheck step of `goat-native-controls/tests/swift/run.sh` (only Command Line Tools here;
the step fails the same way on the untouched base).
