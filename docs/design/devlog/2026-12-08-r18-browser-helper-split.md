# 2026-12-08 R18: split `browser_helper.rs` (PART_HOT W3)

Pure structural split, zero behavior change. Base `origin/goat2` `c31eb00a89`; split commit `f994328178`.

## What moved

`crates/goat2-host-screen/src/screen/browser_helper.rs` (4,619 lines: 2,321 production, ~2,300 tests) became a
141-line root (module docs, imports, constants, wiring) plus submodules in `browser_helper/`:

| File | Lines | Content |
|---|---|---|
| `config.rs` | 217 | `BrowserHelperConfig`, heap flag, `BrowserHelperReadiness` |
| `discovery.rs` | 332 | Node, entry, packaged Electron and browser binary discovery |
| `client.rs` | 477 | `BrowserHelperClient`, generation state types, call API |
| `inner.rs` | 301 | spawn, initialize, readiness waits, stop |
| `generation.rs` | 220 | per-generation call bookkeeping, frame encoding |
| `io.rs` | 289 | writer, reader and child tasks |
| `fallback.rs` | 407 | `FallbackTabPort` and tab owner affinity |
| `tests.rs` / `protocol_tests.rs` / `discovery_tests.rs` / `wire_tests.rs` | 585 / 747 / 491 / 496 | the 28 unchanged tests |

Items shared across submodules are `pub(super)` (the `screen/child/` convention: submodules `use super::*`, the root
glob-imports them). The public API at `crate::screen::browser_helper::*` is unchanged. The spawn-guard allowlist key
follows `Inner::spawn` to `browser_helper/inner.rs`. `scripts/ratchets.json` is not touched.

## Proof (fresh, on `f994328178`)

- Whitespace and trailing-comma insensitive token comparison: production code equal to the original apart from
  `pub(super)` and module wiring; test bodies equal apart from import headers; 9/9 raw-string JS mocks byte-identical
  at the split commit.
- `cargo fmt --check`: ok. `cargo clippy -p goat2-host-screen -p goat2-host --all-targets -- -D warnings`: ok.
- `cargo test -p goat2-host-screen`: 276 + 1 passed, 0 failed. `-- --list`: 277 before and after, identical apart from
  the new module paths of moved tests (27 `browser_helper` tests listed on macOS; the 28th is `cfg(windows)`).
- `pnpm run check:ratchets`: exit 0, `rust-file-lines-over-1000` 243 / 244 (base 244 / 244).
- `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings, after a follow-up commit. The moved test files count as
  added lines, so six unchanged sleeps got `discipline-allow: test-fixed-sleep` comments: five bounded polls, and the
  slow mock's deliberate `setTimeout`, whose comment is a JS `//` line inside that raw string (no change to what the mock does).
- Independent review (Codex `gpt-6.1-terra`, xhigh): PASS, no P0-P3 findings.

NOT RUN: Windows and Linux builds of the `cfg(windows)` / `cfg(unix)` paths (code moved verbatim; covered by full CI on the tip).
