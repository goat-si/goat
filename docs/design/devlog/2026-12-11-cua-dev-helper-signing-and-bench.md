# Maintainer-portable Computer Use (Dev) signing, local cua-driver swap and benchmark

## Goal

Any maintainer, with their own Apple Development or Developer ID Application certificate, builds
*GOAT 2 Computer Use (Dev).app*, swaps in a locally built cua-driver and benchmarks before and after, while macOS keeps
one privacy (TCC) entry for the helper across rebuilds. CI and machines without a certificate keep working.
Guide: [computer-use-dev.md](../../operations/computer-use-dev.md).

## Baseline & Audit Evidence

Baseline: origin/goat2 66632c54ec3 (2026-12-11). Observed by reading code at that commit:

- scripts/build-computer-use-helper.sh auto-selected only a Developer ID Application identity of GOAT's own team (a
  hardcoded team literal) and otherwise signed ad-hoc; scripts/build-dev-app.sh and
  apps/desktop/scripts/sign-macos-ad-hoc.ts did the same for the app. An ad-hoc helper's designated requirement is its
  code hash, so every rebuild was a new privacy entry.
- crates/goat2-host-cua/src/cua/permissions/signature.rs (required_goat_requirement, evaluate_goat_identity) refused a
  Dev bundle signed by any team but GOAT's, so a maintainer's own certificate could not be used even when signing worked.
- The Swift helper's parent check (main.swift codeRefusal) is already relative to the helper's own team, and Dev
  helpers carry GOAT2ComputerUseAllowAnyParent; no Swift change was needed.
- There was no supported way to stage a local cua-driver in the helper, and no benchmark that runs through the helper.

## Decisions

- Dev identity auto-pick: Developer ID Application first, then Apple Development (or "Mac Developer"), any team,
  first by name then SHA-1; signs by SHA-1 so two certificates with one name are never ambiguous. Ad-hoc only on
  --ad-hoc, when no usable identity exists, or when the session cannot sign (one-line note). Explicit identities never
  fall back. One implementation in scripts/lib/mac-sign-identity.sh, sourced by both build scripts.
- Dev designated requirement: identifier plus anchor apple generic plus leaf subject.OU (team), without the
  certificate-kind fields, so a move between Apple Development and Developer ID in one team keeps the entry. The team is
  read from the first signature the build makes (an Apple Development name carries a personal ID, not the team).
- Host policy: a Dev bundle with any valid team is accepted and pinned with -R= to that team; a team-signed app runs
  only a helper of its own team (helper_team_matches_app, checked in bundled discovery and in verify_bundled_source).
  Release and Nightly remain pinned to GOAT_DEVELOPER_ID_TEAM. The release team is read from signature.rs by the
  scripts instead of a second literal.
- Local driver: Dev only; checked as Mach-O with the target arch and a "cua-driver <version>" answer; a version that is
  not the pinned one is allowed in the helper and bench with a note (a team-signed GOAT 2 (Dev) still requires the pin).
- Bench: scripts/bench-cua-dev.ts measures service and MCP latency and RSS through the helper app only, refuses raw
  driver paths and non-Dev bundle ids, and marks grant-gated metrics skipped. A Terra worker's first draft was rewritten
  in repo style; its second round stopped partway and was replaced.
- Left as is: scripts/release/mac-runner-preflight.sh and sign-macos-ad-hoc.ts keep their release-team defaults
  (release tooling); Dev builds now always pass them an explicit identity or --ad-hoc.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_cua-dev-signing-bench | cua dev signing lane | scripts, host policy, bench, docs | 3206e8db452 (2026-12-11), PR pending |

## Verification Proofs

On 3206e8db452 (macOS 27 arm64, no codesigning identity on this machine):

- bash scripts/test-mac-sign-identity.sh -> all passed (under /bin/bash 3.2 too).
- node --test scripts/bench-cua-dev.test.ts -> 7 pass, 0 fail; strict tsc on both files -> 0 errors.
- bash scripts/test-dev-app-signing-preflight.sh -> 52 ok, 5 FAIL; the same 5 fail on untouched origin/goat2 (Electron
  RunAsNode message drift and a /private/var path), 42 ok there.
- cargo test -p goat2-host-cua -> lib 797 passed then 1 failure in status tests (old wrong-team Dev case), fixed;
  permissions/helper/driver/status filters re-run green.
- Live: build-computer-use-helper.sh --channel dev --arch arm64 -> ad-hoc build in 44 s with the note; bench through
  it (10 iterations) and a --cua-driver hot-swap rebuild with a before/after compare both completed.
- shellcheck -x on every changed .sh -> clean.
- Team-signed live proof on a second Mac with a Developer ID Application certificate (exact commit 3206e8db452, scratch
  copy, cleaned up after): the dry run picked the certificate automatically; a pinned build and a `--cua-driver`
  rebuild both carried the same designated requirement (`identifier "si.goat.goat2.dev.computer-use" and anchor apple
  generic and certificate leaf[subject.OU] = <team>`) with different CDHashes; both passed `codesign --verify --strict
  --deep -R=<that requirement>` and the goat2-host requirement form; the driver binary carried the same team; the bench
  (`--skip-mcp`) ran through the team-signed app.
- Review round 1 (Codex gpt-6.1-terra, high): P1 bundled-helper discovery trusted the host app's signature fields
  without verifying its seal; fixed by verifying the host app with signed_bundle_info before its team decides, and by
  only accepting a release-team helper when the host app does not verify (the strictness the old pin had). P2s fixed:
  discovery now also filters by channel; bench spawn failures, temp cleanup and the build step's environment/timeout.
- Gates on the fix-up tree: pnpm -r typecheck, check:ratchets, check:parity, check:i18n, check-discipline (0 findings),
  cargo fmt --check, cargo clippy -p goat2-host-cua --all-targets -D warnings, cargo test -p goat2-host-cua (799
  passed), scripts/test-computer-use-helper.sh (all Swift checks ok), node --test scripts/bench-cua-dev.test.ts (8 pass).
- Review round 2: P1 the unverifiable-host fallback still let a release-team helper through, and the installer's own
  signature reader read fields without verifying. Fixed: no verified host app means no bundled helper (fail closed), and
  MacInstallerOps::signature now returns only verified signatures (signed_bundle_info). Re-run after the fix: cargo
  clippy -D warnings clean, cargo test -p goat2-host-cua 799 passed. Bench P2 follow-up: the build step is killed with
  SIGKILL at its timeout. Two rounds is the review cap; no further round.

NOT RUN: MCP metrics with Accessibility and Screen Recording granted; a full GOAT 2 (Dev) app build signed with a
maintainer certificate; a live tampered-host-app test of the discovery fix (covered by unit tests of the fit rule).

## Open Gaps

- Pre-existing: test-dev-app-signing-preflight.sh has 5 failures on goat2 unrelated to this work.
- The signing preflight probe uses an Apple timestamp, so an offline Dev build falls back to ad-hoc.
