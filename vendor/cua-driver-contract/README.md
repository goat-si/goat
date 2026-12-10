# cua-driver-contract (vendored)

The typed request/result records of GOAT's computer-use driver (`cua-driver`), used by `goat2-host`,
`goat2-host-core` and `goat2-host-cua`. They must match the driver binary the host runs, so this copy is
taken from the same commit as the pinned release (`crates/goat2-host-cua/src/cua/pin.rs`).

- Source: goat-si/goat-cu `rust/crates/cua-driver-contract` at `db24d9be468c0eaa6fbcc3c44bb56674a682b422`
  (release `cua-driver-rs-v0.73.1-goat.12`). goat-cu is private; its release binaries are mirrored to the
  public goat-si/goat-cu-releases.
- License: MIT, Copyright (c) 2025 Cua AI, Inc. (goat-cu is a fork of trycua/cua); [LICENSE.md](LICENSE.md) is
  goat-cu's `LICENSE.md` at the same commit.
- Changes: every file is byte-identical to that commit except `Cargo.toml`, whose `*.workspace = true`
  fields are written out with the values from goat-cu's `rust/Cargo.toml` and whose `[lints] workspace = true`
  is dropped, and one `// discipline-allow: suppression-reason` comment above the upstream
  `#[allow(clippy::too_many_arguments)]` in `src/witness.rs` (GOAT's `scripts/check-discipline.ts` asks every
  added clippy allow for a reason). This README and LICENSE.md are added.
- The root `Cargo.toml` excludes this folder from the GOAT workspace, so GOAT's own lints and `cargo fmt`
  do not rewrite upstream code; it is built as an ordinary path dependency.

Refresh it together with `cua::pin` and `scripts/fetch-cua-driver.sh` on every driver bump (someone with
goat-cu access):

```sh
REV=<goat-cu commit of the new release tag>
rm -rf vendor/cua-driver-contract/src vendor/cua-driver-contract/tests
git -C <goat-cu clone> archive "$REV" rust/crates/cua-driver-contract | tar -x --strip-components=2 -C vendor
git -C <goat-cu clone> show "$REV:LICENSE.md" > vendor/cua-driver-contract/LICENSE.md
# then restore this README, re-apply the Cargo.toml edits above (git diff), set the new version,
# and run: cargo update -p cua-driver-contract
```
