# goat2_win_forge_acp_tests: Windows reds in goat2-host-forge and goat2-engine-acp (parked)

Status: PARKED 2026-12-05 at owner wind-down. No code changed yet; this note records the failure list and
the classification reached so far. First Windows item of the next wave.

## Source

- Probe runs (workflow `.github/workflows/win-rooted-paths-probe.yml`, lane goat2_win_rooted_paths):
  47517154897 (`goat2_win_rooted_paths_probe_red` @ 38f1320200a) and 47517151912
  (`goat2_win_rooted_paths_probe_green` @ e4dc6d4c082). The list below is from 47517151912, job "windows"
  (145665144726), step `cargo test -p goat2-host-forge --lib --no-fail-fast`:
  **209 passed, 46 failed**.
- Base at parking time: origin/goat2 @ 072697fc4d. No new Windows probe was run by this lane.

## B) goat2-engine-acp: integration tests do not compile on Windows

`error[E0433]: cannot find unix in os` at
`crates/goat2-engine-acp/tests/probe_instance.rs:613` (`std::os::unix::fs::symlink(MOCK, &agy)`), inside
`antigravity_signs_in_from_settings_with_the_cli_code` (line ~605), which has no `#[cfg(unix)]` while its
neighbours (lines 61, 64, 243, 559, 702) do.

Classification: **test assumption**. The test names the mock CLI `agy` through a Unix symlink so the
catalog recognises it by name. Fix: either `#[cfg(unix)]` on the test, or (keeps Windows coverage) copy
the mock to an `agy.exe` / `.cmd` shim on Windows if the product resolves the CLI by file stem there.
Check how the product matches the `agy` name on Windows before choosing. After it compiles, rerun
`cargo test -p goat2-engine-acp --no-fail-fast` on Windows: other integration-test failures may hide
behind the compile error.

## A) goat2-host-forge lib: 46 failures

### A1. 43 tests: `std::env::var_os("HOME").unwrap()` panics (HOME is unset on Windows)

Classification: **test assumption**. The test scratch helpers build `$HOME/.cache/goat2/scratch/...`
(AGENTS.md scratch rule) and unwrap `HOME`; Windows has `USERPROFILE`. Fix: one shared helper that uses
`HOME` or falls back to `USERPROFILE` (or `dirs::home_dir` if the crate already depends on it), used by
all four call sites. These tests then need a fresh Windows run; they may expose real failures behind the
panic.

- `crates/goat2-host-forge/src/forge/pr_checkout_tests.rs:23` (`repo()`), 28 tests:
  forge::host::pr_checkout::tests::{checkout_refuses_a_worktree_outside_its_allocated_folder,
  checkout_uses_the_first_remote_when_origin_is_absent, deleted_fork_branch_does_not_create_remote_or_switch_checkout,
  dirty_checkout_is_refused_without_mutation, dropped_staged_fetch_cleans_its_temporary_refs,
  failed_upstream_fetch_leaves_local_checkout_and_refs_unchanged, fork_branch_avoids_parent_ref_conflicts,
  fork_branch_uses_v1_sanitized_head_name, fork_upstream_follows_ssh_origin_without_credentials_in_remote_url,
  fork_worktree_is_reused_and_preserves_same_named_branch, invalid_fork_metadata_leaves_checkout_and_remotes_unchanged,
  lease_race_does_not_leave_a_branch_or_worktree, local_checkout_does_not_overwrite_an_ignored_file,
  local_checkout_fetches_and_tracks_same_repository_head, lock_tests::checkout_does_not_report_ready_for_a_locked_worktree,
  orphaned_branch_configuration_is_a_collision_and_survives_later_failure,
  provenance_distinguishes_pull_requests_with_the_same_head, provenance_marker_with_extra_empty_value_is_not_an_exact_match,
  provenance_unmarked_matching_upstream_local_is_not_reused, provenance_unmarked_matching_upstream_worktree_is_not_reused,
  rollback_preserves_ignored_files_created_in_a_new_worktree, rollback_reports_partial_instead_of_deleting_an_advanced_branch,
  rollback_retains_a_worktree_claimed_by_another_thread, temporary_ref_cleanup_preserves_a_ref_changed_by_another_actor,
  tracking_ref_failure_rolls_back_a_new_fork_remote, tracking_ref_failure_rolls_back_created_branch_and_switch,
  unavailable_pr_fetch_leaves_existing_fetch_head_and_refs_unchanged,
  unrelated_same_name_branch_is_never_advanced_or_retracked}
