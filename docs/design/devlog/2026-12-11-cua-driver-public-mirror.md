# 2026-12-11 cua-driver from the public goat-cu-releases mirror

goat-si/goat-cu (the cua-driver fork) is going private. Everything GOAT 2 takes from it must keep working
for anyone without access to it: the driver download, its provenance check and the Rust contract crate.

## Decisions

- **Downloads**: `scripts/fetch-cua-driver.sh` and `cua::provision` (opt-in auto-install) fetch the pinned
  release from the public binary-only mirror goat-si/goat-cu-releases. The fetch script uses curl over HTTPS
  with no credentials; `gh release download` (which needs a token) is gone.
- **Provenance**: the mirror carries the release's Sigstore bundle (`cua-driver-rs-<version>.intoto.jsonl`, the
  one public-good SLSA statement goat-ci run 48547903215 made for all five archives). The script checks it with
  `gh attestation verify --bundle ... -R goat-si/goat-cu --source-digest <commit> --signer-workflow ...`
  with every token removed from gh's environment, and since the post-batch audit also
  `--source-ref refs/tags/<tag>` (a gh on PATH without that flag is passed over for the pinned gh). The
  committed sha256 stays the trust root and is checked
  first; the SHA256SUMS listing and the bundle stay mandatory (fail closed).
- **Contract crate**: `cua-driver-contract` moved from a git+ dependency on goat-cu to
  `vendor/cua-driver-contract` (byte-identical at db24d9be except Cargo.toml; excluded from the workspace
  members). Cargo.lock has no git+ source left.
- **v1 package**: `packages/v1/shared/src/cuaDriverRelease.ts` (driver 0.62.0-goat.2) points at the mirror;
  the license `sourceUrl` points at the mirror's `source/<tag>/` folder (LICENSE, notices, MPL-2.0
  modified source).

## Evidence

- Unauthenticated online `gh attestation verify -R <private repo>`: gh refuses without a token, and the
  attestations API answers 404 for a private repo without access (checked on another private goat-si repo).
- `gh attestation verify --bundle` with no token and an empty gh config: exit 0 for all five goat.12
  archives from the public mirror; a wrong `--source-digest` exits 1.
- Mirror: all seven assets of `cua-driver-rs-v0.73.1-goat.12` byte-identical to goat-cu (cmp), GitHub's asset
  digests equal `pin.rs`; the release is immutable.
- Live: `scripts/fetch-cua-driver.sh --platform <p>` for all five platforms with no token: exit 0; the Linux
  binary prints `cua-driver 0.73.1-goat.12`.
- RED first: `scripts/test-fetch-cua-driver.sh` 22 failures on the old script, then all passed (new cases:
  SHA256SUMS missing the pin, tampered mirror refused before the provenance check, no token reaches gh, nothing
  fetched from goat-cu). `cua::pin` / `cua::provision` tests failed to compile before the change.
- `cargo test -p goat2-host-cua`: 761 passed, 0 failed, 10 ignored. `cargo clippy -p goat2-host-cua --all-targets
  -- -D warnings`: clean. `cargo check -p goat2-host -p goat2-host-core --all-targets`: clean.
- `packages/v1/shared` cuaDriverRelease/cuaDriverManifest tests: 47 passed (6 failed before the URL change).

## Open (outside this change)

- Already-shipped clients (GOAT v1 server `CuaDriverInstallation`, GOAT 2 `GOAT2_CUA_AUTO_INSTALL=1`) have the
  goat-cu URL compiled in; they stop auto-installing the driver when goat-cu turns private, unless the public
  binary repo takes over the `goat-cu` name at the flip. The v1 `dev` branch needs the same URL change.
- NOT RUN: macOS and Windows runs of the fetch script (covered by the harness's Windows cases and the release
  workflow's Windows leg after merge).

## Review

- Round 1 (gpt-6.1-terra, high): one P1. A `gh` on PATH older than `gh attestation` (Ubuntu's 2.45) was used as
  is and failed the fetch. Fixed: `ensure_gh --attestation` probes `gh attestation verify --help` for `--bundle`,
  `--source-digest` and `--signer-workflow` and otherwise downloads the pinned, sha256-checked gh 2.106.1.
  Harness case 3b (old gh probed, never trusted); live run on this machine with its gh 2.45 on PATH and no
  token: exit 0. P2 noted, not done: v1's builder also checks the archive byte length; here the sha256 pin
  already fixes the bytes.
