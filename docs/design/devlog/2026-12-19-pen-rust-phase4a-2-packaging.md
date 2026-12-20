# Pen host Rust migration, Phase 4a-2: packaging goat2-pen-rust in every bundle

## Goal

Every GOAT 2 bundle (macOS app, Linux tarball, Windows NSIS install, the five server archives) carries the Rust Pen node
`goat2-pen-rust` beside `goat2-pen`, version-stamped with the release, signed and verified like the Go node. A person who
installs the next Nightly, turns on Settings > System > Machines > "Labs: Rust Pen" and restarts runs a Rust Pen daemon;
turning it off returns to Go. Nothing changes for people who leave the switch off: Go stays the default, `GOAT2_PEN_BIN`
and the Go build are untouched. Standalone `install-rust.{sh,ps1}` installers sit next to the Go ones. Class C4 (release
workflows, signing, installers).

## Baseline & Audit Evidence

Base `goat2` at `fd9213187` (2026-12-19), after #6514 (4a-1, Labs switch and Rust `up` service install).

Observed by reading the base (inferred from code unless a command is named):

- Callers of `scripts/release/build-pen.sh`: `.github/workflows/goat2-release.yml` `desktop_mac` (darwin arm64, handed to
  `build-dev-app.sh` as `GOAT2_PEN_BIN`) and `desktop_other` (linux and windows legs, written into
  `target/<triple>/release`), `.github/workflows/goat2-windows-release.yml` `desktop_windows`, `scripts/build-dev-app.sh`
  (fallback when `GOAT2_PEN_BIN` is unset), `scripts/build-goat2-server-archive.sh`.
- The Rust host binaries of linux-arm64 and both Windows targets are cross-built in `host_xbuild` (zigbuild glibc 2.28,
  cargo-xwin) and unpacked by the desktop legs; Go Pen is built natively on every leg.
- Packaging and verification of the Pen node live in `scripts/release/*.ts`: `release-types.ts` (`GOAT2_PEN_BINARY`,
  `serverPenRelPath`, `requiredServerArchiveEntries`), `package-platform-release.ts` (server stage, desktop
  `resources/bin`, `runtime-manifest.json` binaries), `package-mac-release.ts` (server archive from the app, app Pen
  signature check), `verify-release-artifacts.ts`, `verify-binary-format.ts`, `verify-server-archive.ts`,
  `windows-signing.ts` (`firstPartyWindowsBinaries`, the SignPath file list).
- `requiredServerArchiveEntries` is shared with `install-goat2-server.{sh,ps1}` and the Rust updater
  (`crates/goat2-host-service/src/update/server_archive.rs`), which refuse an archive missing any entry.
- The installers copy the whole archive folder into `versions/<v>` (`install-goat2-server.sh` `cp -R "$root/."`), and the
  macOS service's stable copy copies the whole version folder (`stable_install.rs` `copy_tree`).
- Host resolution (`crates/goat2-host-mesh/src/pen_links/transport.rs` `pen_binary_for`): the selection's name
  (`goat2-pen-rust` with `rust`, `impl_select.rs` `binary_name`) beside `current_exe()`, then PATH, then `~/.local/bin`. Every
  bundle puts the Pen node beside `goat2-host`, so a `goat2-pen-rust` placed beside `goat2-pen` is found first.
- Missing Rust binary: `pen_node_switch.rs` `impl_start_with` keeps Pen off and reports `pen impl rust requested,
  goat2-pen-rust not found` to diagnostics, but `host_status.penImpl` (`feeds_status.rs`, `ResolvedImpl::status`) still says
  `{active: rust, source: setting}`, and the Labs row (`apps/web/src/settings/machines/PenImplLabsRow.tsx`
  `penImplNoteKey`) then shows "This machine runs the Rust version of Pen." while Pen is off. That is the gap to fix.
- The Windows desktop updater ends lingering bundled processes by path before swapping files
  (`apps/desktop/src/updates/windowsHelperScript.ts` `Stop-OwnedInstallSidecars`); a running `goat2-pen-rust.exe` is not in
  that list, so it would block an update.
- SignPath's `windows-binaries` artifact configuration names each file (`docs/operations/windows-signpath.md`); it lives on
  SignPath and needs an owner edit for a new file.
- Release `prepare` refuses a commit that is not on `goat2` or lacks a green `lane=full` CI run, dry-run tags included
  (`goat2-release.yml` prepare, owner decision 2026-12-03 in `docs/DECISIONS.md`).
