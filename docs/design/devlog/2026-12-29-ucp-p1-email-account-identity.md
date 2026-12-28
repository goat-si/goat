# Email-based account identity inside the host (UCP P1, PRD PR-6)

## Goal

A caller that means one account can say so with its full address, and the host acts only on an entry it knows is signed
in to that account. Two accounts that look alike when masked (`b•••@gmail.com`) are never taken for each other, and no
answer, message or debug text carries the full address.

Work class C4 (sign-in and account selection). Branch `feat/ucp-p1-email-account-identity` into `goat2`.

## Baseline & Audit Evidence

Baseline `531bb3e7db`, read on 2026-12-29. Paths are under `crates/goat2-host-engines/src/providers/`.

- Entries of one provider are already compared by address and workspace inside the host: `account_health.rs:696`
  (`same_account`), used by `account_select.rs:132` and `sign_in_check.rs:202`.
- No caller can say which account it expects. `account_edit.rs:73` (`SetDefault`) checks that the entry exists, is on and
  is not paused, then writes its id. Agents see entries by id and masked address only, so a wrong guess is written silently.
- `sign_in_check.rs:690` ends a duplicate sign-in as failed and names the other entry by id and name. Nothing says
  whether that entry has the account the caller wanted.
- `goat2_contracts::usage_account_identity` accepts `b•••@gmail.com` as an address. Two entries whose provider reports
  masked addresses would count as one account.
- `account_select.rs:537` moves the default by itself after a sign-out. It reads the last row of each entry, also of one
  whose new sign-in is still being checked, so that row can name the previous account.

## Decisions

1. **`AccountExpectation` holds a full address**, trimmed and lowercased, and optionally the provider's account or
   workspace id. A masked or incomplete address makes no expectation. Its `Debug` prints no address, and it has no
   serialization.
2. **`AccountMatchOutcome` has four answers.** `Matched`, `AlreadySatisfied`, `IdentityUnconfirmed` with the reason, and
   `Mismatch`. They carry entry ids only.
3. **One reading of "who is signed in"** serves the expectation and `same_account`. An unchecked, signed-out, custom
   endpoint or address-less entry, or one with a masked address, confirms nobody.
4. **An entry with an open or unchecked sign-in confirms nobody**, because its row can be of the previous account. That
   lasts until the next check lands, also after a cancel. The automatic move of the default after a sign-out passes over
   an entry whose sign-in is still open. When no other entry is left the stored choice is cleared, as before, and new
   work still goes to the next open account.
5. **`Providers::set_default_expecting`** checks the identity under the settings lock, in the same step as the write. It
   answers a refusal with the `AccountMatchOutcome` and stores nothing. `edit_account` runs the same code without an
   expectation, so a person's own choice in Settings, also of an API key entry, works as before.
6. **`Providers::sign_in_outcome`** reads an ended sign-in. A duplicate is `AlreadySatisfied` only when the entry it names
   is confirmed as the expected account. The flow itself still ends as `duplicate_account`. When the check asked that entry
   itself, because its row said nothing, that reading counts for this flow.
7. **`Providers::find_expected_account`** finds the entry of one provider by address. While an entry of it cannot be
   confirmed, "nobody has it" is not claimed.
8. **One address with several workspaces needs the account id.** Without it, all three calls answer unconfirmed when
   another entry has the same address and is not known to be the same account.
9. **An account id counts only from a check, never from a session.** A Codex session can repeat the id of the account
   before, and a failed limits read keeps the old one. The id is kept with the check, so a session does not hide it. The
   first item under Limits is the exception.
10. **An entry that cannot be confirmed now can still cast doubt.** When it had the expected address at its last certain
    reading, the address alone is not enough for another entry (decision 8). A sign-out ends that.

## Plan audit

Round 1 (independent, `claude-opus-5-6` at high, 2026-12-29): NEAR-PASS, no P0, two P1, seven P2.

- P1 "an address alone can confirm the wrong workspace" gave decision 8. P1 "a stale Codex account id can confirm the
  wrong workspace" gave decision 9.
