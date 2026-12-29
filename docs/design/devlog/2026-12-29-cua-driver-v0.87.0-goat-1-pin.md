# CUA driver v0.87.0-goat.1 pin and contract sync

## Goal

Bump GOAT 2's pinned `cua-driver` release from `cua-driver-rs-v0.79.2-goat.7`
(`c43afaa1323d9538b3e507ab8604fc6137b5732b`) to `cua-driver-rs-v0.87.0-goat.1`
(`1eeacb274246043cd5fbb7657787ece16e0cdad7`) and sync the vendored
`cua-driver-contract` crate.

## Base and release evidence

- Base: `origin/goat2` at `4667088624a150dd9dbab2fc67f70f62e4787a85`.
- Branch: `chore/bump-cua-driver-v0.87.0-goat-1` (delivered as local git bundle +
  `pr-body.md` + `SHA256SUMS`; not pushed).
- Source repository commit: `goat-si/goat-cu-src`
  `1eeacb274246043cd5fbb7657787ece16e0cdad7` (tag `cua-driver-rs-v0.87.0-goat.1`,
  annotated tag object `38591f66f2c44bcba1c796c8ccb1f8df13264630`):
  includes Wave 1 (`#429`–`#433`), PR 1 (`#434` additive dual-surface v0.87.0
  sync: `hover`, `set_agent_cursor`, `get_desktop_state` JPEG/`metadata_only`/
  `display_only`, cross-OS `include_ocr`, preserving all 37 `goatTools`), and
  PR 2 (`#435` MIT sync including object-valued `coordinate_space`, bump to
  `0.87.0-goat.1`).
- Source workflow run: `goat-ci` run `52453142769` (`push` on tag
  `cua-driver-rs-v0.87.0-goat.1`, `conclusion: success`).
- Public release: `goat-si/goat-cu` tag `cua-driver-rs-v0.87.0-goat.1`
  (`publishedAt: 2026-12-29T05:47:32Z`). `SHA256SUMS` downloaded via
  `gh release download` and verified byte-for-byte against GitHub release asset
  digests and `cua-driver-rs-0.87.0-goat.1.intoto.jsonl` SLSA subjects across all
  five platform archives.
- `crates/goat2-host-core/src` untouched (`+0` lines). `docs/structure/*` and
  `scripts/ratchets.json` untouched.

## Design decisions (research gate)

1. **`ToolSet` selection for dual-surface `0.87.0-goat.1`** (`crates/goat2-host-cua/src/cua/manifest.rs`):
   - `0.87.0-goat.1` is an additive dual-surface GOAT build that keeps all split
     tools (`move_cursor` with macOS `window_basis`, `zoom`, `right_click`,
     `set_agent_cursor_{enabled,motion,theme,badge}`, `menu_bar_extras`,
     `select_text`, `type_secret`) alongside the v0.87 merged tools.
   - Switching `0.87.0-goat.1` onto `ToolSet::Merged` would break four live
     behaviors: (a) macOS `HoverTool::def()` has `additionalProperties: false`
     without `window_basis`, rejecting macOS `window_points` hovers with
     `invalid_arguments`; (b) `zoom` (`cached_zoom`) is omitted from
     `MERGED_TOOLS`; (c) helpers without `manifestHotReload` and direct
     `capability_manifest(&apps, None)` callers would lack `GOAT_TOOLS` at
     startup; (d) Linux/Windows/unpackaged macOS would drop `goat.default`
     cursor theme and motion.
   - Decision: keep `0.87.0-goat.*` on `ToolSet::Split` while keeping upstream
     `0.87.0` and future `>= 0.88.0-0` on `ToolSet::Merged`, and add `"zoom"` to
     `GOAT_TOOLS` for future merged GOAT releases.
2. **Object-valued `coordinate_space: {"width": w, "height": h}`**:
   - Audited all screenshot rescaling paths across `goat2-host-cua` and
     `goat2-host-screen`. `goat2-host-cua` already performs vision-model
     cropping/rescaling host-side (`shot_ingest.rs`) and maps delivered pixels
     back to driver capture pixels (`shot_delivery.rs::capture_args`) before
     platform target conversion (`target_points.rs`: macOS `"window_points"` +
     `window_basis`, Linux/Windows `snapshot_id`), pre-dispatch occlusion checks
     (`window_stack.rs`), and live cursor overlay (`input_reply.rs`).
   - Decision: do NOT emit object-valued `coordinate_space` from
     `goat2-host-cua` (would risk double-scaling and cannot represent crop
     offsets, macOS `window_points`, `window_stack`, `regionId`, `zoom`, or
     `type_secret`). Direct `mcp__cua-driver__*` callers automatically inherit
     the driver's new `coordinate_space` parameter via schema pass-through.