- This machine (Linux x64, 4 cores, 15 GB): no kache (`scripts/dev-machine-check.sh` says not installed, no rustc-wrapper),
  no Go, Node 22 only. Go 1.26.0 and Node 26.12.1 were fetched into a scratch tools folder with their published SHA-256.

## Plan

1. **One build script** `scripts/release/build-pen-rust.sh --target <triple>|host --version <semver> --out <file>
   [--builder cargo|zigbuild|xwin] [-- <extra cargo args>]`: runs
   `GOAT2_PEN_VERSION=<version> cargo [zigbuild|xwin build|build] --release --locked -p goat2-pen-cli --bin goat2-pen-rust`
   (zigbuild adds the `.2.28` glibc suffix), in its own cargo invocation so the host binaries' feature resolution and bytes
   do not change, copies to `--out` (mode 755), prints its size, and when the binary runs here checks `version` prints
   `pen <version>`. Same version rule as `build-pen.sh`.
2. **Callers.** `goat2-release.yml`: `desktop_mac` builds it and exports `GOAT2_PEN_RUST_BIN`; `desktop_other` builds it
   natively when `HOST_PREBUILT` is false; `host_xbuild` builds it in the `all` and `aux` parts (zigbuild, xwin with the
   same CC and RUSTFLAGS), checks it with the other binaries (build paths, dynamic CRT) and ships it in the part tarball;
   the unpack step requires it; `verify_linux_old_distro` runs `goat2-pen version` and `goat2-pen-rust version` in both
   trees and checks the highest `GLIBC_` version `goat2-pen-rust` references is at most 2.28.
   `goat2-windows-release.yml`: same for its `host_xbuild` `aux` part, the native fallback and the unpack check.
   `build-dev-app.sh`: `GOAT2_PEN_RUST_BIN` or a build through the script, installed into `Contents/Resources/bin` before
   signing, codesign, team and hardened-runtime checks, `version` check. `build-goat2-server-archive.sh`: builds it into
   `target/release`.
3. **Packagers and verifiers.** `release-types.ts` gains `GOAT2_PEN_RUST_BINARY`, `serverPenRustRelPath`,
   `serverPenRelPaths` and `releaseServerArchiveEntries` (= required + goat2-pen-rust). Packagers and the release verifier
   require both nodes (arch, mode, `pen <version>`, codesign and hardened runtime on macOS, PE arch and forbidden imports
   on Windows, ELF arch and glibc floor on Linux, `runtime-manifest.json` binaries). `requiredServerArchiveEntries` (the
   installer and updater contract) stays as it is: an archive from before 4a-2 must still install and roll back.
   `windows-signing.ts` signs `goat2-pen-rust.exe` with the other first-party binaries; the runbook's XML lists it.
4. **Installers and updater.** `install-goat2-server.sh` sets its mode with the other binaries; the Windows desktop updater's
   owned-sidecar list gains `resources\bin\goat2-pen-rust.exe`.
5. **Host gap.** `PenImplStatus` gains `blocked` (`binaryMissing` or `standby`, omitted while Rust runs or Go is
   selected). `goat2-host-mesh` records it in `goat2-mesh` where the decisions are made: `impl_start` (no executable: Pen
   off) and `switch_step`'s Rust branch (`RustRule::Standby`: a Go daemon or service, a stop marker, an unverified socket;
   `Adopt`/`Spawn` clear it). `host_status.penImpl` carries it and the Labs row says Rust is not running and why, in all
   nine locales, instead of "This machine runs the Rust version of Pen." Contract bindings and schema regenerate.
6. **Standalone installers.** `pen/install/install-rust.{sh,ps1}` (from the Go ones: same download, checksum and PATH
   steps; `goat2-pen-rust-<os>-<arch>[.exe].gz` and `SHA256SUMS-rust` under `dl/<version>/`, the Go `SHA256SUMS`
   untouched). They support install only and `--up` (run with `GOAT_PEN_IMPL=rust`). `--join` and `--login` are refused
   with a message: goat2-pen-rust joins and signs in only with its daemon running, and starting one on a fresh home founds
   a mesh (4a-1 open gap 2), so those stay with the Go installer until the CLI starts its daemon itself. Targets: the five
   release targets (no Intel macOS, which no GOAT 2 release builds). `pen/scripts/build-rust.sh` builds them through
   `build-pen-rust.sh` (`GOAT2_PEN_RUST_TARGETS` narrows them) into the same public folder.
   `pen/scripts/installcheck-rust.{sh,ps1}` check bare install, PATH marking, the `--join`/`--login` refusals, `--up` on
   a scratch home and a corrupted `SHA256SUMS-rust`. Publishing to the release Worker stays an owner step.
