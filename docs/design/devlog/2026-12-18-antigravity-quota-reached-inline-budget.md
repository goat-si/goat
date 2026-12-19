# Antigravity quota-reached recovery and inline media budget

## Goal
An Antigravity turn that stops on a quota whose error says only "quota reached" (no HTTP 429, no
`RESOURCE_EXHAUSTED`) ends as a usage limit instead of a process restart, in both the ACP engine and
Antigravity CLI image generation. The cumulative media one prompt inlines is capped at 24 MiB, and that
cap is what Antigravity models advertise to the client.

## Baseline & Audit Evidence
Baseline `origin/goat2` `be6d36cf867` (2026-12-18).

- Inferred from code: `crates/goat2-engine-acp/src/agents/antigravity_recovery.rs` `is_quota_exhausted`
  matched `quota exceeded`, `quota exhausted`, `model quota`, 429 and `RESOURCE_EXHAUSTED` markers but
  not a plain "quota reached". `classify_prompt_error` then returned `None`, and
  `Antigravity::restart_after_prompt_error` fell back to restarting the process on `-32603`.
- Observed earlier (`2026-12-08-run-as-node-leaks.md`): the installed CLI reported "Individual quota
  reached" with no status code.
- Inferred from code: `crates/goat2-host-media-gen/src/byos/antigravity_cli.rs` classified a structured
  `AGY_ERROR` as quota only for `RESOURCE_EXHAUSTED` or 429, and the no-image response path only for
  "quota exceeded/exhausted"; "quota reached" fell through to `provider_error`. The plain stderr path
  already matched any "quota".
- Inferred from code: `ANTIGRAVITY_MAX_TOTAL_INLINE_MEDIA_BYTES` (30 MiB) is used only in
  `antigravity_prompt.rs` (inline budget, `video_input`/`audio_input` `max_total_bytes`) and
  `antigravity_account_media_tests.rs`. The generic ACP 30 MiB caps in `engine/shared_prompt.rs` and
  `probe_models.rs` are separate. TypeScript tests that mention 30 MiB use hand-written fixtures.

## Decisions
- Add "quota reached" to the ACP quota markers. Unrelated `-32603` errors (including ones that mention
  "quota" or "reached" alone) stay unclassified and keep the restart path.
- In media gen, one `is_quota_stop_text` helper (quota reached/exceeded/exhausted) serves the structured
  and no-image paths. A structured quota stop without 429 gets a message that does not claim 429.
- Inline media budget 30 -> 24 MiB (32 MiB once base64-encoded). Images are inlined first and count
  toward it but are bounded only by their own 10 MiB per-image and 50 MiB per-message caps;
  audio/video past the budget stays path-only without aborting the turn, and the client sees the
  lower `max_total_bytes`.
- Deferred: a count-based fallback in `usage_antigravity.rs` for buckets without
  `remaining_fraction`. No observed `/usage` output carries count fields, so a fallback would guess
  the wire shape; revisit when such output is seen.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_antigravity-quota-inline-budget` | Antigravity quota lane | engine-acp recovery + prompt budget, host-media-gen classifier | see PR (2026-12-18) |

## Verification Proofs
- Red on baseline code (new tests only): ACP `quota_reached_without_429_or_resource_exhausted_classifies_as_quota_without_restart`
  and `video_inline_budget_respects_20mb_item_and_24mb_cumulative_cap` failed; media gen
  `structured_quota_reached_without_429_or_resource_exhausted_is_quota_exceeded` and
  `response_text_quota_reached_is_quota_exceeded` failed; the unrelated-error guards passed.
- Observed now, on the branch head before push (2026-12-18):
  - `cargo test -p goat2-engine-acp -- --skip agents::grok_sign_in::tests::timeout_kills_grandchild_process_group`
    -> exit 0; lib 781 passed, every integration binary ok (antigravity 54 passed / 1 ignored as before).
  - The skipped test hung (> 10 min, blocked FIFO open) inside the full parallel run on a loaded Mac; run alone
    (`cargo test -p goat2-engine-acp --lib -- --exact <that test>`) it passed in 0.43 s. It is Grok sign-in
    code this change does not touch.
  - `cargo test -p goat2-host-media-gen` -> exit 0; 56 passed.
  - `cargo clippy -p goat2-engine-acp -p goat2-host-media-gen --all-targets -- -D warnings` -> exit 0;
    `cargo fmt --check` on both crates -> clean.
- No other crate references `ANTIGRAVITY_MAX_TOTAL_INLINE_MEDIA_BYTES`.
- Review: one independent round (xai/grok-4.7, high): PASS, no P0/P1; its P2 (the constant's doc
  comment overstated a 32 MiB per-prompt guarantee that images can exceed) is fixed in this change.
- NOT RUN: Windows, live Antigravity CLI turn hitting a real quota, PR opt-in CI (`ci:rust-test`).

## Open Gaps
- Count-based usage buckets (deferred above).
- A relative reset hint such as "resets in about 128 h" is not turned into a reset time: only an
  RFC 3339 `quotaResetTimeStamp` is. The quota stop still surfaces, without a reset time.
