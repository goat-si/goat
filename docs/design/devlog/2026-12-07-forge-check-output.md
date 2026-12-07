# GitHub check output when logs are unavailable

## Goal
Show bounded check-run output and annotations for an admitted failed job when its Actions log is missing.

## Baseline & audit evidence
Baseline `766c8ed7d4c7006e53e6c5cc164c8b095d32a851`. The existing job reader verifies repository, run and PR head before retrieving a log. T3 Code `1516df5c74da` reads check output and annotations for missing logs; Orca `1ff2ea4ccf43` maps annotation fields. See `docs/PROVENANCE.md`.

## Decisions
Keep log tail behavior; use API-base-only metadata reads with redirects disabled and a pinned credential. Bound responses and render CI text as text. Return the original unavailable detail if either metadata request fails.

## Active branch
`goat2_forge_gh06_check_output` (implementation); independent security review is required before landing.

## Verification proofs
- Helper missing-output test failed before implementation; focused helper tests passed after implementation.
- Browser fallback test failed before implementation and passed afterward; demo Playwright flow passed.
- `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated`, `cargo test -p goat2-contracts`, `cargo test -p goat2-host-forge` (304 passed), `cargo clippy -p goat2-contracts -p goat2-host-forge -p goat2-host --all-targets -- -D warnings`, `pnpm -r typecheck`, `pnpm check:ratchets`, and `cargo fmt --check` passed on implementation `4bbe6f12d8`.
- `cargo test -p goat2-host --test forge_wiring`: 62 passed, one timed out (`vcs_live_status_capability_subdir_edits_cli_git_and_auto_fetch_interval`); the new check-output WebSocket assertion passed. The failed case passed when rerun alone. The full suite remains red.
- NOT RUN: failing-first host test; independent terra xhigh review.

## Open gaps
Review token-bearing API transport, output limits, and the same-head admission on the final branch before landing.
