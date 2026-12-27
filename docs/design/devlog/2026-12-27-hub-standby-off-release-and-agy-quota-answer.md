# Standby off releases a waiting Hub revision, and agy's quota answer is a limit (2026-12-27)

Issues #7510 and #7517, one branch: `fix/createbot-standby-off-and-agy-quota-failover`, from `goat2` 2b747c0bf5.

## #7510: a revision that waits for a copy nobody makes

With `hubStandbyReplication` off no pass copies the Hub, but only a certified copy ended a waiting revision
(`hub.dirty`). A revision left from before therefore stayed, and creating, archiving or restoring a bot ran one full copy
under a 10 s limit. A large archive or an absent peer refused it every time.

- The Hub owner that also leads the record now lets such a revision go while copies are off: in the coordinator pass, before an
  ordinary bot write, and before a roster edit (`transfer/standby.rs`, `release`). No archive is exported or sent.
- Only `HubCommand::Clean` ends a waiting revision, and the rules for applying entries are frozen: an automatic record accepts
  no format but 4, so a new command or a looser `Roster` rule would leave older machines with another record. The release
  is therefore a `Clean` whose receipts carry `HUB_NO_COPY_DIGEST` (64 zeros). No archive hashes to it, and a machine compares its
  stored copy with the receipt before it takes over, on older builds too.
- The receipts are withdrawn at once by publishing the same roster again. An unfinished archive or restore is bound to the
  roster revision, so there its own publication withdraws them.
- `HubState::copies()` is what every reader of verified copies uses now. It leaves such receipts out, so turning copies on
  right after a release still makes a real copy.
- A roster edit whose copy fails or takes too long says so, and the host logs the reason.
- With copies on nothing changes: a new bot still needs its waiting revision certified.

## #7517: the quota notice as an answer

#7508 reads limits from prompt errors. The issue shows agy 1.6.4 ending the prompt normally, with only its notice as the last
message. The turn then counted as done, which also ends an account's cooldown, so no failover started.

- A flavor can read a limit from the last message (`AcpFlavor::answer_usage_limit`). Antigravity does when that message is only
  the warning sign, "Individual quota reached." and the known sentences after it. The stated wait becomes the reset.
- The turn fails as a usage limit, with an account signal, wherever a prompt can end: its answer, a deferred end, the idle
  end and the transcript end (`engine/answer_limit.rs`). The existing failover policy decides the rest.
- The check reads the last message on the wire. GOAT merges messages that follow each other, so the notice can sit behind
  other text in one reply.

## Audit

An independent plan audit (gpt-6.1-terra, xhigh) asked for two changes to #7510 and two to #7517.

- Older machines can read the receipts of a release as real until they are withdrawn. Taken: the withdrawal follows at once.
- Copies turned on during a release. Not taken: whatever the edit under way still writes needs a real copy, or the edit is
  refused, as if it had started a moment before the switch.
- A steered prompt that ends on the notice counted its steer as done. Taken.
- An answer that repeats the notice word for word because a person asked for it. Known limit, below.

The code review (same model) found no P0 or P1. Taken: a notice that arrives after an older steered prompt answered belongs to
the newer one. The other three P2 findings are known limits.

## Known limits

- If the owner stops between the release and its withdrawal, older builds list the named machines as holding a copy until the owner
  is back. A takeover to one of them is refused, because no stored copy matches.
- A waiting revision of an owner with no other member left cannot be released with format 4.
- An owner that does not lead the record keeps its waiting revision until it leads. It cannot edit the roster then either.
- An answer whose last message is exactly the notice, sign included, counts as a limit also when a person asked for that text.
  Narrowed later in 2026-12-27-issue-7517-agy-quota-autoswitch.md.
- Copies turned on after a roster edit began and before it sealed: the edit ends with an unknown outcome, as before this change.
- An edit cancelled half-way with copies on, then copies off: a new edit within the next coordinator pass can still try one copy.
- The raw agy answer of #7517 was not captured. The test uses the text in the issue.

## Verification proofs

On bc6eaf3105 unless noted, macOS arm64:

- Before the fixes, the new CreateBot test failed with `brain_fenced` ("The Hub or its bot roster changed or is unavailable.") and
  the new agy test ended the turn as done. The controls (copies on, quoted notice) passed.
- `cargo test -p goat2-engine-acp`: all passed.
- On 48c2fad681, whose Hub code is the same: `cargo test -p goat2-control -p goat2-host-mesh -p goat2-host-bot`, the host-core
  roster and account tests, and `goat2-host` `account_moves` and `account_health`: all passed.
- Clippy with warnings as errors on the four changed crates, `cargo fmt`, `check-discipline`, `check:ratchets` (no baseline raised),
  `check-layers` and `git diff --check`: passed.

NOT RUN: a real agy account at its quota, a real Hub fleet over a slow link, a mixed-version fleet, the full workspace suite.
