# Forge helper retirement (Track B, Step 6B)

## Goal

After the default-native transition has passed a three-OS `ci:full` soak on the integration tip, remove the Node forge helper and its ten lifted source-control packages in one surgical PR, retaining all seven forge providers, `forge.providers`, credential isolation, request fencing and wire compatibility.

## Baseline & audit evidence

- Observed 2026-12-11: `git rev-parse HEAD` = `da3c67521e59611c1db3df8d96cc73502dcdf32d`. All paths and line references below refer to that commit, not an assumed future integration tip.
- Reported by the Step 6A lead: unset `GOAT2_FORGE_NATIVE` will select all seven native providers; `0`, `off`, `false`, `helper` and `none` select the helper for one soak; a connector-level `DispatchFence` is added. **Not observed at this baseline:** `crates/goat2-host-forge/src/forge/native/selection.rs:89` currently sends unset, blank and `none` to the helper. Re-audit the merged 6A tip before deletion; do not mistake the proposed transition for proof it landed.
- Observed: `rg --hidden` searches include dotfiles and `.github`, excluding `.git`, generated `node_modules` and `target`; package names also checked against `pnpm-lock.yaml`. `find packages/v1 -maxdepth 1 -type d -name 'source-control-*'` returns exactly ten. Rows below are verified by these searches and targeted file reads; a reference is not necessarily a live importer.

## Remaining callers and deletion table