7. **C-1.** `scripts/mobile-paired-e2e.ts --pen go|rust`: Rust stages `goat2-dev-pen-rust` (beside the host source, else
   built once), starts the host with `GOAT_PEN_IMPL=rust`, and asserts `status.impl` on the control socket and
   `host_status.penImpl` before pairing.
8. **Docs.** `docs/RELEASE.md`, `docs/operations/windows-signpath.md`, this entry.

Verifiers: `node --test` on the changed `scripts/release/*.test.ts`, `scripts/goat2-release.test.ts`,
`scripts/mobile-paired-e2e.test.ts`; actionlint on both workflows; `cargo test -p goat2-contracts -p goat2-mesh
-p goat2-host-mesh`; web vitest for the Labs row; i18n check; the Linux server archive built and both nodes run.
Negative tests: a missing, wrong-architecture and `pen dev` goat2-pen-rust each refused by the packager or verifier.

Owner prerequisites (not code): with `GOAT2_SIGNPATH_ENABLED` on, add `goat2-pen-rust.exe` to SignPath's live
`windows-binaries` artifact configuration before the dry run (otherwise SignPath returns it unsigned, the swap refuses the
set and an enforced leg fails, by design). A `goat2-dryrun-v*` tag runs only on a commit on `goat2` with a green
`lane=full` CI run (prepare, owner decision 2026-12-03); this lane does not weaken that gate.

## Audit (A)

Independent plan audit, Codex `gpt-6.1-terra` (xhigh), round 1 on the plan above: FAIL, 3 P1, 3 P2.

- P1 Labs switch claims Rust while the supervisor waits on a Go daemon or service: folded (item 5, `blocked: standby`).
  Rebutted in part: on a desktop install the managed Go child is stopped and reaped when the host stops
  (`crates/goat2-host/src/pen_supervisor/process.rs` graceful stop), so after the restart nothing answers and row 7
  spawns goat2-pen-rust. Waiting on an installed Go OS service is 4a-1's deliberate rule (blueprint row 6, D6).
- P1 standalone `--join`/`--login` fail on a fresh home (`join.rs`, `login.rs` need a running daemon): folded (item 6,
  refused with a message and tested).
- P1 SignPath file list is external and signing can be off: folded as an owner prerequisite; signing policy itself is
  unchanged (the Go node is unsigned under the same off switch).
- P2 Intel macOS standalone: documented as not supported. P2 bash 3.2 empty array: fixed in `build-pen-rust.sh`. P2
  explicit negatives and supply-chain criteria: added above (no new actions, pinned tools only, no expressions in `run:`).

## Decisions

1. **One builder, its own cargo invocation.** `scripts/release/build-pen-rust.sh` is the only way a release builds
   goat2-pen-rust: `GOAT2_PEN_VERSION=<version> cargo [build|zigbuild|xwin build] --release --locked -p goat2-pen-cli --bin
   goat2-pen-rust`, then a `pen <version>` check wherever the binary runs. Building it apart from the host binaries keeps
   their feature resolution, so the host bytes do not change with this lane. `GOAT2_PEN_BIN` and the Go build are untouched.
2. **Required in bundles, optional for installers.** Packagers and the release verifier check
   `releaseServerArchiveEntries` (= `requiredServerArchiveEntries` + goat2-pen-rust) and the desktop trees. The installer
   and host-updater contract (`requiredServerArchiveEntries`, `install-goat2-server.{sh,ps1}`, `server_archive.rs`) stays,
   so an archive from before this lane still installs and rolls back; both installers and the macOS stable copy take the
   whole archive folder, so goat2-pen-rust lands beside goat2-host.
3. **Where the host finds it.** `pen_binary_for` looks beside `current_exe()` first: `Contents/Resources/bin` (macOS app),
   `resources/bin` (Linux tarball, Windows NSIS), the version folder (server installs, and the macOS service's stable copy
   of it). Every bundle now puts goat2-pen-rust there. No resolution change was needed.
