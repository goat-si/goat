# PART_HOT W3-2: the cli/args.rs, client.rs and output.rs splits in goat2-host-cli

## Goal

Every production Rust file over 1,000 lines in `crates/goat2-host-cli/src` is cut into private topic modules with
zero behavior change: CLI flags, subcommands, help text and error codes stay byte for byte, every public and
crate-visible item keeps its path, every test keeps its name, and every file ends at or under 1,000 lines.

## Baseline & Audit Evidence

- Baseline goat2 `d94187eb1d` (2026-12-10). Files over 1,000 lines in the crate: `cli/args.rs` 3,967,
  `cli/tests.rs` 3,482 (test file), `connect/tests.rs` 1,719 (test file), `cli/client.rs` 1,634, `cli/output.rs` 1,407.
- None of the three production files has a `tracing::` call, so no log target can move.
- Two moved functions in `args.rs` named `super::slot::...` (meaning `cli::slot`) and one named
  `super::domains::repl_cmd::...`. Inside a child of `args`, `super` is `args`, which now has its own `slot` and
  `domains` children, so those paths became `super::super::...`.

## Decisions

- Same pattern as the goat2-host-mesh split: children `use super::*;`, the parent declares `mod x;` and glob-imports
  each child privately. Moved top-level items become `pub(super)`, visible inside their old module only.
- `args.rs` keeps `HELP_TEXT`, every command type, `ParseError`, `parse`, `parse_command` and the shared
  validators. The parsers move to `args/connect.rs`, `provider.rs` (settings, provider, machines, computer use,
  usage), `service.rs` (service, update), `domains.rs` (config, mcp, bot, secret, schedule), `access.rs` (ssh,
  channel, auth), `slot.rs` and `repl.rs`.
- `client.rs` keeps the timeouts, error mapping, host discovery, `HostClient` and `execute`. The settings commands
  and `update_settings_frame` move to `client/settings.rs`. The provider, machine, computer use and usage commands
  move to `client/providers.rs`.
- `output.rs` keeps `format_outcome`, the JSON and human formatters and `render_applied_human`. The connect renderer
  moves to `output/connect.rs`. The config, MCP, bot, secret, schedule, SSH, channel, usage and slot renderers move to
  `output/domains.rs`.
- No test module moved. `rust-file-lines-over-1000` drops by 3 under its ceiling, and `scripts/ratchets.json` is
  left unedited so concurrent W3-2 PRs do not conflict.

| File | Lines before | Lines after |
|---|---|---|
| `cli/args.rs` | 3,967 | 766 |
| `cli/args/{access,connect,domains,provider,repl,service,slot}.rs` | new | 611, 408, 736, 512, 244, 437, 297 |
| `cli/client.rs` | 1,634 | 776 |
| `cli/client/{providers,settings}.rs` | new | 627, 259 |
| `cli/output.rs` | 1,407 | 518 |
| `cli/output/{connect,domains}.rs` | new | 200, 704 |

## Verification

- Pure move: for each file, after removing whitespace, the `pub(super)` prefixes, the `super::super` rewrite and
  the trailing commas rustfmt adds when it wraps a signature, every child body appears exactly once in the original,
  and the original minus the child bodies equals the new parent.
- The PR body lists the gates run on the pushed head.

NOT RUN: post-merge run on macOS/Windows (pure Rust module move, no platform code touched); full CI (`scripts/ci-full.sh`), batched by the coordinator.
