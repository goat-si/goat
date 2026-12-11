# Memory: generated ids refused as card numbers

## Goal
`remember` never fails because of an id GOAT generated itself.

## Baseline & Audit Evidence
Baseline `22663447dd` (goat2, 2026-12-12). Reported: `ci:full` run 48848671933, `Rust tests (core)`,
`forget_removes_an_index_that_cannot_be_opened` failed with `SecretRefused { rules: ["secret_redaction"] }` on the
text "Osprey locker pin WQ9033 noted", which holds no secret.

Observed now: 300,000 random `m-<32 hex>` ids run through `goat2_secret_redaction::redact_text` gave 6
redactions, each a run of 13 to 17 digits inside the hex that passes the Luhn check (for example
`m-6511502419104f0ebfcb2e4b688e1708`, redacted by the `card-number` rule). `crates/goat2-memory/src/store_files.rs`
scans the whole file (frontmatter, `<!-- mem:<id> -->` comments and text) with `scan_for_secrets`, so the
generated id refused the write. Random ULIDs gave no hit in the same run but can hold such a run too.

## Decisions
- The card rule stays as it is (it also catches a card number glued to letters, and the TypeScript redactor
  shares `rules.json`). Generated ids are fixed instead: `generated_hex_id` (`m-`, `s-`, `fg-` ids) and
  `generate_ulid` draw again when a candidate holds more than 12 digits in a row. Every card grammar needs 13
  digits in a row or digit groups split by spaces or dashes, which these ids never contain.

## Verification Proofs
- RED: `cargo test -p goat2-memory --test generated_ids`: `a_generated_id_never_holds_a_card_like_digit_run`
  kept the card-like id before the guard; `the_flaky_memory_id_is_refused_by_the_scanner` pins the root cause.
- GREEN: `cargo test -p goat2-memory -p goat2-secret-redaction` (0 failures, several runs);
  `cargo clippy -p goat2-memory -p goat2-secret-redaction --all-targets --no-deps -- -D warnings` clean;
  `cargo fmt --check`; `node scripts/check-discipline.ts` 0 findings.
- NOT RUN: `cargo clippy` without `--no-deps` (`goat2-host-kit` fails a lint on this baseline).

## Open Gaps
- P2 (review, pre-existing): `source_id` is written into the same scanned comment and defaults to the caller's
  thread id (and Dream passes thread and turn ids), which are hex and can hold the same card-like run. Next step:
  keep the source identity out of the scanned text (or encode it) without exempting real secrets.
