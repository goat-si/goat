# Windows CI: the last two failing unit tests

## Goal

`ci.yml` `lane=windows` on GitHub-hosted `windows-2025` passes every unit test. Run 47993464371
(reported by the owner, 2026-12-08) passed Windows cross-lint and all tests but two.

## Baseline & Audit Evidence

Baseline `origin/goat2` 9465c30fca.

- `probe::support::tests::failure_messages_show_home_paths_from_tilde` (reported): expected
  `~/goat2-test-no-such-dir`, got `~\goat2-test-no-such-dir`. Inferred from
  `crates/goat2-engine-acp/src/probe_support.rs` `redact_home`: it writes `~` plus the rest of the
  path unchanged, so a `Path::join` onto the home keeps Windows' `\`. That is the intended
  behavior (the user sees their real path); the test hard-coded `/`. The `{home}/bin/grok` lines
  already pass on Windows because `redact_home` accepts `/` as a separator there.
- `owner_acl::tests::an_owned_folder_without_write_owner_is_made_exact` (reported): the
  precondition `Pinned::open_with(dir, Dir, PIN_ACCESS).unwrap_err()` got `Ok`. Inferred from the
  Windows access check: the folder's DACL grants Modify only and owner implied rights are
  READ_CONTROL and WRITE_DAC, so WRITE_OWNER can only come from an enabled
  SeTakeOwnershipPrivilege, or an enabled SeRestorePrivilege with the backup-semantics open that
  `open_with` uses. The elevated runner token holds one of them enabled.

## Decisions

- Probe test: build the expectation with `std::path::MAIN_SEPARATOR`; production unchanged.
- Owner ACL: the fallback of `Pinned::open` moves into `Pinned::open_dacl_only` (same behavior).
  The test now (1) hands the folder's owner to this user only when it is someone else (an
  elevated token's default owner is Administrators; setting even the same owner needs
  WRITE_OWNER), then reads the DACL back and requires exactly the two Modify grants with no
  WRITE_OWNER or GENERIC_ALL, (2) proves the DACL-only pin and `make_exact` on it on every token,
  and (3)
  checks `Pinned::open` against the token: without an enabled take-ownership or restore privilege
  the full open must fail with ERROR_ACCESS_DENIED and the pin must not be owner-settable; with one,
  the full open must succeed and the pin is owner-settable. No branch skips an assertion.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_fix_win_ci_2_tests` | fix-win-ci-2-tests lane | the two tests above | see PR |

## Verification Proofs

See the PR description for commands and results on the pushed head.

## Open Gaps

- Confirm on GitHub-hosted `windows-2025` (`lane=windows`) that the privileged branch is the one
  taken there.
