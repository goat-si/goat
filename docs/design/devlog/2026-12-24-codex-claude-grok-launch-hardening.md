# Codex launch control and database repair, Claude launch isolation, Grok 1.0.116 compatibility

## Goal

- An instance can choose Codex's model provider, model catalog file and credentials store with the flags of Codex
  0.181, and the same settings keep working on older Codex versions.
- GOAT's own restricted Codex sessions never make Codex trust a project folder.
- A running MCP tool call shows the progress its server reports.
- A Codex that cannot start because its local database is damaged starts after one repair that keeps the damaged files.
- Claude Code is told to wait for GOAT's `initialize`, and strict MCP isolation is held by tests.
- The Grok driver is held to the handshake and media tools of Grok 2.0.25 (npm CLI 1.0.116).

## Baseline & Audit Evidence

Baseline: `origin/goat2` 9c546995834 (2026-12-24). Observed on 2026-12-24 with the published CLIs, each run in an empty
scratch home without an account.

### Codex

| Case | 0.180.0 | 0.181.0-alpha.18 |
|---|---|---|
| `app-server --model-provider`, `--model-catalog-file`, `--auth-credentials-store` | exits, `unexpected argument` | accepted |
| `-c model_provider`, `-c model_catalog_json`, `-c cli_auth_credentials_store` | accepted | `-c` accepted, listed as deprecated |
| the same dedicated flag twice | n/a | exits, `cannot be used multiple times` |
| `-c model_provider="ollama"` and `--model-provider openai` | n/a | the flag wins |
| relative `-c model_catalog_json` | read from `CODEX_HOME` | read from `CODEX_HOME`, while the dedicated flag reads from the launch folder |
| `thread/start` with `danger-full-access`, or a writable `sandbox_mode` in `config.toml` | writes `trust_level = "trusted"` for the folder (seen only for Git folders) | the same |
| the same with `disableImplicitProjectTrust: true` | field ignored | refused, `thread start would implicitly trust the project` |
| the same with `sandbox: "read-only"` added | n/a | starts, writes no trust |

Damaged local databases (`state_5`, `logs_2`, `goals_1`, `queue_1`, `memories_1`; damaged header, damaged pages or a cut
file, not every combination on every version): 0.140.0, 0.147.0, 0.155.0, 0.163.0, 0.170.0, 0.180.0 and
0.181.0-alpha.18 move the files to `db-backups/` and rebuild them by themselves at startup. When that move fails (tested
with a file in the way of `db-backups`), 0.180.0 and 0.181.0-alpha.18 exit 1 with `failed to open state DB at <path>:
... (code: 26) file is not a database`. 0.130.0 neither repairs nor exits.

A running Codex holds SQLite's shared locks on the database and its `-shm` file, also when idle, and both are gone after it
exits (0.180.0 and 0.181.0-alpha.18, read with `F_GETLK`). File times do not show an idle one, and a busy one changes only
`-wal`.

### Claude Code 2.1.358

- `--await-initialize` is not in `--help`. The published SDK types (0.3.358) name 2.1.261 as the first version with it.
- With it, `initialize` as the first stdin line is answered as before. Another first line exits 1 at once with the
  reason. An unknown option also exits 1, so an older CLI must not get the flag.
- With a user server in `.claude.json` and an approved project server in `.mcp.json`, `mcp_status` lists both. With
  `--mcp-config '{"mcpServers":{}}' --strict-mcp-config` it lists none, with and without `--await-initialize`.
- `earlier_results`: only an internal identifier in the CLI binary. It is in no published type, help text or package
  document.

### Grok 1.0.116

- `initialize` answers protocol version 1, `loadSession`, image and embedded context prompts, HTTP and SSE MCP, session
  `list`, `resume` and `close`, and the models `grok-4.6` and `grok-4.5` with their efforts in `_meta.modelState`.
- `_x.ai/session/setup` notifications for `session/new` can arrive before the `initialize` answer when both requests are
  sent together.
