# Host settings schema and contract fixture drift after #4885

## Goal
`cargo test -p goat2-host-core --lib`, `cargo test -p goat2-host --test control_cli` and
`cargo test -p goat2-contracts` pass on goat2 again, with `HostSettings.notifications` classified
person-only everywhere the settings surfaces list keys.

## Baseline & Audit Evidence
Baseline `73fb03a564` (origin/goat2, 2026-12-09). Observed on clean baseline:

- `goat2-host-core --lib`: 2 failures. `control::tests::setting_descriptors_match_all_host_settings_fields_with_zero_drift`
  (count 47 vs 46) and `mcp::control_extended::tests::settings_schema_matches_host_settings_and_control_allowlist`
  (`SETTINGS_SCHEMA` had no `notifications`).
- `goat2-host --test control_cli`: key count 47 vs 46 (reported by the origin thread).
- `goat2-contracts` `roundtrip::inventory_covers_all_tags`: no fixtures for `account_join_answer` (#4910),
  `screen_tab_favicon` and `surface_icon_url` (#4915).

Inferred from code: #4885 (`d1055c9a85`) already listed `notifications` in `PERSON_ONLY_KEYS`, `ALL_KNOWN_KEYS`,
the descriptors and `person_only_reason` (`crates/goat2-host-ports/src/control/settings.rs`), but missed the MCP
`SETTINGS_SCHEMA` in `crates/goat2-host-ports/src/mcp/control_extended.rs`.

## Decisions
- Add `notifications` to `SETTINGS_SCHEMA` as `person_only`, `readableByAgent: false`, matching the control
  registry. No guard changed; settings_read already hides person-only values through `is_person_only`.
- Update stale counts (47 total, 28 person-only) in host-core, host-cli, goat2-host control_cli and
  mcp_control_extended tests; the last one's list also gains remoteLiveAccess and blockedBrowserHosts.
- Add the three missing contract fixtures and regenerate `packages/contracts-rs/test/fixtures.gen.ts`
  (`GOAT2_CONTRACTS_BLESS=1`).

## Branch
`goat2_hostcore_notifications_schema`: `976ef8edf4`, `db9545d98e`, plus this entry.

2026-12-09 update: goat2 gained the same three contract fixtures and their `fixtures.gen.ts` entries
independently (landed before #4931 made this PR conflict). The merge of origin/goat2 keeps goat2's fixture
files and generated module, so this branch's remaining diff is the `SETTINGS_SCHEMA` entry, the count
updates and this entry.

## Verification (observed)
goat2-host-core --lib 1411 passed / 0 failed; goat2-host control_cli 2/0 and mcp_control_extended 10/0;
goat2-host-cli all pass; goat2-contracts all pass; clippy (`-p goat2-host-core -p goat2-contracts -p goat2-host-ports
-p goat2-host-cli --tests -D warnings`), `cargo fmt --all --check`, contracts-rs tsc, `pnpm check:ratchets`,
`scripts/v1-lift.py --check`, `check-discipline.ts` all clean. Terra xhigh C-Gate: round 1 BLOCK (P1 above), round 2 APPROVE.

NOT RUN: full `cargo test -p goat2-host` (only the two affected test binaries), workspace tests, macOS/Windows runs.