4. **Missing or not running is said, not hidden** (host gap found by the trace). `host_status.penImpl.blocked` is
   `binaryMissing` (no executable: Pen stays off, as before) or `notRunning` (no healthy Rust daemon yet: starting, failed,
   or waiting on a Go daemon or service); the Labs row says so instead of "This machine runs the Rust version of Pen".
   Health comes from the supervisor's `publish` (Healthy only after the checked probe passed for a Rust daemon), and a
   watch in `goat2-mesh` makes the `host_status` feed resend on a change.
5. **Windows updater.** `resources\bin\goat2-pen-rust.exe` joins the owned sidecars the update helper ends, or a running
   Rust daemon would block an update.
6. **Standalone installers** packaging the release's own binaries (glibc 2.28, signed), with `SHA256SUMS-rust` and
   `NOTICE-rust` beside the untouched Go files. Install and `--up` only; `--join`/`--login` are refused (4a-1 open gap 2).
7. **Dry-run gate unchanged.** `prepare` keeps refusing a commit that is not on `goat2` or lacks a green `lane=full` run,
   dry runs included (owner decision 2026-12-03). The dry run therefore runs after the merge, on the merged commit.

## Changes per caller

| Caller | goat2-pen-rust |
|---|---|
| `goat2-release.yml` `desktop_mac` | built natively (`MACOSX_DEPLOYMENT_TARGET=13.0`), `GOAT2_PEN_RUST_BIN` to `build-dev-app.sh`, which signs it with the app (Developer ID, hardened runtime, timestamp), checks team, runtime and `pen <version>`; `package-mac-release.ts` refuses an app without it signed and hardened before notarizing and copies it into the server archive; `verify-release-artifacts.ts mac` codesign and Mach-O checks it in the DMG, ZIP and archive |
| `goat2-release.yml` `host_xbuild` | built in part `all` (linux-arm64, zigbuild glibc 2.28) and `aux` (Windows, cargo-xwin, static CRT, same CC); checked for build paths and dynamic CRT, shipped in the part tarball |
| `goat2-release.yml` `desktop_other` | native build when not prebuilt (zigbuild on Linux); unpack requires it; packaged into `resources/bin` and the server archive; verified (ELF/PE arch, mode, `pen <version>`, forbidden imports, Linux glibc floor audit); installed Windows smoke runs both nodes' `version` |
| `goat2-release.yml` `verify_linux_old_distro` | both nodes print `pen <version>` on Ubuntu 22.04 in the archive and the tarball; goat2-pen-rust needs no `GLIBC_` newer than 2.28 |
| `goat2-windows-release.yml` | same as `host_xbuild` (`aux`) and `desktop_other` (Windows); SignPath signs it with the first-party set |
| `ci.yml` `warm-windows-xbuild-cache` | the Build step stays byte-identical to the release cross-build's (`VERSION: 0.0.0-warm-xbuild-cache`), so the cache also covers goat2-pen-cli's dependencies |
| `scripts/build-dev-app.sh` | Nightly/Stable: `GOAT2_PEN_RUST_BIN` or a build through the script; Dev bundles neither node, as before |
| `scripts/build-goat2-server-archive.sh` | built for this machine into `target/release` |

## Dry-run checklist

Preconditions (owner): the branch merged to `goat2`, a green `lane=full` CI run on that commit (`scripts/ci-full.sh <sha>`),
then `node scripts/goat2-release.ts --sha <sha> --channel nightly --dry-run --push`. With `GOAT2_SIGNPATH_ENABLED` on,
`goat2-pen-rust.exe` must first be in SignPath's live `windows-binaries` configuration. Nothing else is manual. What to
look for, per job:

- `prepare`: passes (ancestry and full CI). A refusal here is the gate, not this lane.
- `desktop_mac`: step "Build Rust Pen 2 node (goat2-pen-rust darwin arm64)" ends with
  `build-pen-rust.sh: built .../target/release/goat2-pen-rust (host, pen <version>, release channel, <N> bytes, version
  checked)`. "Build signed macOS application" prints `==> goat2-pen-rust` only when `GOAT2_PEN_RUST_BIN` is missing (it must
  not appear) and passes its codesign, team, hardened-runtime and `pen <version>` checks. "Package, sign, and notarize"
  passes (it refuses an app without a signed, hardened goat2-pen-rust before notarizing). Report
  `reports/verify-mac-arm64.json` lists `Contents/Resources/bin/goat2-pen-rust Mach-O arm64` and its codesign for the DMG and
  the ZIP, `goat2-host-darwin-arm64.tar.gz: goat2-pen-rust` codesign, and `goat2-pen-rust version (pen <version>)`.
