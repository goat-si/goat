# Track C-3: Shared ACP Engine Parity (Prompt Errors, Plan Mode, Reply Images, Live Plan)

## Goal

Every agent GOAT runs over ACP gets the same basics, without code of its own:

1. A prompt the agent refuses because the account is signed out asks for the sign-in, and one refused for a used-up limit says so with the reset time. Before, agents without their own error reading (registry agents, Devin, Aside, fx) only showed the raw error.
2. The Plan mode control of an account shows what that account's agent supports, not what another account of the same agent supports.
3. An image in the agent's reply stays in the thread, and the agent's checklist updates while it works.

## Baseline & Audit Evidence

- **Baseline commit:** `5fdcd83582` (`origin/goat2`), audited 2026-12-29. Findings are read from that commit unless a source is named.
- The brief named `crates/goat2-engine-acp/src/updates.rs` and `registry_engine.rs` in the same folder. The files are `crates/goat2-engine-acp/src/items/projector/updates.rs` and `crates/goat2-host-engines/src/engine/acp/registry_engine.rs`.
- `crates/goat2-engine-acp/src/engine/shared_prompt.rs:490-545`: a failed `session/prompt` asked only the flavor. `flavor.rs:920` and `:1135` answer None by default, and only Grok and Antigravity override them.
- `crates/goat2-host-engines/src/engine/acp/registry_engine.rs:350-355`: `values().any()` over every account that shares the engine (`registry.rs:450` keeps one engine per agent id).
- `crates/goat2-engine-acp/src/items/projector/updates.rs:34` returned before anything was kept when a message had no text, and `:300-318` wrote the todo list only at the end of the turn.
- `crates/goat2-host-core/src/core/actor/waits.rs:286`: any running row makes the host treat the turn as waiting on work, which turns off the notice that the provider went silent.

## Decisions