| Area / path(s) | Observed role | Step 6B action |
|---|---|---|
| `apps/forge-helper/**` | Node implementation, `package.json`, `tsconfig.v1.json`, build, protocol, drivers, tests and recorders | **Delete** whole app after soak; port useful behavioral tests first. |
| `packages/v1/source-control-{azure-devops,bitbucket,core,cursor-origin,definitions,forgejo,gitcafe,github,gitlab,testing}/**` | Ten lifted packages | **Delete** all ten, including manifests and tests, after removing dependents. |
| `apps/forge-helper/src/**`, `apps/forge-helper/test/**`, package manifests | External runtime imports of those packages live in the helper; intra-package imports disappear with packages | **Delete** with helper. No surviving source import of `@goat/source-control-*` was found outside these trees; aliases and scripts below are references, not proof of live imports. |
| `apps/web/src/v1/aliases.json:219`, `apps/web/tsconfig.v1.paths.json:671` | 20 source-control aliases and paths into deleted packages | **Edit** remove entries, regenerate associated derived mapping; retain unrelated client-runtime source-control alias. |
| `pnpm-lock.yaml`; `pnpm-workspace.yaml`; root `package.json` | Workspace and lock metadata | **Edit** lockfile using pnpm; workspace uses broad globs, so **keep** unless re-audit finds a specific reference. Root package manifest has no explicit package name match; **keep** unless scripts need adjustment. No root `tsconfig.json` exists at this baseline. |
| `crates/goat2-host-forge/src/forge/{helper.rs,helper/**,helper_pr_reads.rs,helper_pr_search.rs,helper_repository.rs}` | Helper subprocess, protocol, credential and helper RPC adapters | **Delete helper-only code**, but first move shared types and logic still consumed by native forge. |
| `crates/goat2-host-forge/src/forge/{mod.rs,protocol.rs,child_env.rs,gitea_credentials.rs,linked_refresh.rs,linked_refresh_tests.rs,spend_host.rs,spend_tests.rs,tests.rs}` | References to `helper::` exports or helper behavior | **Edit** imports and move genuinely shared quota, credential, request and refresh primitives; delete only helper-specific tests. |
| `crates/goat2-host-forge/src/forge/native/{router.rs,selection.rs,selection_tests.rs}` | Selection, optional `HelperBackend`, `QuotaReport`, `GitLabCliCredentialSource` (`router.rs:16,208`) | **Edit** to native-only routing; preserve or relocate GitLab CLI credential source and quota reporting, don't drop authentication. Remove helper-only router and test scaffolding. |
| `crates/goat2-host-forge/src/forge/native/providers/{github/{backend,git_process,wire}.rs,gitlab/mod.rs,v1_bridge/backend.rs,v1_wire/{backend,statuses}.rs}` | Native consumers of helper module exports | **Edit** imports after relocating shared types; **keep** native provider logic, all seven providers, connector fence and typed refusals. |
| `crates/goat2-host-forge/src/forge/{host.rs,host/config.rs,host/host_config_tests.rs,host/origin.rs,host/state.rs}` | Host construction and config, `default_helper_config`, `helper_config_with_credential_context`, `FORGE_HELPER_HEAP_MB`; injected helper in tests | **Edit** native-only construction/config; remove helper-specific heap and config tests; preserve credential context and provider behaviors. |
| `crates/goat2-host/tests/forge_helper.rs`; `crates/goat2-host-core/src/mcp/extra_dispatch/tests.rs:1470`; `crates/goat2-host-core/src/core/pr_watch/tests.rs` | Integration/helper constructors, fake helper and host tests | **Delete** helper-only tests or **port** host/dispatch/watch behavioral assertions to native fakes; search all `HelperBackend::new` and struct uses again. |
| `crates/goat2-host-forge/tests/fixtures/forge-contract/**`; `crates/goat2-host-forge/src/forge/native/replay.rs` | Captured helper wire and parity inputs | **Keep** recorded data and replay: they are independent contract evidence after deletion, not a runtime helper. `azure-devops-diff/generate.ts:10` imports deleted TS: **edit/retire generator**, preserve its recorded corpus; helper-dependent `recorder/{record.ts,README.md}`, `gitlab/recorder/{record.ts,README.md}`, `v1-wire/generate-{markdown-corpus,provider-statuses}.mjs`, `gitlab/markdown/markdown-parity.mjs` require **edit or archive as historical tooling**; prove regeneration path separately. |
| `apps/desktop/src/backend/forgeHelperEnv.ts`, `forgeHelperEnv.test.ts`; `apps/desktop/src/mainReady.ts:35`; `apps/desktop/src/hostSupervisor.test.ts`; `apps/desktop/src/shell/{DesktopShellEnvironment.ts,externalLauncher.test.ts}` | Packaged entry discovery, logging, forwarding and tests | **Delete** helper-specific module/tests; **edit** its consumers, stale unavailability log, env wiring and assertions. Keep unrelated host env handling. |
| `crates/goat2-engine-api/src/process.rs` | `HOST_RUNTIME_ENV_KEYS` scrubs inherited helper entry/node/run-as-node variables | **Keep** three scrub names for at least one release: an older parent may still inject them into a child; retain scrub tests. Remove later only with a compatibility decision. |
| `crates/goat2-engine-{acp,claude,codex,sdk}/**` test/probe references; `crates/goat2-parity/src/goat2_runner.rs` | Inherited-env scrub tests and parity runner helper discovery | **Keep** scrub assertions while keys remain; **edit** parity runner so native forge does not need a helper. Inspect all matches individually; don't erase generic isolation coverage. |
| `scripts/stage-forge-helper.sh`; `scripts/stage-browser-helper.sh` | Forge deploy staging and cross-reference | **Delete** former; **edit** latter's comment, keep browser staging. |
| `scripts/build-dev-app.sh`, `scripts/build-goat2-server-archive.sh`, `scripts/install-goat2-server.{sh,ps1}`, `scripts/test-install-goat2-server.sh` | Local builds, archive staging, installer required lists and tests | **Edit** remove live helper staging/validation; preserve compatibility entries in released server archives as described below. |
| `scripts/release/{release-types.ts,server-archive-layout.ts,package-platform-release.ts,package-mac-release.ts,verify-server-archive.ts,verify-binary-format.ts,release-test-fixtures.ts,verify-platform-test-fixtures.ts,verify-desktop-pen.test.ts,package-mac-release.test.ts,verify-release-artifacts.test.ts}` | Shared helper lists drive release staging and validation, archive tests | **Edit** helper list, tests and platform packaging; add legacy server-archive stand-ins separately from active helper staging. Do not accidentally remove speech compatibility entries. |
| `scripts/verify-electron-fuses.{ts,test.ts}`, `scripts/release/desktop-fuses.test.ts` | Checks shipped helper Node runtime/fuse policy | **Edit** forge cases; **keep** engine/browser checks. |
| `scripts/release/{windows-nsis-update.test.ts,windows-update-e2e.ts,windows-nsis-script.ts}` | NSIS old-file cleanup / update tests | **Edit** tests to retain an old forge path as a stale-file fixture and prove it is cleaned; inspect generated inventory behavior, don't require forge in the new desktop bundle. |
| `.github/workflows/{ci.yml,goat2-release.yml,goat2-windows-release.yml,v1-packages.yml}`; `scripts/lib/shard-weights.json` | CI paths, staged helper and release load checks, v1 triggers / shard weights | **Edit** forge jobs, release staging and smoke checks and obsolete weights only; **keep** v1 workflow and unrelated packages. `v1-packages.yml` has no literal forge-helper/source-control match at baseline: review broad globs, not blind deletion. |
| `scripts/ratchets.json`, `scripts/lib/{ratchet-source.ts,ratchet-part-hot-w4.ts,ratchet-windows-spawns.ts,os-side-effect-allowlist.ts}`, `scripts/unwired-seams-baseline.json`, `apps/web/src/lib/ratchets.test.ts` | Counts, source roots and exceptions for removed code | **Edit** obsolete helper entries and regenerate counts; retain unrelated guards. `scripts/check-layers.py` has no literal helper/source-control match: **keep** unless a broader root needs an update. |
| `scripts/v1-lift.d/{forge_helper.txt,forge_definitions.txt}`, `scripts/v1-lift.py`, `scripts/test-v1-lift.sh`, `docs/v1-lift-inventory.md` | Lift manifests, path validation, source-control glob and inventory | **Delete/edit** obsolete manifests and validator branches; retain provenance at pinned commits and other lift checks. Ensure an unmatched shell glob cannot fail the lift harness. |
| `scripts/lane-merge.sh`, `scripts/test-self-hosting-guards.sh`, `scripts/df1-draft-hero-real-host.mjs`, `scripts/df2-finding3-real-host.mjs`, `apps/web/e2e/{missing-project.real,pr-mentions-reverted,pr-wp1,provider-skills.real,remote-worktree-base.real,startup-vcs-read.real,worktree-diff-cwd}.spec.ts` | Staging/guard/probe or test references | **Edit** helper setup only; retain self-hosting scrubbing and real-host test coverage. |
| `README.md:111`, `docs/structure/{00_map,10_processes,40_deps,90_gaps}.md`, `docs/parity/forge.md`, `docs/FORGE_LIVE_CHECKS.md`, `docs/PROVENANCE.md`, `docs/design/{forge-api-spend,forge-azure-devops,forge-benchmark,forge-cli-credentials,forge-cross-repo-search,forge-gitea,forge-github-app,forge-github-parity,forge-pr-action,os-side-effects,windows-landmine-audit}.md` | Current descriptions and/or historical references | **Edit** statements claiming the helper is live; preserve dated history and pinned attribution. Check each match in context, including docs with no literal `forge-helper` match. |
| `docs/lanes/{PART3,PART9,PART_HOT,PART_HOT_W4,W1-8,goat2_p0p1_forge_git,goat2_perf_invariants,goat2_perf_mobile_shell,goat2_perf_workers,pr_host_methods,right_panel_git_pr_publish}.md`, `docs/backlog/{P1,P2}.md`, `docs/design/devlog/**` | Lane plans, backlog and historical engineering memory | **Edit** active claims or link to retirement; **keep** dated historical records as history, not current deployment instructions. |
| Native Rust source comments and `packages/goat2-client/src/pullRequestWire.ts:47` | References to deleted v1 paths as provenance | **Keep** provenance, pin to baseline SHA so paths remain resolvable in history; **edit** claims of present runtime dependence. |

