# 2026-12-13 Pin cua-driver `cua-driver-rs-v0.73.1-goat.13`

## Summary

Bumped the pinned `cua-driver` sidecar and vendored `cua-driver-contract` crate from
`cua-driver-rs-v0.73.1-goat.12` (`db24d9be`) to `cua-driver-rs-v0.73.1-goat.13`
(`d81cd27af48156c33b9e59cfe9f1ba86ffe60cda`, `goat-si/goat-cu-src` green `goat-ci` run `49075480146`),
and updated repository references for the `goat-si` rename:

- Public binary releases repo: `goat-si/goat-cu-releases` -> `goat-si/goat-cu`
- Private source / SLSA attestation identity repo: `goat-si/goat-cu` -> `goat-si/goat-cu-src`

## Assets & SHA-256 verification

All 5 platform archive hashes were verified against both the release `SHA256SUMS` asset and GitHub's
release asset digests on `goat-si/goat-cu` tag `cua-driver-rs-v0.73.1-goat.13`:

| Platform | Archive | SHA-256 |
|---|---|---|
| `darwin-universal` | `cua-driver-rs-0.73.1-goat.13-darwin-universal-binary.tar.gz` | `d7d8c14d17d0eabf897778085ded3f74ccb356e36f9f7cecf5663f485a302eca` |
| `linux-arm64` | `cua-driver-rs-0.73.1-goat.13-linux-arm64-binary.tar.gz` | `6bd0bdaade731e26e410cc6f99818d101eed8f45d6de9d91bc04f444113224b4` |
| `linux-x86_64` | `cua-driver-rs-0.73.1-goat.13-linux-x86_64-binary.tar.gz` | `f93dd015ca15dc370513e92725bffb7d81bed34392004028a0093a3bfbecd4b6` |
| `windows-arm64` | `cua-driver-rs-0.73.1-goat.13-windows-arm64-binary.zip` | `c2410c76cf03364d23fafdf1b7ff3dda1eff113b905098c5213f805332a7cac6` |
| `windows-x86_64` | `cua-driver-rs-0.73.1-goat.13-windows-x86_64-binary.zip` | `03a2d263be238e4589ddcbc011e995c66d27d0169179091b428c5331dfabf8cd` |

## Contract / schema compatibility audit

Audited the `goat-si/goat-cu-src` diff `db24d9be..d81cd27a`:

- `vendor/cua-driver-contract`: refreshed `src/lib.rs`, `src/windows.rs` (new optional `query_role: Option<String>`
  with `#[serde(default, skip_serializing_if = "Option::is_none")]` and `#[uniffi(default = None)]` on
  `GetWindowStateInput`), and added `src/isolated_session.rs` (opt-in Tier 2 isolated session contract types).
- `crates/goat2-host-cua` and `crates/goat2-contracts`: no breaking Rust/TS adapter changes needed.
- Live MCP `initialize` + `tools/list` probe on the downloaded `0.73.1-goat.13` darwin binary returned
  `serverInfo = { name: "cua-driver", version: "0.73.1-goat.13" }` and the exact same 68 tools as
  `crates/goat2-host-cua/tests/fixtures/cua/pinned-tool-names.json` (`added: []`, `removed: []`; `isolated_session`
  remains opt-in behind `CUA_DRIVER_RS_ENABLE_ISOLATED_SESSIONS`).
- `crates/goat2-host-core/src/` net production lines: `0`. `apps/mobile/`: untouched.

## Verification

- `bash scripts/test-fetch-cua-driver.sh`: all passed.
- Live `bash scripts/fetch-cua-driver.sh <scratch>` (darwin-universal): downloaded from `goat-si/goat-cu`,
  matched `SHA256SUMS` + pinned SHA-256, verified offline Sigstore bundle against `goat-si/goat-cu-src` at
  `d81cd27af48156c33b9e59cfe9f1ba86ffe60cda` / `refs/tags/cua-driver-rs-v0.73.1-goat.13`, `--version` = `0.73.1-goat.13`.
- `cargo fmt --check`: pass.
- `cargo clippy -p goat2-host-cua -p goat2-contracts --all-targets -- -D warnings`: pass (0 warnings).
- `TMPDIR=/tmp cargo test -p goat2-host-cua`: 904 passed, 0 failed, 7 ignored.
- `TMPDIR=/tmp cargo test -p goat2-contracts`: passed, 0 failed.
- `TMPDIR=/tmp cargo test --manifest-path vendor/cua-driver-contract/Cargo.toml`: 120 passed, 0 failed.
- `pnpm --filter @goat2/web test src/settings/ComputerUseSettingsPage.installDriver.test.tsx`,
  `pnpm --filter @goat2/client test src/computerUsePermissions.test.ts`,
  `pnpm --filter @goat2/desktop test src/cua/helperReadiness.test.ts`: passed, 0 failed.
- `pnpm run check:ratchets`: all touched files and codegen/seams passed; 2 pre-existing `origin/goat2`
  regressions (`rust-file-lines-over-1000: 135/134`, `file-lines-over-1000: 1/0` on `apps/desktop/src/main.ts:1001`).
- `NOT RUN: swift test` for `HelperSafetyTests.swift` (version literal update in test fixture only).