## Changes

- Updated `crates/goat2-host-cua/src/cua/pin.rs` and
  `scripts/fetch-cua-driver.sh` with `GOAT_CU_COMMIT`, `RELEASE_TAG`,
  `DRIVER_VERSION`, archive names, and all five platform SHA-256 digests from
  `SHA256SUMS`.
- Synced `vendor/cua-driver-contract` (`Cargo.toml`, `README.md`, `src/cursor.rs`,
  `src/cursor_tools.rs`, `src/desktop.rs`, `src/inputs.rs`, `src/lib.rs`,
  `src/outputs.rs`, `src/windows.rs`, `src/v087_compat_tests.rs`) to
  `1eeacb274246043cd5fbb7657787ece16e0cdad7`, preserving the local
  `discipline-allow` comment in `src/witness.rs` and the minimal one-line
  `Cargo.lock` version update.
- Updated `crates/goat2-host-cua/src/cua/manifest.rs` (`ToolSet::of_version`
  keeping dual-surface `0.87.0-goat.*` on `ToolSet::Split`; added `"zoom"` to
  `GOAT_TOOLS`) and updated `manifest/tests.rs` and
  `engine/tests/driver_087_tests.rs`.
- Updated `Cargo.toml` provenance comment, `docs/PROVENANCE.md`,
  `docs/parity/computer-use-engine.md`, `driver/window_reads.rs` and
  `live_frames/shm_ring.rs` doc comments, `provision/tests.rs`, and
  `engine/tests/screen_capture_switch_tests.rs`.

## Verification

- PASS `scripts/disk-preflight.sh` (766 GB free, kache 2.4.0 healthy).
- PASS live macOS smoke: `scripts/fetch-cua-driver.sh <scratch-dir>` downloaded
  `darwin-universal`, verified `SHA256SUMS` + offline Sigstore SLSA attestation
  against `goat-si/goat-cu-src` commit `1eeacb274246043cd5fbb7657787ece16e0cdad7`
  and tag ref `refs/tags/cua-driver-rs-v0.87.0-goat.1`, extracted, verified
  `cua-driver --version` == `cua-driver 0.87.0-goat.1`, and ran
  `cua-driver doctor` (`[ok  ] binary: cua-driver 0.87.0-goat.1 (aarch64-macos)`,
  `git: 1eeacb274246`, exit 0), then removed the scratch directory.
- PASS `cargo fmt --all --check`.
- PASS `cargo clippy --locked -p goat2-host-cua --all-targets -- -D warnings`.
- PASS `cargo test --locked -p goat2-host-cua` (1319 passed, 0 failed, 7 ignored).
- PASS `CARGO_PROFILE_DEV_DEBUG=false cargo test --manifest-path vendor/cua-driver-contract/Cargo.toml --target-dir target`
  (126 unit + 4 integration passed, 0 failed; standalone `vendor/cua-driver-contract/Cargo.lock`
  removed; `target/debug/deps/*.dSYM` count == 0).
- PASS `node scripts/check-discipline.ts origin/goat2` (0 findings).
- PASS `pnpm check:ratchets` (all checks pass).
- PASS `pnpm check:parity` (0 findings: surface parity + client parity).
- PASS `python3 scripts/check-layers.py --manifests` (80 crates, 0 violations).
- PASS `bash scripts/test-fetch-cua-driver.sh` (all cases passed).
- PASS `node --test scripts/release/cua-artifacts.test.ts` (6 passed, 0 failed).
- PASS independent C4 C-Gate review (`antigravity` / `gemini-4-neon`,
  `thought_level: "high"`): `PASS` with 0 P0 / 0 P1 / 0 P2; independently
  verified all 5 archive digests across GitHub release assets, `SHA256SUMS`,
  and SLSA `.intoto.jsonl` subjects, vendored contract byte-parity, `ToolSet`
  & coordinate-space decisions, and hard constraints; resolved P3-1
  (`version.trim()` in `ToolSet::of_version` + test) and P3-3 (removed machine
  name from devlog) and re-ran all verification gates.
- NOT RUN: full workspace `cargo test --workspace` (targeted host policy on development Mac).
- NOT RUN: live `0.87.0-goat.1` driver end-to-end GUI acceptance on macOS,
  Windows, or Linux (including the 7 ignored live-driver tests in
  `goat2-host-cua`).
- NOT RUN: Windows/Linux archive downloads via `scripts/fetch-cua-driver.sh --platform ...`
  (only `darwin-universal` live-fetched; Windows/Linux hashes verified against
  `SHA256SUMS`, GitHub API digests, and SLSA attestation subjects).
