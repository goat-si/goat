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
