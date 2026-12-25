# appearance.theme_set describe budget and the MacPass block in the macOS helper

## Goal

Two regressions on `goat2` are fixed before the release cut. The `goat_describe` answer for `appearance.theme_set` fits its
7,500 B cap again with at least 150 B to spare, and the macOS computer use helper blocks MacPass on its own list.

## Baseline & Audit Evidence

Baseline `f2430869aff7`, observed 2026-12-25 on macOS with no local changes.

- `cargo test -p goat2-host-mcp --lib tier1_describe_full_fits_under_antigravity_8kib_cap` failed:
  `appearance.theme_set` was 7,633 B. The entry grew in #7281 (marks) and #7270 (pictures and CSS).
- `scripts/test-computer-use-helper.sh` exited 1. The one failing check was "vault app com.hicknhacksoftware.MacPass is
  blocked by id or vendor prefix". MacPass was only in the `DisplayMaskPolicy` list, which `isBlockedApp` does not read.

## Decisions

1. Only prose changed in the catalog entry. A comparison with `summary`, `description` and `guide` text blanked found
   the old and new files identical, so no field, type, enum or limit moved. The cap stays at 7,500 B.
2. Guidance that was stated twice stays on the schema fields, because tools/list sends the schema without the guide. The
   guide no longer repeats the layout-only, `layout {}` and `clear` rules.
3. MacPass moved into `alwaysBlockedBundleIds`. It could not be added to both lists: the Rust test
   `the_swift_helper_blocks_the_same_bundles` joins them and compares the result with `EXCLUDED_BUNDLE_IDS`. The full
   default list is the same 55 ids.

## Verification

- `appearance.theme_set`: 7,317 B, measured by lowering the test threshold for one local run.
- The describe cap test passes. `cargo test -p goat2-host-mcp --lib -- --skip stdio_pool`: 392 passed.
- `cargo test -p goat2-host-mcp-catalog`: 42 passed. `cargo test -p goat2-host-cua --lib manifest`: 35 passed.
- `cargo clippy -p goat2-host-mcp -p goat2-host-mcp-catalog --all-targets -- -D warnings`: clean.
- `scripts/test-computer-use-helper.sh`: exit 0.
- `mcp-catalog-codegen.ts --check`, `pnpm check:ratchets` and `pnpm check:parity`: pass.
- The Swift and Rust runs set `SDKROOT` to the installed macOS 26.5 SDK. The machine's default 27.0 SDK is newer than its
  compiler and linker.
- NOT RUN: a packaged app or live host check.

## Review

Claude Opus 5.6 (high), one round: APPROVE, no P0, P1 or P2. Its one P3 asked for the meaning of `false` in
`toolbarVisibility`. Its suggested wording was applied after the review, and the size, catalog and codegen checks ran again.

## Open

- Seven `mcp::stdio_pool` tests fail on macOS. Their fake server uses `\|` in a `sed` pattern, which macOS `sed` does
  not match, so its replies carry no id and time out. This change does not touch that code.
- `thread.launch` is at 7,494 B, 6 B under the same cap.
