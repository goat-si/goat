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
- Generated contracts test, workspace typecheck, ratchets and format check passed during implementation.
- NOT RUN: failing-first host test; independent terra xhigh review. Further Rust gates and final results are recorded in the handoff.

## Open gaps
Review token-bearing API transport, output limits, and the same-head admission on the final branch before landing.
