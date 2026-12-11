# Ratchets: mobile files over 1000 lines and production Rust unwrap/expect

## Goal

Two zero-dependency CI ratchets in `pnpm check:ratchets`, frozen at the exact counts on `goat2`, so neither number can
grow:

- `mobile-file-lines-over-1000`: production TS/JS files under `apps/mobile/src` over 1000 lines. `file-lines-over-1000`
  (ceiling 0) leaves `apps/mobile` out, so files such as `apps/mobile/src/state/use-composer-drafts.ts` (2112 lines) grew
  unchecked.
- `rust-production-unwrap-expect`: `.unwrap()` and `.expect(` calls in production Rust under `crates/*/src`.

## Baseline & Audit Evidence

Baseline: `goat2` at `9613e0d610` (2026-12-11), the ceilings in `scripts/ratchets.json`. Observed with
`measureRepoRatchets` and `pnpm check:ratchets`:

| Ratchet | Count at `9613e0d610` | Count at `ef7957215c` (work started) |
|---|---|---|
| `mobile-file-lines-over-1000` | 27 files (largest: `use-composer-drafts.ts`, `lib/threadActivity.ts`, both over 2000 lines) | 27 |
| `rust-production-unwrap-expect` | 2113 sites (594 `.unwrap()`, 1519 `.expect(`) | 2075 (578, 1497) |

The 8 commits between the two added 38 production panic sites. Audit of the existing Rust masker
(`rustProductionMask` in `scripts/lib/ratchet-source.ts`), observed by measurement at `ef7957215c`:
comments (nested block comments too), strings, raw strings and char literals are masked correctly, and no
`#![cfg(test)]` files exist. It drops `#[cfg(test)]` `mod`/`fn` items only:

- 29 hits sat in other `#[cfg(test)]` regions (impls, statics, uses, blocks, statements, fields).
- 118 hits sat in files loaded only by `#[cfg(test)] mod x;` (112, for example `test_support.rs`, `testkit.rs`,
  `fake.rs`) or by test-named files under `src/` (6, `pr_writes_*_regressions.rs` and `tests_dispatch.rs`).

With only the masker the count would have been 2222; masking the other cfg(test) regions gives 2193, and dropping the
test-only files gives 2075.

## Decisions

- Both new ratchets get their own exclusions; the shared masker is unchanged, so the baselines of the ratchets that already
  use it stay where they are. A follow-up may move the other Rust ratchets onto `rustProductionCode`.
- A file stays production when a production module also loads it with a plain `mod`. That covers a feature-gated
  `cfg(all(any(test, feature = "test-support"), unix))` module, and source that integration tests under
  `crates/*/tests` include with `#[path]` (`goat2-host-terminal/src/terminal/fake_core.rs`,
  `goat2-screen-cell/src/isolation.rs`).
- The mobile ratchet uses the existing `isProductionApp` exclusions (`*.test.*`, `*.spec.*`, `__tests__/`, test folders,
  `.d.ts`, generated files). No test helper, fixture or testkit under `apps/mobile/src` is over 1000 lines today.
- `measureRepoRatchets` builds its empty finding lists from `RATCHET_IDS`, which keeps `scripts/lib/ratchets.ts` under its
  own budget (999 -> 986 lines).
- An independent review (Codex `gpt-6.1-terra`, high) of the first cut found 0 P0/P1 and three P2s, all fixed before
  the PR: a comparison in a cfg(test) match arm read as generics, plain `mod` declarations inside inline modules
  missing from the production guard, and `src/bin/*.rs` not treated as crate roots. The counts did not move.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2-ratchets-mobile-lines-rust-unwrap` | ratchet hygiene lane | this entry | one commit on `9613e0d610`; SHA in the PR (2026-12-11) |

## Verification Proofs

On the PR head (one commit on `9613e0d610`):

- `node --test scripts/lib/ratchets.test.ts` -> 22 pass, 0 fail. The new tests failed before the code existed and after
  each review case was added. Disabling the cfg(test) region masking, the test-only file closure or the generics guard
  each breaks exactly its test.
- `pnpm check:ratchets` -> exit 0; `rust-production-unwrap-expect 2113 / 2113`, `mobile-file-lines-over-1000 27 / 27`.
- `pnpm -r typecheck`, `pnpm check:parity`, `pnpm check:i18n`, `node scripts/check-discipline.ts`, and the apps/web
  vitest file `src/lib/ratchets.test.ts` (9 pass) -> exit 0.

NOT RUN: cargo (no Rust changed); full CI lane (fast CI on the PR is the gate).

## Open Gaps

- Lower both ceilings as files are split and panic sites are replaced (`node scripts/check-ratchets.ts --lower`).
- `.expect(` also counts custom methods named `expect` (one today: `crates/goat2-engine-claude/src/bin/fake_claude.rs`).
