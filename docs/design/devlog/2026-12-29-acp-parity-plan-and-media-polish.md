# ACP Parity: Live Named Plans, Image Steps, URI and Subagent Images

## Goal

Close Open Gaps #2 to #5 of [2026-12-29-track-c-shared-acp-parity.md](./2026-12-29-track-c-shared-acp-parity.md) for every agent GOAT runs over ACP:

1. A checklist sent with `plan_update` updates while the agent works, and a list the agent removes leaves the screen.
2. A model step that has only sent an image counts as output when a steer is written.
3. Images sent only as a URI are shown when that is safe.
4. Images in a subagent's messages are shown.
5. Text after an image stays below the image.

## Baseline & Audit Evidence

- **Baseline commit:** `e3c043f6ba` (`origin/goat2`), audited 2026-12-29.
- `crates/goat2-engine-acp/src/items/projector/updates.rs`: only a plain `plan` was written during the turn. A `plan_update` list waited for the turn's end.
- `apps/web/src/composer/threadComposerBanners.ts` and `crates/goat2-client-core/src/feed_projection/todo_list.rs` skipped lists without steps, so the older line of the same plan stayed the current one. Writing removed lists as empty in the engine alone would have left the old steps above the composer. This is also Open Gap #6 of the earlier entry.
- **Correction to Open Gap #3:** the steer settled too early. After a `usage_update`, an image left the step closed for `crates/goat2-engine-acp/src/engine/step_boundary.rs`. A steer written then did not wait for the step's end, and the next text of that same step marked it as read. The new test failed this way before the fix.
- `crates/goat2-engine-acp/src/subagents/events.rs` dropped every image block of a child's message.

## Decisions

1. **A removed list is the same row without steps**, with the explanation "The agent removed this list." No engine event takes a stored row back, and the row keeps its place. The list it had displaced is written after it, so it is the current one again.
2. **Lists stay finished rows.** A running row would count as work the turn waits on (`crates/goat2-host-core/src/core/actor/waits.rs:286`).
3. **The clients read an empty list as the end of that list.** The web change is in state logic, and its result is visible: the banner above the composer goes away.
4. **The projector decides what counts as output.** The step opens when an image was really shown (`assistant_text_seq` moved), so an image GOAT drops changes nothing.
5. **The host never requests an image URL.** `data:` rasters are decoded and checked against their type. An `https:` URL becomes a Markdown image in the reply, which the clients load like one the agent wrote in its text. Refused without a trace: every other scheme (`file:` and `javascript:` included), IP addresses, local and private names, a trailing dot, a sign-in or port in the URL, whitespace, more than 2048 bytes, a declared type that is no raster, and a URL that holds a session secret or the private home, percent-encoded or plain.
6. **An image splits the reply only when text follows it.** A reply that ends with an image stays the turn's answer. The part above an image is marked as a final answer when it is finished, because the web folds short replies without a phase.
7. **A subagent's image is a row of the turn that started the subagent**, with the subagent as its parent item. It does not count as the parent's reply. Each image is shown once, in at most 32 rows for one subagent. Images of children that no subagent has claimed yet share a limit of 32 MiB. Over it the images are left out and the text stays.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/acp-parity-p2-plan-and-media-polish` | ACP parity part 2 lane | `crates/goat2-engine-acp`, list selection in `crates/goat2-client-core` and `apps/web` | `63c4fc1c3d` (code) + this entry (2026-12-29) |

## Verification Proofs

- **Red first (observed):** 11 engine tests, 1 client core test and 1 web test failed on behaviour before the change. After the first code review 4 more engine cases and 1 client core case failed before its findings were fixed. The tests for refused URIs and for the limit on unclaimed children guard new code and passed before it.
- **On `63c4fc1c3d` (observed 2026-12-29):**
  - `scripts/disk-preflight.sh` -> ok
  - `cargo test --locked -p goat2-engine-acp --no-fail-fast` -> exit 0, 52 suites. `cargo test --locked -p goat2-client-core` -> exit 0
  - `cargo clippy --locked --all-targets -p goat2-engine-acp -p goat2-client-core -- -D warnings` -> exit 0
  - `cargo check --locked --all-targets -p goat2-host-engines -p goat2-client-ffi` -> exit 0
  - `cargo fmt --all -- --check`, `pnpm check:ratchets`, `pnpm check:parity`, `python3 scripts/check-layers.py --manifests`, `node scripts/check-discipline.ts origin/goat2 HEAD` -> pass
  - web: typecheck -> exit 0, vitest for `src/composer` and `src/threadStateSeamParity.test.ts` -> 561 passed
  - 0 `.dSYM` bundles, no change in `crates/goat2-host-core`, every changed production `.rs` file under 1000 lines
- **Baseline flake (observed):** the first run on `e3c043f6ba` failed `a_session_the_cli_holds_stays` (`crates/goat2-engine-acp/src/agents/antigravity_disposable/tests.rs`). It passed 3 of 3 runs alone and every later full run.
- **Changed on purpose:** `plans_are_replaced_and_removed_by_id`, `a_markdown_plan_is_a_proposed_plan`, `the_last_written_list_is_the_current_one` and `an_image_in_a_reply_is_kept_beside_its_text` pinned the old behaviour.
- **Reviews (reported by the reviewer, Antigravity Gemini Neon high, read-only):** plan audit with 5 blockers, all folded into the plan. Code review round 1 on `27d493062c`: 1 P1, 2 P2, 1 P3, all fixed. Round 2 on `63c4fc1c3d`: PASS, 0 blockers.
- `NOT RUN:` a live turn with a real agent that sends `plan_update`, images by URI or subagent images, the full `goat2-host` and `goat2-host-core` suites, the full web suite, iOS and Android builds, Windows and Linux builds.

## Open Gaps

1. **P3:** a reply split by an image is two messages. The host keeps the last one as the run's answer (`crates/goat2-host-core/src/core/actor/engine_events.rs`), so a digest or a messenger may get only the text below the image.
2. **P3:** a public name can still lead to a private address when a client loads the image. This holds for every Markdown image an agent writes. A client that asks before it loads remote images would close both.
3. **P3:** the text in the removed row is English, like the engine's other notices.
4. Of the earlier entry, #1 was closed by `25b1c6bcac` (#7726), #6 is closed here and #7 is unchanged.