## Updater compatibility

**Yes: server archives need a `LEGACY_FORGE_HELPER_ENTRIES` equivalent, for all supported OS/architectures, during the update compatibility window.** The already-installed Rust host builds `SERVER_HELPERS` including forge (`crates/goat2-host-service/src/update/server_archive.rs:25,88`), then `check_required` demands files and a directory (`server_archive.rs:175-187`). A 6B server archive without `forge-helper/package.json`, `forge-helper/dist/main.js`, and `forge-helper/node_modules/` is rejected by that old host. The pinned shell installers have the same required entries (`scripts/install-goat2-server.sh:11-12,271`), as does PowerShell (`scripts/install-goat2-server.ps1:43,357`). Updating these validators in 6B cannot update an already-installed binary or cached installer.

Follow the **speech** precedent, not a browser legacy list: `scripts/release/server-archive-layout.ts:112-116` defines `LEGACY_SPEECH_HELPER_ENTRIES`, and `scripts/release/package-platform-release.ts:215-228,356` writes inert stand-ins including a nonempty directory marker. Add forge stand-ins to server archives, separate from real helper deployments; update `scripts/release/verify-server-archive.ts:27` and tests to assert them. Do not claim literal removal of every `forge-helper/` archive entry while retaining upgrade compatibility. Old hosts run the old helper until replaced; an inert entry is not a functional rollback helper. Validate upgrades from an actual pre-6B binary, including signature, extraction and restart, not just the list.

