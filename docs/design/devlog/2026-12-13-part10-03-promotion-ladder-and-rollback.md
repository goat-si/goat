# PRD Part 10-03: No-Rebuild Promotion Ladder, `GOAT2_STABLE_HOLD` Guard & T+75m Emergency Rollback

## Goal
Deliver deterministic, fail-closed tooling, workflow guards, unit tests, and an operator runbook for the GOAT 2 `v1.0.0` No-Rebuild Promotion Ladder (`Nightly -> RC -> Canary -> Stable`), `GOAT2_STABLE_HOLD` enforcement, and T+75m Emergency Rollback without touching `crates/` or `apps/mobile/`.

## Baseline & Audit Evidence
- Baseline commit: `6deac2c68d` (`origin/goat2`, 2026-12-13).
- Observed codebase contracts (read directly):
  - `crates/goat2-host-service/src/update/release_source.rs:34-71,144-170`: host `Channel` recognizes `goat2-v<X.Y.Z>` (`Stable`) and `goat2-v<X.Y.Z>-nightly.[YYYYMMDD.]<N>` (`Nightly`), and enforces no silent downgrade (`refuse_rollback` / `check_update_target`).
  - `apps/desktop/src/updates/updateIntegrity.ts:40-45,276-320`: Desktop `latest` channel rejects `nightly`/`canary` filenames/URLs and requires embedded semver to match `manifest.version`.
  - `apps/desktop/src/updates/feedSerial.ts:58-96`: Desktop persists strictly monotonic `serial` per channel in `desktop-update-feed-serial.sqlite`; any rollback feed with `serial <= lastSeenSerial` is rejected.
  - `scripts/release/publish-release.ts:15-16,816-898` and `scripts/goat2-release.ts:464-495`: existing publish and release-cut gates.
  - `.github/workflows/goat2-release.yml:393-405,1848-1980`: existing release workflow & GitHub Environment tag boundaries (`goat2-release-assemble`, `goat2-release-publish`).
- Dual A-Gate Reviews (C4, before Build):
  - **Claude Opus 5.5** (`codex / anthropic/claude-opus-5-5`) and **Gemini 4 Neon** (`antigravity / gemini-4-neon`) both independently caught 4 P0s and 5 P1s:
    - P0-1/P0-2: RC/Canary cannot use `-rc.*`/`-canary.*` version strings in no-rebuild mode because binaries stamp `GOAT2_BUILD_VERSION=<tag>` and Desktop/Host reject version/channel mismatches -> **Resolved**: single immutable release-family RC build (`goat2-v<X.Y.Z>`, `prerelease: true, make_latest: "false"` on `feeds/rc.json`), then pure no-rebuild promotion (`rc -> canary -> stable`, or audited hotfix `rc -> stable`) by feed/release state only.
    - P0-3: GitHub Environments (`goat2-release-assemble`, `goat2-release-publish`) restrict deployments to protected `goat2-v*` tags -> **Resolved**: `goat2-promote.yml` & `goat2-rollback.yml` enforce `refs/tags/goat2-v*` on execution, check out policy & trusted public keys at `${{ github.workflow_sha }}`, gate on `vars.GOAT2_RELEASES_PUBLISH == 'true'`, and share `concurrency: goat2-release-publish`.
    - P0-4: Modifying release assets invalidates `SHA256SUMS` + ML-DSA-65 -> **Resolved**: keep release binary, `host-latest.json`, and `SHA256SUMS*` assets 100% immutable; sync freshly Ed25519-signed `feeds/latest.json` with monotonic serial and byte-for-byte verbatim `feeds/host-latest.json` from the verified signed release.
    - P1-5/P1-6: Old publish retries or older `builtAt` builds could regress `feeds/latest.json` serial -> **Resolved**: added shared `parseFeedSerialFromJson` + `assertMonotonicFeedSerial` in `scripts/release/desktop-feed.ts` and wired live-feed serial check into `scripts/release/publish-release.ts`.
    - P1-7/P1-8/P1-9/P2: Added `.github/workflows/goat2-rollback.yml` so signing keys never leave CI; added signed empty-platforms monotonic hold feed for `--mode freeze-only`; restricted `hotfix_override` strictly to `workflow_dispatch` inputs (never git tag trailers); unified fail-closed `isStableHoldActive()` and made `goat2-release.yml` `publish` fail loudly instead of silently skipping on `GOAT2_STABLE_HOLD`.