- `host_xbuild` (lidge on): parts `linux-arm64 (all)`, `win-x64 (aux)`, `win-arm64 (aux)` print
  `build-pen-rust.sh: built .../goat2-pen-rust[.exe] (<triple>, pen <version>, ..., cross build, version checked by the bundle
  verifiers)`; "Check and bundle the host binaries" prints `goat2-pen-rust.exe imports: ...` with no dynamic CRT, and the
  part's `SHA256SUMS` lists goat2-pen-rust.
- `desktop_other` (each leg): "Build Rust Pen 2 node (goat2-pen-rust)" (native legs) or "Unpack the cross-built host
  binaries" passing its goat2-pen-rust check; "Verify platform desktop and server release" passes; report
  `reports/verify-<key>.json` lists `resources/bin/goat2-pen-rust` (ELF/PE arch), `goat2-pen-rust version (pen <version>)`
  for the server archive (and the Linux tarball), and on Windows the forbidden-import audit of
  `resources/bin/goat2-pen-rust.exe` and `goat2-pen-rust.exe`. Windows legs print `installed goat2-pen.exe: pen <version>`
  and `installed goat2-pen-rust.exe: pen <version>`.
- `verify_linux_old_distro` (x64, arm64): prints `.../goat2-pen-rust: pen <version>` for the archive and the tarball, and
  `.../goat2-pen-rust needs GLIBC_2.<n>` with n <= 28.
- With SignPath on, `goat2-windows-release.yml` legs: "Count the SignPath signatures" reports 3/3 (the binaries part
  includes goat2-pen-rust.exe), and the handoff manifest lists the assets.
- `assemble`: passes; `SHA256SUMS` covers the archives and installers (goat2-pen-rust rides inside them).
- Sizes: the `build-pen-rust.sh` lines give the binary size per platform; compare the archive and installer sizes with the
  previous Nightly's.

## Sizes (release size added)

Measured on Linux x64 (rustc 1.95.0, `strip = "symbols"`, `CARGO_PROFILE_RELEASE_LTO=false` as Nightly builds; Stable keeps
thin LTO, so its binary should be somewhat smaller):

| | raw | gzip -6 (tar.gz, zip) | xz -6 (close to NSIS LZMA, DMG) |
|---|---|---|---|
| goat2-pen (Go, for reference) | 12.4 MB | 5.0 MB | 3.8 MB |
| **goat2-pen-rust (added)** | **22.4 MB** | **9.2 MB** | **6.0 MB** |

Each platform ships it twice (desktop bundle and server archive), so a platform's two downloads grow by about 9 MB each
(server archive, Linux tarball, macOS ZIP) or about 6 MB (Windows installer, macOS DMG), and the installed app by 22 MB.
That is more than a few MB on every platform, for one reason: goat2-pen-rust is the whole Rust Pen node in one
executable (daemon, all client verbs, account flows, the dashboard assets, and `relay serve` with its TLS and ACME
stack), statically linking its Rust dependencies (tokio, hyper, rustls with ring), next to a Go node that ships the same
features in 12.4 MB. macOS arm64 and Windows were not built here: the dry run's `build-pen-rust.sh: built ... (<N> bytes)`
lines give their sizes. Shrinking it (thin LTO on Nightly, `opt-level = "s"` for the package, as the macOS host build
does) is a follow-up, not part of this lane.

## Verification

Commits on top of `goat2` `fd9213187`: `b36dbd8f5` (release packaging), `aafcf6faa` (host status), `6e1bb1d1b` (installers,
C-1, fixtures, docs), `dae11cba4` (line ratchet), `c9cbfe529` (review P2s), `fc4bc9fcd` (fmt), `5dd34e77b` (builder test),
`3f9eb91ef` (devlog), `2ed772d71` (fixed staging folder), then a merge of `goat2` at `f22726010` (`4f572941d`, no conflicts)
and this note. After the merge, `cargo test -p goat2-contracts --test generated` (bindings current), the ratchets, discipline
(0 findings), actionlint, the release suite (274 tests, 266 passed, 0 failed, 8 skipped), the `fetch-server-runtime`,
`goat2-release` and `mobile-paired-e2e` tests (60 passed) and `cargo check -p goat2-mesh -p goat2-host-mesh -p goat2-host-ws
-p goat2-host --lib` passed again. Observed on Linux x64 (Ubuntu 24.04, 4 cores, 15 GB, rustc 1.95.0, Node 26.12.1, Go 1.26.0):

