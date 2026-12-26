# lane=full: the host-crates bucket after goat2-host-cua

## Goal

CI `lane=full` run 51928217199 failed in `goat2-host-cli` and hung in `goat2-host-cua` (fixed in #7486), so no crate after
`goat2-host-cua` ran. Every one of them passes with the setup of `ci.yml`.

## Baseline & Audit Evidence

Baseline `a88ad41371`, 2026-12-26, observed on Linux x64 with the helpers of the step "Build screen-cell and sandbox-exec
helpers for host tests" and `GOAT2_BROWSER_HELPER_SANDBOX=0`, `goat2-host-cli` and the 29 crates after `goat2-host-cua`, six test
threads: 11739 passed, 15 failed, 37 ignored.

| Test | Cause |
|---|---|
| cli `a_write_without_an_answer_is_unknown_and_names_its_request_id` | Product fault, see below. Rare: it failed in a later run |
| cli `update_apply_carries_the_ml_dsa_policy_into_the_update` | #7444 built the ML-DSA-65 key in. The test expected a build without one |
| service `a_cached_base_and_a_signed_patch_replace_the_archive_download`, `a_feed_with_another_sums_name_downloads_the_full_archive` | #7444 too: the tests' own key is not the built-in one, and a feed without a place for the ML-DSA-65 signature is refused |
| screen `coordinate_tap_dwells_between_touch_begin_and_end_and_is_not_screen_confirmed` | #7455: input is refused until an observation names the app. The script tapped without one |
| mcp-dispatch `startup_context_is_limited_to_the_selected_bot_chat` | The test read the context while the run still wrote. The host gives none for a log that moves |
| mcp-dispatch `memory_v2_frozen_l1_per_turn_recall_dedup_receipts_and_slash_skip` | The test read the receipt before the host kept it |
| worktree-runtime `a_dry_run_uses_a_recent_size`, `a_low_disk_and_the_size_limit_shorten_the_wait_to_two_hours` | The actor wrote `session_alive` again after the test had cleared it |
| device `an_agent_gets_no_picture_of_an_android_phone_that_does_not_name_its_app` | The fake phone took the serial of a running emulator, and adb reached that one |
| engines `what_a_person_installs_counts_where_it_was_written`, projects `a_program_that_a_session_swaps_while_the_start_waits_does_not_start` | The tests found the Codex and Claude of the machine |
| service `an_installed_service_is_started_through_its_manager`, `a_running_app_and_a_command_inside_the_host_block_a_real_run` | Only with `umask 0002`. They pass with 022, no change |
| mcp-dispatch `a_restart_never_starts_a_thread_the_person_took_back`, `a_transfer_cut_by_a_restart_is_sent_again` | Unknown, see Open Gaps |

The two `headless_browser_host_tests` reported as failures pass with this setup.

## Decisions

- `goat2 cloud` printed a failed step's request id after redaction. A random id can hold digits that read as a card number, and
  then a part of it was hidden. The person could not repeat the command with `--request-id`, which is what keeps a step from
  running twice. An id that the CLI made is now
  printed whole. One that the person gave is redacted, also after a success, and the advice then points at it without printing it.
- No signature or key check changed. The update test signs a release with a new Ed25519 key in a process of its own: require
  refuses it for the missing ML-DSA-65 signature, prefer stages it.
- The refusal of a feed whose sums have another name is kept and now has an assertion.

## Verification Proofs

Before, on the baseline: `cargo test --locked --no-fail-fast` with `-p` for `goat2-host-cli` and each crate after `goat2-host-cua`
-> the counts above. The same command on the final commit is in the pull request.

## Open Gaps

- The two offload tests waited 60 s for the source thread to stop, once, in the first sweep. They did not fail again in 8 runs of
  the whole test binary and 125 runs of their own, also under load. No cause found.
- NOT RUN: macOS and Windows.