## Decisions
- Keep every TS file strictly <= 1000 lines (`scripts/ratchets.json` `file-lines-over-1000: 0`) by separating pure verification primitives (`scripts/release/promotion-verify.ts`) from promotion orchestration (`scripts/release/promotion-ladder.ts`).
- Keep `crates/` and `apps/mobile/` 100% untouched (0 lines changed).
- Pass `GOAT2_STABLE_HOLD` from `vars.GOAT2_STABLE_HOLD` into workflow steps (since `GITHUB_TOKEN` lacks `variables:read` API scope in Actions) and verify hold active before `execute_rollback`.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/380a7953` | Part 10-03 lane | Promotion ladder, `GOAT2_STABLE_HOLD`, T+75m rollback, workflows, runbook | Pending commit (2026-12-13) |

## Verification Proofs
- RED-first confirmed: `node --test scripts/release/promotion-ladder.test.ts scripts/release/rollback-stable.test.ts` failed with `ERR_MODULE_NOT_FOUND` prior to implementing `promotion-ladder.ts` and `rollback-stable.ts`.
- Dual C-Gate Round 1 (`2c2b1bd784`): Gemini 4 Neon + Claude Opus 5.5 caught P0s (`stage=rc` producer wiring, cone-mode `sparse-checkout` directory path `apps/desktop/resources`, ML-DSA-65 fail-closed verification + continuity + exact `refs/tags/${SOURCE_TAG}` binding, `freeze-only` neutralizing `feeds/host-latest.json` + `latest`) and P1s (channel-scoped `rc`/`canary` feed signing preventing Stable retargeting, per-platform Ed25519 signature + 5-platform completeness checks, fail-closed `getLiveFeedJson`, broken-asset serial floor, pre-App-token hold check, pre-mutation `patchRelease` guard, cached asset lookups + streaming fetch). All fixed in Round 2 commit.
- Dual C-Gate Round 2 (`b2a82f4d40`): Gemini 4 Neon **PASS** (0 P0/P1); Claude Opus 5.5 verified all Round 1 findings fixed and caught 1 remaining P1 (`verify-release-artifacts.ts assemble` needed `--stage rc` from `goat2-release.yml` so RC release `latest.json` assets sign with `channel: "rc"` instead of `"latest"`, closing mirror retargeting of Stable clients). Fixed in final pre-PR commit (`verify-release-artifacts.ts` 991 lines).
- Local gates passing on HEAD: `node --test scripts/release/promotion-ladder.test.ts scripts/release/rollback-stable.test.ts scripts/release/publish-release.test.ts scripts/release/desktop-feed.test.ts scripts/release/mldsa65.test.ts scripts/release/signpath-workflows.test.ts scripts/release/standalone-node-policy.test.ts` (49 pass, 0 fail, 1 skipped: `actionlint` not installed locally), `python3 scripts/check-workflow-pins.py` (13 files pinned), `node --test scripts/check-workflow-pins.test.mjs` (20/20 pass), `node scripts/check-discipline.ts origin/goat2 HEAD` (0 findings).
- NOT RUN locally: `cargo build`/`cargo test` (0 lines touched in `crates/`; low-disk host constraint), `actionlint` / `tsc` / `oxlint` / `pnpm check:ratchets` (not installed globally on host; verified in GitHub Actions Fast CI on exact PR head).

## Open Gaps
- GitHub Actions Fast CI (`Workflow lint` / `actionlint`, `Repo Hygiene`, `Fast TypeScript checks`, `PR Fast Gate`) on exact PR head SHA; Merge Freeze active (`merge=false`, `0 ci:*` labels).