1. **Ownership of error reading is explicit.** `AcpFlavor::reads_account_failures` is true for Grok and Antigravity by default. The shared reading is in the new `crates/goat2-engine-acp/src/engine/shared_account.rs`, so `shared_prompt.rs` stays under 1000 lines. Antigravity answers None on purpose for a full model or a passing 401, so a fallback on None alone would have closed healthy accounts (found by both plan reviews).
2. **Order of the shared reading:** HTTP 401 or a message that itself says the sign-in was refused, then quota words and 429, then ACP's `-32000`. Quota words win over `-32000` because `usage_limit.rs:377-382` already ranks them so for the account signal, and servers use that code for general errors too.
3. **An error that quotes a tool or an MCP server says nothing about the account.** That now also holds for the account signal, which the host uses to close an account.
4. **`EngineFactory::supports_plan_mode` takes the instance id.** One method instead of an old and a new one. This needed one-line signature changes in the Codex, Claude, OpenCode and test factories, outside the brief's file list; the launching thread confirmed that no sibling lane works in the host files, and the open Codex/Claude lane does not touch those two factory files.
5. **A reply image is a finished tool row named `image_gen.imagegen`**, as Codex shows the images it makes. The host stores images only from tool output, and the web app shows only known image tools once a turn is folded (`apps/web/src/timeline/messages-timeline/workGroupRows.ts:26`).
6. **The live list is a finished row written again under one id and ordinal**, as Codex does, never a running row (see `waits.rs:286` above). The first list waits for the next update when it arrives beside a running tool, and the end of the turn always writes the list once more. Both keep existing tests as they were.
7. **`policy.rs` is unchanged.** Reads outside the workspace do not ask, and the test `reads_never_ask` pins that rule from GOAT 1, so there is no fix that keeps the existing tests.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/track-c-shared-acp-engine-parity` | Track C-3 shared ACP lane | `crates/goat2-engine-acp`, `crates/goat2-host-engines`, `crates/goat2-engine-api`, plan mode signature in the Codex, Claude and OpenCode factories | `ec60262328` (code, with `goat2` at `f927f85b7b` merged) + this entry (2026-12-29) |

## Verification Proofs

- **Red first (observed):** the new tests were added with only the empty trait methods in place. 8 tests of `goat2-engine-acp` and 3 of `goat2-host-engines` failed on behaviour. After the first review 5 more failed before its findings were fixed.
- **On `ec60262328` (observed 2026-12-29):**
  - `scripts/disk-preflight.sh` -> ok
  - `cargo test --locked -p goat2-engine-acp` -> exit 0, no existing test changed
  - `cargo clippy --locked --all-targets` for `goat2-engine-acp`, `-api`, `-codex`, `-claude`, `-opencode` and `goat2-host-engines` with `-D warnings` -> exit 0
  - `cargo check --locked --workspace --all-targets` -> exit 0
  - `cargo fmt --all -- --check`, `python3 scripts/check-layers.py --manifests`, `node scripts/check-ratchets.ts` -> pass
  - 0 `.dSYM` bundles, no change in `crates/goat2-host-core`
  - `cargo test --locked -p goat2-engine-api -p goat2-host-engines -p goat2-engine-codex -p goat2-engine-claude -p goat2-engine-opencode` -> 3 failures, none from this branch:
    - `plugins_are_scoped_and_declared_paths_cannot_escape_install` and `linked_worktrees_share_project_plugins_only_with_valid_backlinks` (`crates/goat2-engine-claude/tests/skill_discovery.rs`) fail the same way on `f927f85b7b` without this branch, on the same Mac.
    - `a_forced_close_kills_a_group_that_ignores_term_without_the_grace` (`crates/goat2-engine-opencode`) has a 1.5 s limit and failed twice while many crates were tested together. It passed 5 of 5 runs alone and 4 of 4 runs of its whole crate.
- `cargo test --locked -p goat2-host-core --lib -- plan` -> 13 passed, on `56ec328389` (before the `goat2` merge).
- **Reviews (reported by the reviewers, Gemini Neon high, read-only):** plan audit in 2 rounds, 1 blocker left and fixed in the plan. Code review round 1 on `388f1075e7`: 2 P1, 4 P2, 1 P3, all fixed. Round 2 on `56ec328389`: PASS, 0 blockers. An Opus 5.6 design check of the plan changed 3 of 4 decisions. After round 2 only the move into `shared_account.rs`, the default of `reads_account_failures` and the `goat2` merge followed, without another review.
- `NOT RUN:` the full `goat2-host-core` and `goat2-host` suites, Windows and Linux builds, a live turn with a signed-out or limited account.

## Open Gaps

1. **P2:** Aside's own classifiers (`classify_aside_prompt_auth_error`, `classify_aside_prompt_usage_limit`) are bound in `agents/aside.rs` by its own lane. That flavor also has to return true from `reads_account_failures`, or the shared reading follows Aside's. Until then Aside uses the shared reading.
2. **P2:** lists of ACP `plan_update` still appear when the turn ends. The agent can remove such a plan, a written row cannot be taken back, and `plans_are_replaced_and_removed_by_id` pins the behaviour. GOAT 1 showed them live. Next step: decide how a removed list should look, then drop the exception.
3. **P2:** a message of only an image does not count as output of a model step in `crates/goat2-engine-acp/src/engine/turn.rs:211`, so a steer sent right after it can settle one step late.
4. **P3:** images an agent sends only as a URI, and images in a subagent's messages, are still not shown.
5. **P3:** text after an image joins the reply above it, so the order "image, then explanation" is not kept.
6. **P3:** the web banner keeps the old steps when an agent empties its list (`apps/web/src/composer/threadComposerBanners.ts:114`).
7. **P3:** an agent that answers unrelated errors with `-32000` makes GOAT ask for a sign-in. Opening a session already reads the code that way (`crates/goat2-engine-acp/src/engine/support.rs:154`).