- `crates/goat2-host-forge/src/forge/pr_writes_tests.rs:19` (`scratch()`), 12 tests:
  forge::host::pr_writes::tests::{action_regressions::expected_head_is_refused_for_non_merge_actions_without_writes,
  cancelling_a_dispatched_write_invalidates_its_pr, concurrent_identical_writes_are_independent_and_publish_invalidations,
  each_host_write_method_dispatches_the_matching_operation, expected_account_mismatch_is_refused_before_write,
  host_refusal_never_dispatches_a_mutation, merge_on_hold_is_refused_before_mutation,
  read_invalidation::a_write_invalidates_cached_timeline_reads_for_other_checkouts,
  review_regressions::github_review_with_revision_remains_available,
  review_regressions::stale_review_revision_is_refused_for_every_non_github_provider_without_writes,
  successful_write_invalidates_cached_read, unknown_write_invalidates_and_is_never_retried}
- `crates/goat2-host-forge/src/forge/helper.rs:2816` (test module `credential_writer_tests::scratch()`), 2 tests:
  forge::helper::credential_writer_tests::{blocked_first_write_rechecks_rotation_and_disconnect_before_sending_any_byte,
  writer_fences_current_rotated_and_disconnected_snapshots_and_redacts_debug}. The panic is in test setup, so
  the credential writer itself has not been exercised on Windows yet; rerun after the fix before calling it clean.
- `crates/goat2-host-forge/src/forge/tests.rs:1373`, 1 test:
  forge::tests::detail_cache_obeys_open_and_merged_ttl_with_account_scopes

Related product line to check (possible product bug, not yet confirmed):
`crates/goat2-host-forge/src/forge/pr_checkout.rs:911` passes `home: std::env::var_os("HOME")` to
`create_worktree`, which is `None` on Windows. The PR checkout passes an explicit `path`, so it may not
matter there; check what `create_worktree` uses `home` for and compare with v1 (`os.homedir()`).

### A2. `forge::git_actions::text_context_tests::temporary_index_preserves_source_timestamp`

Panics at `crates/goat2-host-forge/src/forge/git_actions/text_context_tests.rs:215` with
`PermissionDenied (Access is denied)`: the test calls `set_times` on a handle from `File::open`
(read-only); Windows needs write access to set file times. Classification: **test assumption**. The
product `copy_index` (`git_actions/text_context.rs:70-86`) already opens the destination with
`OpenOptions::write(true)`, so it is fine on Windows. Fix: open the source with
`OpenOptions::new().write(true)` in the test; keep the assertion on Windows.

### A3. Background upstream fetch fails on Windows (2 tests): probable product bug, not yet confirmed

- `forge::git_actions::isolated_fetch::tests::isolated_fetch_updates_behind_count_without_touching_fetch_head_or_working_tree`:
  `isolated_fetch.rs:625` expects `UpstreamRefreshOutcome::Updated`, got `Failed`.
- `forge::vcs_broadcaster::tests::automatic_fetch_interval_lifecycle_enables_disables_and_manual_refreshes`:
  `vcs_broadcaster_tests.rs:79` times out after 30 s waiting for the Remote update with behind_count 1
  (`seen=[]`). This goes through the same `UpstreamFetchCoordinator` fetch.

Both use plain tempdirs (no HOME), so this points at `run_isolated_status_fetch`
(`git_actions/isolated_fetch.rs:406`) failing on Windows: background status fetch (behind count) would
then never work for Windows users. Cause not found yet. Already checked: the alternates env uses `;` on
Windows and C-quotes backslashes (`isolated_fetch.rs:303-334`), which matches git's rules. Next suspects:
the `tmp_objdir-goat-*` quarantine and pack adoption by rename on Windows (`adopt_private_objects`, line
348), the sealed `pack` regular-file trick (lines 504-517), and the `GIT_ASKPASS=""` env (line 43). Next
step: a Windows probe that prints the `err.reason` of the failed fetch (logged only at debug level, line
~203), then a red test on Windows CI before the fix. Compare with v1 `gitIsolatedStatusFetch.ts`. If the
fix touches process spawning or the git env, it needs a full independent review (AGENTS.md review rules).

## Plan for the next wave

1. Test-only branch: A1 helper, A2 open mode, B compile fix. Windows probe, then rerun to see what the
   HOME panics were hiding (especially the credential writer and PR checkout tests). Light check.
2. Product branch for A3 (and pr_checkout.rs:911 if it proves real): Windows red, fix, Windows green; full
   independent review if it touches process spawning, git env or credentials.

NOT RUN: no Windows probe from this lane; no Linux test or clippy run (no code changed).