- `node --test scripts/release/*.test.ts`: 277 tests, 269 passed, 0 failed, 8 skipped (Windows-only, no `pwsh`, no local
  Nightly scratch binaries). New or changed: `verify-desktop-pen` (both nodes; missing, non-executable, wrong arch, `pen
  dev`), `windows-signing` (goat2-pen-rust.exe in the SignPath set), `signpath-workflows` (the cross-build step runs
  `build-pen-rust.sh` with `GOAT2_PEN_VERSION` in the aux/all parts, checks and bundles it, refuses it missing, leaking a
  build path or importing the dynamic CRT, and the leg's unpack requires it; actionlint over the three workflows),
  `package-mac-release` (an app without a signed, hardened goat2-pen-rust is refused before notarization),
  `verify-release-artifacts`, `verify-mac-compile-cache`, `build-pen-rust` (stamped version, `pen dev` refused, argument checks).
  Locally, bash's remote-shell rule makes `node --test` children read this machine's `~/.bashrc`, which re-orders PATH, so
  the suite ran with a preload giving spawned shells an empty HOME (not committed; CI runners have no such file), except
  `fetch-server-runtime.test.ts` (3 passed), which ran without it because the preload stalls its unzip step.
- `node --test scripts/goat2-release.test.ts`: 18 passed, 0 failed. `scripts/mobile-paired-e2e.test.ts`: 39 passed.
  `apps/desktop` `node --test src/updates/windowsUpdateInstaller.test.ts`: 43 passed.
- `actionlint` 1.7.11 (the pinned CI version) with shellcheck 0.9.0 on `goat2-release.yml`, `goat2-windows-release.yml`,
  `ci.yml`: no findings. `shellcheck` on the new and changed shell scripts: no warnings.
- `cargo test --locked --no-fail-fast -p goat2-contracts -p goat2-mesh -p goat2-host-mesh`: 1508 passed, 0 failed, 1 ignored.
  `cargo test --locked -p goat2-host-ws --lib`: 553 passed, 0 failed, 1 ignored. `cargo clippy --locked -p goat2-contracts
  -p goat2-mesh -p goat2-host-mesh -p goat2-host-ws --all-targets -- -D warnings`: exit 0. `cargo check --locked -p goat2-host
  --lib --tests`: exit 0. `cargo fmt --all -- --check`: exit 0. `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test
  generated` regenerated `PenImplBlocked.ts`, `PenImplStatus.ts` and `HostFrame.schema.json`.
- `apps/web` `vitest run src/settings/machines src/settings/MachinesSettingsPage.test.tsx`: 9 files, 65 tests passed.
  `pnpm --filter @goat2/web typecheck` and `pnpm --filter @goat2/contracts-rs typecheck`: exit 0.
  `node scripts/check-web-i18n.ts`: 9 languages, 11847 keys, 0 missing, 0 problems.
- `node scripts/check-ratchets.ts`: exit 0 (`file-lines-over-1000` 0/0, `goat2-host-src-lines` 14327/14339).
  `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings. `python3 scripts/check-layers.py --manifests`: 0 violations.
- `pen/scripts/installcheck-rust.sh` (with a `0.0.0-check` goat2-pen-rust): all six checks passed.
- `scripts/build-goat2-server-archive.sh <scratch> --version 0.1.0-nightly.20261219.42 --channel nightly` (run with
  `CI=1` to pass the machine-readiness gate, see below, and `CARGO_PROFILE_RELEASE_LTO=false`): built the archive (host
  83 min, goat2-pen-rust 19 min at 2 jobs). Its own verify passed every Pen check (`goat2-pen` and `goat2-pen-rust` present,
  `runtime-manifest.json` binaries, both `version (pen 0.1.0-nightly.20261219.42)`), and failed on six problems that are not
  this lane's: the glibc floor of every Rust binary (this script builds with the machine's glibc 2.39, the release uses
  zigbuild for 2.28; goat2-pen-rust is flagged with goat2-host, goat2, the bridge and the screen cell, which shows the
  floor audit covers it) and `bundled release-public-key.pem mismatch (expected ..., got absent)` from `--host-only` mode.

Linux transcript (paths shortened; the archive from the run above; HOME and GOAT2_PEN_HOME on a scratch folder; a
`pen/internal/relaytest` stand-in on loopback, so no node reached a real relay):

```text
$ sha256sum -c SHA256SUMS
goat2-host-linux-x64.tar.gz: OK
$ ls -l goat2-pen goat2-pen-rust
-rwxr-xr-x 12374178 goat2-pen
-rwxr-xr-x 22356808 goat2-pen-rust
$ goat2-pen version
pen 0.1.0-nightly.20261219.42
$ goat2-pen-rust version
pen 0.1.0-nightly.20261219.42
$ runtime-manifest.json binaries
['goat2-host', 'goat2', 'goat2-acp-mcp-bridge', 'goat2-screen-cell', 'goat2-pen', 'goat2-pen-rust']
$ GOAT_PEN_IMPL=rust goat2-pen-rust up --foreground --relay <stand-in> --name live
goat2-pen-rust daemon answers
status: impl=rust version=0.1.0-nightly.20261219.42
$ goat2-pen-rust ls
NAME              NODE      ...  PATH   LAST SEEN         ADMITTED BY
live (this node)  <node>    ...  relay  uplink anonymous  (founder)
$ goat2-pen-rust yield
(exit 0)
goat2-pen-rust up --foreground exited 0
down marker: absent (yield, not down)
$ goat2-pen up --foreground --relay <stand-in>      (Go takes the same home back)
goat2-pen daemon answers
status: impl=(none: Go) version=0.1.0-nightly.20261219.42
$ goat2-pen ls
live (this node)  <same node, same fingerprint>  ...  (founder)
$ goat2-pen down
stopped pen
```

Host checks with the archive's goat2-host on Dev scratch homes:

- `node scripts/mobile-paired-e2e.ts --platform none --pen rust --host-bin <archive>/goat2-host --pen-bin
  target/release/goat2-dev-pen-rust`: exit 0, `pen rust (status impl rust, version dev)`, seeded 7 threads, invite minted;
  the same with the default `--pen go`: exit 0, `pen go (status impl go)` (C-1, both modes).
- Labs setting without the binary: a scratch `.goat2-dev` with `settings.json` `penImpl: rust`, no `GOAT_PEN_IMPL`, and a bin
  folder without goat2-dev-pen-rust: `host_status.penImpl = {"active":"rust","source":"setting","blocked":"binaryMissing"}`,
  the log says `pen impl rust requested, goat2-dev-pen-rust not found` and `Pen stays off for this host`, no control socket,
  no Go node started.

Machine readiness: `scripts/disk-preflight.sh` reported 201 GB free (ok); its `dev-machine-check.sh` refused the machine
because kache is not installed (no rustc-wrapper) and OpenSSL headers are missing (neither build needs openssl-sys). Lanes
may not install kache or edit cargo config, so every build here ran without kache, at `CARGO_BUILD_JOBS=2`.

## Review

- Plan audit (A), Codex `gpt-6.1-terra` xhigh: round 1 FAIL (3 P1, 3 P2), round 2 FAIL (1 P1: Spawn is not running), round
  3 PASS after `blocked: notRunning` was tied to the supervisor's Healthy state. Details in "Audit (A)" above.
- Code review, Codex `gpt-6.1-terra` xhigh, round 1 on `dae11cba4`: APPROVE, 0 P0, 0 P1, 4 P2 (Windows
  drive-letter `--out`, `grep --` in installcheck, `build-rust.sh` removing other targets' archives, `install-rust.ps1` not
  failing on a failed `up`), all fixed in `c9cbfe529`. No round 2 (none needed).

- CI on PR #6673 (head `e7c881545`, "Fast TypeScript checks", run 50453574625): `pnpm lint:oxlint` found
  `goat2(no-quadratic-buffer-concat)` in `scripts/lib/mobile-e2e/pen-impl.ts` (the status reply grew by `+=` per chunk; the
  local runs had not included the oxlint step). Fixed by collecting chunks and joining once (`firstLineCollector`, capped at
  64 KiB), tested without timers. After the fix: `pnpm --filter @goat2/oxlint-plugin test` 232 passed, `pnpm lint:oxlint`
  exit 0, `scripts/mobile-paired-e2e.test.ts` 40 passed, ratchets exit 0, discipline 0 findings.

NOT RUN: the macOS and Windows release legs, signing, notarization and SignPath (no Mac or Windows here); the dry run gives
their proof (checklist above).
NOT RUN: `pen/scripts/installcheck-rust.ps1` and `install-rust.ps1` (no Windows or pwsh here).
NOT RUN: a cross build of goat2-pen-rust with cargo-zigbuild (linux-arm64, glibc 2.28) or cargo-xwin (Windows) here.
NOT RUN: the Ubuntu 22.04 job's new steps (they run in the release workflow).
NOT RUN: `scripts/build-dev-app.sh` (macOS only).
NOT RUN: a desktop app with the Labs switch on a real Mac, Linux or Windows install (the next Nightly).
NOT RUN: `pen/scripts/installcheck.sh` (Go installers and `build.sh` are unchanged).
NOT RUN: the full workspace Rust suite, `goat2-host` tests (`cargo check -p goat2-host --lib --tests` only), `ci.yml lane=full`.
NOT RUN: Stable's thin-LTO size of goat2-pen-rust.

## Open Gaps

1. Owner: with SignPath on, add `<include path="goat2-pen-rust.exe" />` to the live `windows-binaries` configuration before
   the first signed run.
2. Owner: publishing `install-rust.{sh,ps1}` and `dl/<version>/goat2-pen-rust-*` to the download relay (`pen/scripts/build-rust.sh`
   with the release's binaries), a step outside this repository.
3. `install-rust` refuses `--join` and `--login` until goat2-pen-rust starts its daemon itself (4a-1 open gap 2).
4. `scripts/build-goat2-server-archive.sh` cannot pass its own verify on a machine newer than glibc 2.28, and its
   `--host-only` verify reports the desktop key as absent; both predate this lane.
5. The release script tests (`scripts/release/*.test.ts`) are not run by any `ci.yml` job by name, before and after this lane.
6. Not done here, same treatment as goat2-pen elsewhere: the computer-use exclusion list (`goat2-host-cua`
   `GOAT_EXCLUDED_EXECUTABLES`) and the macOS `~/.local/bin` CLI shims do not name goat2-pen-rust.
7. goat2-pen-rust adds about 9 MB per compressed download; thin LTO or `opt-level = "s"` on Nightly could shrink it.

## Settings discovery and integration proof for #6673

PR base for this follow-up was 83ed5853528088f377f06ebcefabf205b051df44. The frozen goat2
tip was 1da2dea4c8b4973d8a8aaa6f7814dc984bb7a125. The initial merge tree
bbc207e7a4e93e14a154abf5d72545b2fc8e3e1b preserved both changes in all nine machines
catalogs, feeds_status.rs, HostFrame.schema.json and generated/index.ts. Checked changed
translation values, JSON parsing and additions from each parent. No conflict repair was needed.

The shared Settings UI had no dedicated experimental page. Commit
1111fe7f15e373b94793084fd9744d775285a131 gives the existing PenImplLabsRow its own
localized section in MachineControls.tsx. Settings search targets machines-labs, opens the
detail even on narrow screens, and works when a fleet snapshot is empty. The host setting,
Go default and host status feed are unchanged. Tested on integration tree
779f7e4abb5c2cac86e841849121158d7a5bab4d.

- Vitest unit project, SettingsNav, MachinesSettingsPage, settingsSearch, PenImplLabsRow,
  DirectModeRow and LanConnectionsRow, 74 passed. Changed-file pnpm lint:oxlint exited 0.
- Two Playwright runs in the shared web UI passed in Chrome on Linux. The temporary fake host
  supplied status frames and echoed settings. Search opened the section, clicks sent rust then go,
  and captures covered off, restart both ways, running, binaryMissing and notRunning in English
  and Korean. No fixture changes ship.
- Linux CLI proof used scripts/release/build-pen.sh and a locked dev build of goat2-pen-cli
  with GOAT2_PEN_VERSION=0.1.0-nightly.20261219.42. Disk space passed preflight. Machine checks
  reported missing kache, wrapper and OpenSSL headers. Used two Cargo jobs without kache.
  A solo anonymous node intentionally has no uplink. With one relaytest peer on loopback, Go,
  Rust, then Go each reported the same node ID, fingerprint and mesh ID, a fresh uplink event,
  uplink up and a successful ls. Used SIGTERM for Go as in pen_supervisor/probe.rs and yield
  for Rust. All three foreground processes exited 0 without a down marker. Explicit down sets
  a marker and is unsuitable for this host restart test.

NOT RUN: Installed desktop or live Settings-to-host restart, external relay, contract regeneration,
full CI, release builds, signing and publication in this follow-up.
