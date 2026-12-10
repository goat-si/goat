# B10-UX-5: Slack three-tier opt-in agent tools, lazy load and live progress

Lane B10-UX-5 (Part 10 Bot & Slack UX), branch `goat2_b10-ux-5-slack-3tier-optin-lazyload`, merged with `origin/goat2` at `4fc4f9c885`.

## What ships

- Tier 0, Slack not connected: the eight `slack.*` tools (`crates/goat2-host-mcp-catalog/src/catalog/slack.json`) carry no `listing`, so the resident prompt and the core `tools/list` never hold them. `goat2-host-mcp` `describe::Switches.slack` (from `McpHost::slack_tool_gate`) keeps them out of the full listing and every goat_describe answer, and the dispatch arm refuses a call by name (`slack_not_connected`) after every fence.
- Tier 1, connected: `slack.reply`, `slack.thread_read`, `slack.react`, `slack.upload` act only on the Slack conversation the caller's thread answers; a reaction on another message needs the thread to list it. The writes take a required `clientRequestId` and reconcile through `slack.thread_read`.
- Tier 2, each behind its own opt-in (`goat2_contracts::SlackToolOptIns`, `SlackToolGate`): members (`users:read`, `users:read.email`); history (only allowlisted channels, off with none); search (a saved `xoxp-` user token, write-only and redacted, only in a direct message from the Slack user linked to the owner account).
- Every read comes back framed between `GOAT_UNTRUSTED_SLACK_DATA` markers that the data cannot close.
- Live progress: a run longer than 8 s posts one message, edits it in place when the run waits for an answer or works again, and deletes it when the run ends; a late post of an ended run is deleted at once (generations never repeat).
- Settings: web Agent tools panel (`apps/web/src/settings/SlackToolOptInsPanel.tsx`) and phone card (`apps/mobile/src/features/settings/MobileSlackToolOptIns.tsx`) save through the new token-free `set_tool_opt_ins` op (phone socket: `settings:write`); the user token saves through `configure` on the desktop only. The manifest builder adds each opt-in's scopes (`search:read` under user scopes), so the create link follows the toggles. Strings in all 9 locales on web and phone.

## Decisions

- New logic lives in `goat2-host-channels` (opt-in store, executor, progress, settings and ping views), `goat2-host-mcp`, `goat2-contracts` and the catalog; `goat2-host-core` keeps thin seams and ends net negative.
- Opt-ins persist in a nullable `tool_opt_ins_json` column, added when missing; only a targeted update under the connections lock writes it, so a stale connection save never brings back a revoked opt-in.
- Pre-build research (Slack docs): `files.getUploadURLExternal` is form-encoded only (the helper sends a form POST); `files.completeUploadExternal` takes a JSON `files` array with the parent `thread_ts`; `users.lookupByEmail` needs `users:read.email`. The upload reads one open handle, size-checked on it, never past 50 MB.
- Review: independent reviewer, two rounds. R1 P1s (opt-in persistence race, reaction scope) fixed red-first with tests; R2 closed both and found one P2 (opt-in saved during first create), fixed.
- Fix forward (P2): delete a posted progress message at host shutdown; route tools by the conversation's own connection if more than the default connection ever runs; an older host's save resets the new column on downgrade.

## Verification (lane head, macOS)

- `cargo test -p goat2-contracts -p goat2-host-channels -p goat2-host-mcp-catalog -p goat2-host-mcp`: all pass (contracts roundtrip 45/45, host-channels 87, host-mcp 239 including `slack_tiers` 3/3, which fail with the gate turned off).
- `cargo test -p goat2-host-core --lib -- channels::slack instructions mcp_ops catalog`: 184/185; the one failure, `shutdown_during_the_restart_delay_never_starts_the_bridge_again`, failed 4 of 5 at load 7+ and passed 10 of 10 at load 3 on the same code (a 1.5 s wall-clock window).
- `cargo test -p goat2-host-ws --lib phone` 36/36; the regenerated engine tool allowlists pass their crates' tests (145/145 in the allowlist filter).
- `cargo clippy --locked --all-targets -- -D warnings` on the touched crates and `cargo fmt --all -- --check`: clean.
- Helper `node --test apps/engine-helper/test/slack-*.test.ts` 116/116; web `vitest run` 1012 files / 7126 tests (full) and 604/604 in `src/settings` after the last merge; mobile Slack suites 22/22.
- `pnpm -r typecheck`, `pnpm check:ratchets` (host-core-src-lines 152012, prompt-budget 15206 unchanged), `pnpm check:i18n` 0 problems, `v1-lift.py --check` 0 problems, `check-discipline.ts origin/goat2 HEAD` 0 findings.

NOT RUN: a live Slack workspace end to end (real upload, search, progress edit/delete); the mobile simulator screenshot this mobile UI change needs for PR evidence; Linux and Windows runs; one engine crate's full suite (a test binary sat idle for 31 minutes and was stopped; its catalog allowlist tests ran).
NOT RUN: full mobile suite pass on the final head (one unrelated suite, `MobileBotLiveStatusFooter.test.tsx`, fails to load with the same SyntaxError on the merge base).