`scripts/release/verify-release-artifacts.test.ts:706-717` verifies current packaging and must change to test the compatibility split. NSIS references at `scripts/release/windows-nsis-update.test.ts:37` and `scripts/release/windows-update-e2e.ts:334` are stale-file cleanup fixtures, not evidence of a forge presence check in the installed desktop bundle. Dynamic NSIS inventory and old-version upgrade tests still need execution; no general claim about every historical installer follows from these reads.

## Decisions and cutover

1. Gate 6B on the actual merged 6A SHA and green three-OS `ci:full` on that exact integration tip; this audit has not observed that gate. Re-run the inventory on the chosen base.
2. Native all seven plus `forge.providers`, credential-bound CLI sources, quota accounting, dispatch fence, redaction, request safety, watch behavior and replay contracts remain required. Recommend rejecting `GOAT2_FORGE_NATIVE=0|off|false|helper|none` loudly with a migration error after 6B, rather than silently ignoring a requested fallback. Define behavior for blank and partial provider lists explicitly; reject any list requiring the removed helper, retain `all` and unset as native. Test non-Unicode, invalid and oversized values. This is a recommendation for 6B, not implemented behavior.
3. Move shared Rust primitives before deleting helper modules, then update production wiring, desktop, workspace, release, CI and tests in the table. Retain old-parent environment scrubbing for one release.
4. Add forge archive compatibility stand-ins and test actual old-to-new server upgrades on Linux, macOS and Windows; separately test NSIS stale cleanup and desktop packaging. Remove stand-ins only after an explicit supported-upgrade-window decision.
5. Update current docs, preserve contract fixtures and historical source attribution. Audit all references again, including newly landed 6A code; classify surviving strings as intentional fixtures, scrubs, provenance or compatibility.

## Verification plan for Step 6B

Run from the final 6B head; stop if preflight refuses, do not override toolchain or shared build settings. Commands are a proposed checklist, not results:

```sh
scripts/disk-preflight.sh
rg -n --hidden -g '!.git' -g '!node_modules' -g '!target' 'forge-helper|GOAT2_FORGE_HELPER_|HelperBackend|GitLabCliCredentialSource|@goat/source-control-|packages/v1/source-control-' .
git diff --check
cargo fmt --check
cargo test -p goat2-host-forge
cargo test -p goat2-host-core
cargo test -p goat2-host --test forge_helper
cargo test -p goat2-host-service
cargo test -p goat2-engine-api
pnpm -r typecheck
pnpm check:ratchets
pnpm check:parity
bash scripts/test-v1-lift.sh
bash scripts/test-self-hosting-guards.sh
bash scripts/test-install-goat2-server.sh
node --experimental-strip-types --test scripts/verify-electron-fuses.test.ts scripts/release/package-mac-release.test.ts scripts/release/verify-release-artifacts.test.ts scripts/release/windows-nsis-update.test.ts
```

The `forge_helper` test target above must be replaced by its native successor if deleted; do not run a nonexistent target as a passing check. Also run the three seam suites named by the repo, packaging and real pre-6B upgrade/install tests on each supported OS, the seven-provider native replay/host tests and explicit escape-hatch refusal cases. Dispatch `scripts/ci-full.sh <exact-integration-tip-sha>` per release policy after landing, not per PR; verify all required jobs for that SHA.

## Verification proofs and open gaps

Observed on baseline: the searches and reads described above, `git rev-parse HEAD`, and package directory enumeration. `rg` against a nonexistent root `tsconfig.json` reported no such file; this is recorded above, not a successful config check. No code or package changes made by this audit.

NOT RUN: any cargo build or test, pnpm command, real package/install/update, three-OS CI, replay, live provider call, NSIS upgrade, regenerated fixture, or red/green regression. The exact three seam suite commands and old-version upgrade harness invocations must be confirmed by the 6B implementer against the merged tip; they are not asserted here. The baseline predates the reported Step 6A default and fence, so its future-only references and full import inventory remain open until the 6A diff is available.