- With an API key, 1.0.33, 1.0.116 and 1.0.117 refuse `session/new` until `authenticate`, accept the method
  `xai.api_key`, and list only `grok.com`. 0.2.69 lists `xai.api_key` and accepts it the same way. GOAT refused to sign
  in with a method the agent does not list, so no thread of an API-key instance started, while the provider check reads
  an API key as signed in (seen with GOAT's driver and the real 1.0.116).
- With a cached sign-in and a key both present, 1.0.116 sends its requests to the subscription until `authenticate` with
  `xai.api_key`, and to the paid xAI API with the key after it (reviewer's run against local mock endpoints).
- The binary names `image_gen`, `image_edit`, `image_to_video`, `reference_to_video` and a `GenerateVideo` variant. The
  frames of a real media call were not observed (no account): NOT RUN.

## Decisions

1. **Launch settings.** New module `crates/goat2-engine-codex/src/launch_control.rs`.
   `instance_options` leaves the three flags as written. `config_form(args, cwd)` turns them (`--flag value` and
   `--flag=value`) into the equal `-c key="value"` where the folder is known: `base_launch`, `terminal_resume` and
   `text_generation`. A relative catalog path is joined to that folder, as the flag itself does. Only the last use of a flag
   is kept. A missing or unknown value stays as written, so Codex names the mistake. A person's own `-c` is never changed.
   A session start on Codex 0.181.0 or newer swaps the settings that arrived as flags to the dedicated flags, per
   program candidate. The version is read with `codex --version` only when one of the flags is set. A prerelease or
   unreadable version keeps `-c`. `Reservation::start` declines when a flag is set, so no process is prewarmed for it.
2. **Project trust.** `ThreadStartParams.disable_implicit_project_trust` is sent as true for strict MCP, bot API confined
   and voice threads. Strict MCP threads also start with `sandbox: "read-only"`, because a person's writable
   `sandbox_mode` would otherwise make Codex refuse the start. Their turns already send `readOnly`.
   A normal thread does not send the opt-out: Codex would refuse it in every new Git folder of a person with a writable
   `sandbox_mode`.
3. **MCP progress.** `item/mcpToolCall/progress` sends the running item again (`ItemStarted`, same id and position) with
   the message as `toolSummary`. The whole message is redacted first (`output_redaction.scrub_output_text`, then
   `redact.apply`) and only then cut to one bounded line, so a secret across the cut still matches. This is how the host
   already refreshes a running `goat_run` row. Dropped: another turn, an unknown or finished item, an unchanged message, an
   update within 250 ms of the item's last one, waiting progress of a turn that ended (also when the run waits for a
   goal's next turn), GOAT's own servers (the host shows their progress itself), and any
   progress after a `willRetry` error until the turn's next item or text, because the host reads `ItemStarted` as the
   provider answering again.
4. **Damaged database.** New module `crates/goat2-engine-codex/src/state_rebuild.rs`, used only when the app-server closed
   before it answered `initialize` and its stderr names a database with SQLite code 26 or 11. It runs before
   `attempts.closed`, so the same program starts again. It also covers the short-lived app-server that reads a bot's
   skill limits. Every condition must hold, or nothing is touched:
   - the file is a `*.sqlite` directly in the launch's `CODEX_HOME` or a resolved state folder. A link (overlay home) is
     followed only to a file directly in the shared home. The target is repaired and the link stays.
   - a regular file with one hard link.
   - no other process holds SQLite's locks on the database or `-shm` (Unix). On Windows an open database cannot be renamed.
   - the database and `-wal` were last changed before the failed process started.
   GOAT creates `goat-db-backups/<time>-<pid>/` exclusively and owner-only and moves `-wal`, `-shm` and then the database.
   A `-wal` that appears afterwards stays: it can belong to a new, healthy database. If a move fails, it puts each file back only where the name is free. Limits: one
   repair per start and one per database for the life of the host process. A start that failed while another session
   repaired the same database only starts again. Nothing is deleted or overwritten.
5. **StderrTail.** It already keeps bytes and decodes lossily. Tests hold invalid bytes, a character split across reads,
   a cut inside a character and an unfinished last line. The rule that a cut first line is dropped stays: it keeps the
   tail of a key out of the text.
6. **Claude.** `--await-initialize` is added at spawn when the version is known to be 2.1.261 or newer. The version is the
   one the session already read for its subagent cap or program choice, so no start pays for another process. Strict MCP
   and bot API sessions have a limit of 0 and usually read no version, so they usually start without it. It is left out
   with `--sdk-url` and when the launch arguments already have it. With the flag, the writer holds other frames back until
   `initialize` is written, because another first line is now fatal.
7. **`earlier_results` is left out** (origin thread, 2026-12-24): undocumented, so nothing is guessed.
8. **Grok.** Tests use the observed `initialize` answer. Two bugs they found are fixed inside `agents/grok*`:
   - With an API key and no account in the active slot, the driver now signs in before it opens the session
     (`AuthPolicy::Eager`), which does not depend on the agent's list. A signed-in slot keeps the old order, so its
     subscription is never moved to API billing because a key is stored, set or inherited. Without a key, or without a
     slot store that can tell, nothing changes. The listed browser sign-in is never chosen by itself.
   - A finished image or video call kept the title of its running row ("Generating image") and lost its media metadata,
     because that title had replaced the tool name it is recognised by. The call now remembers its tool name
     (`ToolState.name`), so another tool that only carries the same words as a title is not taken for media.
   `GenerateVideo` and `VideoGen` style names are read as video too. That spelling comes from the binary, not from a
   recorded call.

Out of scope: `goat2-host-core` (no change), `agents/antigravity_*`, `tests/engine/steer_and_archive.rs`, ratchet caps.

## Plan

| File | Change | Test that fails first |
|---|---|---|
| `goat2-engine-codex/src/launch_control.rs` (new), `engine/factory.rs`, `engine/start.rs`, `engine/prewarm.rs` | decision 1 | flags reach an older fake Codex as `-c`, a 0.181.0 one as flags; repeated, `=` and invalid forms; terminal and exec forms |
| `protocol/client.rs`, `realtime.rs` | decision 2 | opt-out present for the three restricted kinds; its absence on a normal start is regression only |
| `protocol/mod.rs`, `protocol/server.rs`, `engine/actor_notifications.rs`, `engine.rs` | decision 3 | progress updates the running row; the dropped cases send nothing; a GOAT token and an external MCP secret across the length limit are redacted |
| `state_rebuild.rs` (new), `engine/start.rs` | decision 4 | a fake Codex that exits on a damaged file starts on the second launch and the files are in the backup; still damaged means two launches and an error; outside path, newer file or `-wal`, hard link and a held lock are refused; an overlay link repairs the shared file |
| `process.rs` (tests) | decision 5 | regression only |
| `goat2-engine-claude/src/launch.rs`, `engine/inner_process.rs` | decision 6 | argv of a fake 2.1.261 has the flag, of 2.1.260 does not; a frame sent early is written after `initialize` |
| `goat2-engine-claude/src/launch/` (tests) | strict isolation | regression only: hostile launch arguments, settings, environment and project files add no server |
| `goat2-engine-acp/src/agents/grok_media.rs`, `tests/grok_2_0_25.rs` (new) | decision 8 | API-key start, finished media title and `GenerateVideo` naming fail first; the model list is regression only |

Checks: `cargo test` for the three crates, `cargo clippy --all-targets -- -D warnings` for them, `cargo fmt --check`,
`pnpm check:ratchets`, `pnpm check:parity`, `scripts/check-discipline*`, and a run of the damaged-database and flag cases
against the real Codex 0.180.0 and 0.181.0-alpha.18. The flag form is passed to the alpha directly, because GOAT keeps `-c`
for prereleases. The full path on a released 0.181.0 is NOT RUN until it ships.

### Plan audit

Round 1 (independent reviewer, 2026-12-24): FAIL, 0 P0, 3 P1, 11 P2. The P1s were the lost flag form and its folder, a
repair that could move a database a live Codex still writes, and progress text cut before redaction. All three and the P2s
are folded in above, or listed under Open Gaps. The lock check goes past the proposed `-wal` time check, which misses
an idle Codex.

### Code review

Round 1 (independent reviewer, 2026-12-24, on 72c75880ca5): FAIL, 0 P0, 1 P1, 5 P2. All six are fixed:

| Finding | Fix | Test |
|---|---|---|
| P1: a key overrode a signed-in Grok subscription | early sign-in only for a slot without an account | `a_key_signs_in_early_only_when_the_active_slot_has_no_account`, `a_signed_in_account_is_not_replaced_by_the_key` |
| P2: the late `-wal` move could take a healthy database's log | removed | none, the window is between two system calls |
| P2: the skill-limit start repaired after any listing failure | only when Codex closed before it answered `initialize` | `reading_a_bots_skill_limits_repairs_only_a_codex_that_did_not_start` |
| P2: `config.toml` was read on the async runtime | read inside `spawn_blocking` | none, no change in behaviour |
| P2: waiting MCP progress outlived its turn | dropped when the turn ends | `progress_ends_with_its_turn` |
| P2: a tool titled like a media row became one | the call remembers its tool name | `a_tool_titled_like_a_media_row_is_not_media` |

Each test failed before its fix.

`check-discipline` reads only committed code, so its clean result before 72c75880ca5 covered none of this change. On that
commit it reports one wall-clock line in a test. The line builds a start time 60 s in the past and now carries the reason.

Round 2 (independent reviewer, 2026-12-24, on 65021e5bc58): PASS, 0 P0, 0 P1, 1 new P2. All six findings of round 1 are
closed. The new P2, a Grok slot switched during startup, is listed under Open Gaps. The reviewer also started the real
1.0.116 three times in one scratch home: signing in with a key leaves no `auth.json`, so the next start does not take the
key for an account.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `goat/b5ee2d68` | Wave 2 lane W2-L4 | this entry | see the pull request |

## Verification Proofs

Linux, 2026-12-24, on the change with the fixes of review round 1 unless a line says otherwise.

| Check | Result |
|---|---|
| `cargo test -p goat2-engine-codex --test launch_hardening` before the change | 7 of 11 failed, each for the missing behaviour |
| the same after it | 13 passed |
| `await_initialize_tests` before the change | the version test failed; strict isolation passed (regression only) |
| `grok_2_0_25` before the change | the API-key start failed with `did not advertise configured authentication method` |
| `cargo test -p goat2-engine-codex -p goat2-engine-claude -p goat2-engine-acp` | all passed |
| `cargo clippy` for the three crates, `--all-targets -- -D warnings` | clean |
| `cargo fmt --check` for the three crates | clean |
| `check-ratchets`, `check-surface-parity`, `check-client-parity-pairs`, `check-discipline` | 0 findings, no cap changed |
| the new process tests, 50 rounds with 4 busy loops on 4 cores | 0 failures (before review round 1, the three tests added since are not in it) |
| `live_codex_starts_after_goat_repairs_its_database` with the real 0.163.0, 0.180.0 and 0.181.0-alpha.18 | passed on each |
| `live_grok_opens_a_session` with the real 1.0.116 | failed before the sign-in change, passes after it |
| the three crates' tests on 7543b759fba, the merge with `goat2` bd6059e1644 | 2300 passed, 0 failed, 12 ignored |
| Clippy, fmt, ratchets, both parity checks, discipline and `check-layers.py --manifests` on the same merge | clean |

`scripts/disk-preflight.sh` exits 1 on this machine (no kache, no OpenSSL headers). The owner had approved scoped builds.

NOT RUN: macOS and Windows builds and tests, the workspace-wide test run, a released Codex 0.181.0 (it has not shipped), a
signed-in Codex, Claude or Grok turn, and a Claude Code session with the real CLI through GOAT.

## Open Gaps

- Codex's own repair replaces an overlay home's link with a private file, and the next start of that instance is then
  expected to fail with `EntryConflict` (from reading the code, not run). It exists before this work.
- `fork.rs`, `remove.rs` and the provider probe do not repair a damaged database. The next session start does.
- Live voice (`realtime_launch`) takes only a program, so it ignores an instance's launch arguments, these flags included.
- The repair's lock check: the host can itself have a Codex database open for a moment (the clean-up after a Google
  disconnect), which its own lock check cannot see. A database set to `journal_mode=delete` shows no lock while idle. The
  lock ranges were measured on Linux only.
- On Windows an overlay home is never repaired, because its files can be hard links to the shared home.
- A Grok slot switched between the launch and the `initialize` answer: the process keeps the home of the first slot, while
  the sign-in choice reads the new one. If only the first slot has an account and a key is stored, the turn being started can
  be billed to the key (the `authenticate` request was reproduced with a fake Grok). The next turn restarts on the new
  slot. The fix is to choose from the launched process's `GROK_HOME`, which means passing it through `flavor.rs` and
  `engine/factory_handshake.rs`, outside this lane.
- An expired Grok sign-in next to a key still opens the session the old way, which newer CLIs refuse. Using the key
  there would change who pays without asking.
- A Grok subscription whose CLI refuses `session/new` still needs `cached_token` to be listed. Not observed, because it
  needs an account.
- `earlier_results` of Claude Code is left out until it is documented.
