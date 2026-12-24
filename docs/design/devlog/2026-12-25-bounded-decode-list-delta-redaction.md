# Bounded picture decoding, cheaper pull request lists, config lock retry and redaction parity

## Goal

- A small file that names a huge picture cannot take gigabytes of memory.
- Reading a pull request list again costs a fraction of the first read and still shows current checks.
- A push or checkout does not fail because another git held `.git/config.lock` for a moment.
- One-time-code URIs and 1Password tokens are redacted, and both computer use guards know the same password managers.

Class C3. Base: goat2 at e7168acd8a.

## Baseline & Audit Evidence

- Read at the base: four sites in the screen and computer use crates decoded a picture without looking at its size first (windows_confine.rs:138,
  direct_cdp/ops_live.rs:198, screen/tabs/annotate.rs:153, screen/contact_sheet.rs:225).
- Observed on GitHub with read-only queries: a 51-row list costs 2 points, its two stack lookups cost 2 more, and the
  answer of those lookups is not used. The light index query of the same 51 rows costs 1, which is GitHub's minimum.
- Read at the base: `updatedAt` alone is not enough to reuse a row, because finished checks and new merge conflicts do not
  move it.
- The Swift list of protected bundle prefixes lacked one entry of the Rust list. No check compared the two.

## Decisions

1. **Decoder.** `goat2-host-screen::screen::bounded_image` reads the header, refuses a side over 16,384 or more than
   64,000,000 pixels, then decodes with a 256 MiB limit on requested buffers. A JPEG's working memory is bounded by the pixel limits only.
   A contact sheet holds at most 128,000,000 pixels in all. Each site keeps the refusal it already had. png_mask.rs and
   image_ingest.rs already read the size first and keep their own limit of 64 * 1024 * 1024 pixels.
2. **List reads** (`list_delta.rs`). The first read sends the recorded queries unchanged. A repeat sends the index query and
   reads by id only the rows whose `updatedAt`, head or base changed. The index names checks, mergeability, review decision
   and labels itself, so those are current.
3. **No-point repeat.** Within 5 seconds a repeat may be answered by one REST request that proves no pull request of the repository
   changed since. It needs GitHub's own clock (the `Date` header) and 60 seconds of quiet before the read, because the search index can
   lag. `refresh: true` always skips this step.
4. **Why 5 seconds.** The web and Android lists do not send `refresh` when a person presses Refresh, so that press can show
   check results up to 5 seconds old. iOS sends it.
5. **Line counts** are kept by head and base commit, and only from an answer that named both commits and the counts together.
6. **Bounds.** 16 pages, 512 line counts, 10 minutes per page, row and count (a row read again may reuse a count of up to 10 minutes), all keyed by the credential's fingerprint.
7. **Config lock.** Up to five tries with waits of 25, 50, 100 and 200 ms plus up to half of each. Only git's lock refusal is repeated.
   Before each repeat the writer checks again that the key is still as it expects. A base that
   the lock holder recorded stays, and the push goes on. The lock file is never removed.
   `git remote add` and `push --set-upstream` do several things at once and are not repeated.
8. **Redaction.** `otpauth-uri` covers plain, JSON-escaped and percent-encoded URIs, also without a secret. The three rules also
   match right after a percent escape or a JSON escape. It is skipped inside compiled
   binaries, where the bare template is common. The two 1Password rules stay on there.
9. **Password managers.** Six bundle ids and six prefixes were added on both sides, and Swift got the one prefix it lacked. A Rust test now compares the Swift lists, so a
   difference fails on every OS.

## Verification

Each new behavior test failed on the base behavior first, then passed.

| Check | Result |
|---|---|
| `cargo test -p goat2-host-forge` | 973 passed, 2 ignored |
| `cargo test -p goat2-secret-redaction` | 23 passed |
| `cargo test -p goat2-host-cua --lib` (umask 022) | 1194 passed, 10 ignored |
| `cargo test -p goat2-host-screen --lib` | 1056 passed, 80 failed; the same 80 fail on the base |
| vitest, packages/secret-redaction | 634 passed |
| clippy with warnings denied, fmt, ratchets, parity, discipline, regex-linear, layers | clean |
| Points in the replay tests | first read 4, unchanged repeat 0, repeat after 5 s or refresh 1, one changed row 2 |
| New query documents against GitHub (read-only) | accepted, rows equal to the full search |

The 80 failures need a browser that starts on the test machine. With umask 002 the cua socket and driver tests refuse their own
temporary folders.

NOT RUN: Swift compile and HelperSafetyTests.swift (no Swift toolchain on Linux).
NOT RUN: browser-backed screen tests, live frames included (see above).
NOT RUN: Windows run of the GDI alpha path. Its test passed on Linux.
NOT RUN: `cargo test --workspace` and the opt-in CI jobs.

## Reviews

- Plan audit (independent): two blockers, both fixed in the plan, passed in round 2. They were the Refresh press on web and Android
  (window cut from 30 to 5 seconds) and the Swift test's own list.
- Code review (independent): no P0 or P1. Its four P2 and five P3 findings were fixed, and round 2 passed at f89e85e61a. The P3 notes it
  left are listed under Open.

## Open

- Web and Android should send `refresh: true` when a person presses Refresh. After that the 5 second window can grow.
- The iOS and Android fallback redactors keep their own rule subsets and do not have the three new rules.
- Hiding a review may not move `updatedAt`. A review state that comes only from such a review can then stay up to 10 minutes.
- goat2-host-media-gen still decodes without a size check. It was left out of this change on purpose.
- When another git records only a base between this push's two writes, its base stays but the ref written here still wins the lookup.
- Two list reads at once may cost one more full read. The rows are correct.
- The contact sheet counts pixels after decoding each picture, so one picture over the allowance exists for a moment.
- One-time-code URIs that are percent-encoded twice are not recognized.
