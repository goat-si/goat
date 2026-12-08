# PART_HOT W4 lane A0: the facade stops reading `Inner` fields

## Goal

The `goat2-host` facade (`crates/goat2-host/src/server.rs` and its tests) reads host state only through
`Host` methods, and no field of `pub struct Inner` (`crates/goat2-host-core/src/core/mod.rs`) is `pub`,
so the compiler keeps the facade off `Inner` (`docs/lanes/PART_HOT_W4.md` §0, §1, §8). Pure refactor.

## Baseline

- Base `origin/goat2` `f253429055544f7176c7a473bd77329516abc822`.
- `python3 docs/lanes/PART_HOT_W4_measure.py inner`: 156 fields, 91 `pub`, 27 `pub(crate)`, 38 private;
  facade production 15 sites / 11 fields, facade tests 62 sites / 14 fields.
- The measure is lexical: narrowing the fields and compiling found three more production reads in
  `server.rs` written across lines (`host\n.inner\n.phones`, `overflow_trigger`, `pen_service`).

## Decisions

- New `crates/goat2-host-core/src/core/facade_access.rs`: one `impl Host` block of accessors that return or
  set exactly the field they name (`OnceLock::set`/`get`, `get_or_init` with the caller's init, `&Arc`).
  Existing methods cover the rest: `options()` (`opts`), `store()`, `diagnostics()`, `attachment_uploads()`.
- `Host` implements `WsHost`, `McpHost` and `ProvidersHost` with methods named `assets`, `uploads`,
  `screen_relay`, `providers`, `phones`, `overflow_trigger` and `ephemeral_scripts`. An inherent method
  with one of those names would silently take over existing `host.x()` calls, so the accessors use other
  names (`asset_service`, `tab_relay`, `provider_registry`, `phones_or_init`, `overflow_trigger_or_init`,
  `ephemeral_script_store`).
- Visibility: all 91 `pub` fields were made private, `cargo check -p goat2-host-core --all-targets` listed
  the 49 read outside the `core` module tree, and those became `pub(crate)`; the other 42 stay private.
  `Host.inner` stays `pub` (§8).
- The accessors are plain `pub` (no `cfg(test)`): integration tests compile host-core without `cfg(test)`,
  and a feature flag would touch `crates/goat2-host-core/Cargo.toml` (lane B0).

## Verification

- `python3 docs/lanes/PART_HOT_W4_measure.py inner`: 156 fields, 0 `pub`, 76 `pub(crate)`, 80 private;
  facade production and test sites 0.
- `cargo fmt --check`, `cargo check --workspace --all-targets --locked`,
  `cargo clippy -p goat2-host-core -p goat2-host --all-targets --locked -- -D warnings`: exit 0.
- `cargo test -p goat2-host --lib --locked`: 109 passed, 0 failed.
- `pnpm check:ratchets`: exit 0, `goat2-host-src-lines` 14381 / 14396.
- `node scripts/check-discipline.ts`: 0 findings.
