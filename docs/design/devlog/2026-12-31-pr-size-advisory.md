# PR size is a recommendation

Owner decision, 2026-12-31. PR size has no limit, and 500 net production lines is a recommendation.

- `scripts/check-discipline.ts` prints the `pr-oversized-diff` note above 500 net production lines. It is never a
  finding, for any PR.
- The train exemption for size and the `pr-oversized-diff` directive are gone. A train is still checked against its
  declared manifest and tree.
- File and function caps, the other discipline rules, ratchets, required gates, UI evidence and independent review
  are unchanged.
- Rule IDs in `discipline-allow` comments are not validated, so the three old directives left in Rust files
  (`goat2-aside-acp`, `goat2-host-device`) are inert comments. They stay to keep Rust builds out of this change.

## Proof

- Red first: 3 of 23 tests in `scripts/check-discipline.test.ts` failed on the old script. All 23 pass now.
- The gate runs the base rules and the head rules, so this change also has to pass the old limit.
