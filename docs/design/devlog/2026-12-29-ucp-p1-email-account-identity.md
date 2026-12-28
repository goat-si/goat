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
9. **An account id counts only from the check that produced the row.** A Codex session can repeat the id of the account
   before, and a failed limits read keeps the old one.

## Plan audit

Round 1 (independent, `claude-opus-5-6` at high, 2026-12-29): NEAR-PASS, no P0, two P1, seven P2.

- P1 "an address alone can confirm the wrong workspace" gave decision 8. P1 "a stale Codex account id can confirm the
  wrong workspace" gave decision 9.
- P2 accepted: open and cancelled sign-ins (decision 4), the reading of an asked entry (6), a refusal type of its own (5),
  unconfirmed entries and registry agents in the lookup (7), a list of tests.
- P2 declined: moving the default again when a check ends, since a cleared default already lets new work reach the next
  open account. Also declined: a masked address rule for cooldown keys, since an entry without a key keeps its cooldowns
  just the same.

## Limits

- The three calls that take an expectation have no caller in the product yet. The wire contracts and the tool layer are
  outside this change; the Control Registry work passes the expectation in. The shared matching, the masked address rule
  and the automatic move are live now.
- The identity is the one of the host's last check. An account changed outside GOAT is seen at the next check.