- P2 accepted: open and cancelled sign-ins (decision 4), the reading of an asked entry (6), a refusal type of its own (5),
  unconfirmed entries and registry agents in the lookup (7), a list of tests.
- P2 declined: moving the default again when a check ends, since a cleared default already lets new work reach the next
  open account. Also declined: a masked address rule for cooldown keys, since an entry without a key keeps its cooldowns
  just the same.

## Code review

Independent, `claude-opus-5-6` at high, read only, 2026-12-29.

- Round 1 on `2381db7632`: NEAR-PASS, no P0, one P1, four P2. P1: after a cancelled sign-in the record of the sign-in
  before still confirmed the old account. Fixed in `4aade5c3e7` with three of the P2: a session hid the account id, a
  failed check of another entry removed the doubt of decision 8, and a check from before a sign-in counted as a later one.
  The fourth P2 is the first item under Limits.
- Round 2 on `4aade5c3e7`: PASS, no P0 or P1, four P2. Fixed in `0a1c8884d8`, which no reviewer has read: what an entry
  said is dropped when its own sign-in ends during the check, and a sign-out ends the doubt of decision 10. This entry
  answers the third. The fourth is the second item under Limits.

- Reported by the coordinating thread, on `ab4dedefb7`: a second model (Gemini 4 Neon) passed the logic and found one P1,
  the `rust-file-lines-over-1000` ratchet. `account_health.rs` had grown to 1094 lines. The identity code and its tests
  moved unchanged to `account_identity.rs` and `account_identity_tests.rs`, with one line in `mod.rs`. The ratchets were not
  run before the pull request opened.

## Verification Proofs

Observed on 2026-12-29 on macOS.

- Failing first on `531bb3e7db`: `a_masked_address_is_nobodys_address` and
  `the_default_does_not_move_by_itself_to_an_entry_that_is_signing_in`.
- The new calls have no old behaviour to fail on, so the code was broken on purpose, one place at a time: compare masked
  labels, skip the confirmation of the default switch, call every duplicate satisfied, take the last reported account id,
  keep the row after a sign-in opened, ignore several workspaces. Tests failed each time.
- Five tests failed on the source of `2381db7632` and pass with `4aade5c3e7`. Two more failed before `0a1c8884d8`.
- On `0a1c8884d8`: `scripts/disk-preflight.sh`, `cargo clippy --locked --all-targets -p goat2-host-engines -- -D warnings`,
  `cargo fmt --all -- --check` and `cargo check --workspace --all-targets --locked` pass, with 0 `.dSYM`. The `goat2-host`
  suites `account_health`, `provider_account_edits` and `provider_accounts_mcp` pass (22 tests).
- `cargo test --locked -p goat2-host-engines providers::` on `0a1c8884d8`: one run had 2 failures, then four runs of the
  library tests passed with 459 tests each. The two were
  `codex_verifies_cli_identity_and_rejects_other_binaries` and
  `cli_path_discovery_skips_broken_shadows_without_claiming_a_fresh_install`. Both start a script under a two second limit
  in files this change does not touch, and the load was above 20 on 16 cores. That load is the cause is inferred.
- NOT RUN: the full `goat2-host` suite, a real provider sign-in, Linux and Windows.

## Limits

- A check stores its row first and its limits a moment later. When a second check of the entry lands in between and reads
  no limits, the first one's account id counts for the second. It takes a change of workspace outside GOAT in that moment
  to confirm the wrong one. The fix belongs in `refresh.rs`, outside this change.
- After a cancelled sign-in on an entry without a result, the first good check can be passed over. The entry stays
  unconfirmed until the next one.
- The identity is the one of the host's last check. An account changed outside GOAT is seen at the next check.
- The three calls that take an expectation have no caller in the product yet. The wire contracts and the tool layer are
  outside this change; the Control Registry work passes the expectation in. The shared matching, the masked address rule
  and the automatic move are live now.
