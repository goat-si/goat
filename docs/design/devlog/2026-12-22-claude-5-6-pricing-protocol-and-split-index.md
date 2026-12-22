# Claude 5.6 pricing, protocol parity and split-index isolation (P0-04)

- Branch `fix/claude-5-6-pricing-protocol-and-split-index`, base `goat2` at `4875288b9fdc3105bd3100295a6a36ada1ffa3d6`.
- Work class C2 (engine pricing, driver protocol, worktree index isolation). No change in
  `crates/goat2-host-core/src` or `crates/goat2-host/src`.

## Evidence from Claude Code 2.1.355

The published `linux-x64` package was unpacked into the lane scratch folder and run signed out.

| Question | Answer of the 2.1.355 binary |
|---|---|
| `--thinking` values | `enabled`, `adaptive`, `disabled`. `between_tools` is refused at startup. |
| `--thinking-display` values | `summarized`, `omitted`, `highlights`. `titles` is refused at startup. |
| `stoppedByMessage`, `outsideLoop`, `supportsThinkingOff` | present in the binary |
| `schema_enforcement_failed`, `thinking_title` | not present; handled for later releases |
| A wakeup set outside a loop | is a real pending timer that fires |

## Plan

1. **Pricing** (`usage_ledger/pricing.rs`): `claude_pricing_with_cache_read`; Opus 5.6 at 4 / 20 with cache read
   0.20, Sonnet 5.6 at 2 / 10 with cache read 0.10; every older Claude entry keeps 0.10x. Tests: rates, a full cost
   estimate, Bedrock, Vertex and `[1m]` names, inheritance by 6.0, and 5.5 unchanged.
2. **Thinking** (`launch.rs`, `launch/build.rs`, `catalog.rs`, `models.rs`, `engine/factory.rs`):
   - `build_launch` folds `--thinking` and `--thinking-display` (both spellings) and writes each at most once.
     Display keeps `summarized`, `titles`, `omitted` and the CLI's own `highlights`; anything else falls back to the
     default. `showThinkingSummaries` is set for all but `omitted`.
   - `CompiledModel.mandatory_thinking`: a catalog model without a `thinking` toggle (also under its Bedrock, Vertex
     or `[1m]` name), or one the instance's probe reported with `supportsThinkingOff: false`. The probe result is
     kept per instance beside the model routes and applied where the route is applied. Such a model drops
     `alwaysThinkingEnabled: false` (option and `--settings`) and `--thinking disabled|between_tools`.
   - A live process started with thinking off is reopened, not switched with `set_model`, when only one of the two
     models can run with thinking off (`thinking_limits_differ`, both switch paths).
   - Title-only thinking blocks become reasoning items; title and text are `title\n\ntext`, live and completed.
3. **`schema_enforcement_failed`** (`engine/results.rs`): message plus a `Failed` outcome even when the error text
   contains "cancel" or "interrupt".
4. **`stoppedByMessage`** (`items/summary.rs`, `engine/inner_messages.rs`): Glob and Grep only; VT removed, control
   characters and whitespace runs collapsed, scrubbed, then cut to 200 characters.
5. **`ScheduleWakeup`**: classified explicitly; `outsideLoop` gives the summary. A `loop` task tied to such a call
   (by `tool_use_id`, in either arrival order, and in later `background_tasks_changed` lists) counts as background
   work until its `scheduledFor` time plus 60 seconds, and not at all when that time is unknown. `cron` and
   `scheduled` tasks always count.
6. **Index isolation** (`worktree/isolated_index.rs`): after copying, read the copy's extensions; a `link` extension
   names the shared index, which is copied from beside the live index (no symlink, regular file, `0600`). A shared
   index that is missing means git replaced the index in between: wait briefly for `index.lock`, retry once, then
   return the error. The private folder is owned by a guard from its creation, so every exit removes it.
   `restore_core/verify.rs` writes through the copy, so its git commands also turn split-index writing off.
7. **Fake CLI version** 2.1.355 and an ignored smoke test for the two confined launches.

No function named `write_copy` and no exit code 3 path exist at the base commit; item 6 applies that requirement to
the copy step.

## Audit (round 1, independent, Sonnet 5.6)

| Finding | Outcome |
|---|---|
| P1: a live `set_model` could leave a 5.6 model on a process started with thinking off | Fixed: the switch reopens the process. The launch arguments and the recorded launch settings decide it. |
| P1: dropping the wakeup's task lets cleanup end the process before the timer fires | Fixed: the task counts until the wakeup is due. |
| P1: `titles` is refused by 2.1.355, and the base rewrote it to `summarized` | Kept as specified and confirmed by the coordinator: `titles` and `highlights` pass through unchanged, so the CLI's own error is shown for a value it does not know. |

## Findings on the way

- Restore verification runs `git add -A` on the isolated index. With `core.splitIndex=true` git 2.43 then wrote a new
  `sharedindex.*` into the live git directory. Its three index-writing commands now pass `NO_SPLIT_INDEX`.
- Git reads `<git dir>/sharedindex.<oid>` first and the file beside `GIT_INDEX_FILE` second, so the copy matters
  once the live file is pruned. The test removes the live file to prove it.
- Claude Code 2.1.355 reports `supportsThinkingOff: false` for Opus 5.6 and Sonnet 5.6.

## Verification

- `cargo test --locked`: `goat2-host-engines usage_ledger` 103 passed, `goat2-engine-claude` all targets passed,
  `goat2-host-worktree` 341 passed, `goat2-parity --no-run` built.
- Clippy with `-D warnings` on the three crates, `cargo fmt --check`, `check-layers.py --manifests` and
  `pnpm check:ratchets` passed.
- With ten of the new behaviours switched off, twelve tests failed. Restored, they pass.
- The ignored smoke test passed against the published 2.1.355 binary, signed out: both confined launches start and
  answer `initialize`.
- `isolated_index` tests: 50 runs with a busy loop on each of four cores, no failure.
- `process::scan::tests::a_scan_finds_the_launchs_processes_and_nothing_else` failed once in three full package runs, while other
  work ran on the machine. This branch does not touch it. It then passed 25 runs alone and 6 with the whole library.
- NOT RUN: a signed-in turn, so no live thinking title, `stoppedByMessage` or `outsideLoop` result was seen. Windows
  and macOS builds. The parity suite itself (built only).

## Review (independent, Sonnet 5.6): pass, no P0 or P1

Reported, not changed:

- P2: Claude's own `errors[]` text still comes before the fixed schema message, as for every other terminal reason.
- P2: the retry test needs its helper thread to run within the one second lock wait.
- P2, older than this change: `worktree/snapshot.rs` writes index copies without `NO_SPLIT_INDEX`, so with
  `core.splitIndex=true` it can still add a `sharedindex.*` file to the live git directory.
- P3: a failed `set_config` rolls back the model id but not `mandatory_thinking`, with no visible effect found.
- P3: a second title inside one thinking block has no line break before it while it streams.
- P3: `--max-thinking-tokens 0` in the launch arguments still reaches a model that always thinks.
