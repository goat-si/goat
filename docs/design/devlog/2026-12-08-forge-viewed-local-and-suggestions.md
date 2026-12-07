# Forge local viewed files and suggestion lines

## Goal and baseline

GH-08 adds local viewed marks and range selection for providers without a host viewed API. Initial baseline `350c90e2fd249f66b91e80411d05fa74cdc5e0d2`, rebased on `e6b631af672be477e88d16f1116f60072dfb4147`; GOAT 1 reference `98ff572b9c2c2a4b1d2f8aeb7a7536cae7132c84`.

## Decisions

Local marks are scoped by machine, forge host, repository, pull request and head SHA, and bounded to 100 scopes and 2,000 paths per scope. GitHub's host-backed writes remain unchanged. Commit-specific diffs do not set head marks. GH-11b needs original line range and diff hunk data on review comments; the current public comment contract has neither.

## Verification

Observed: the focused browser regression failed first at the absent viewed checkbox after the diff loaded; it passed after the implementation (one test). `python3 scripts/v1-lift.py --check` passed with zero problems after updating the adaptation hash. `pnpm -r typecheck` and `pnpm check:ratchets` passed. Focused local and Code browser tests passed 16 tests. The demo Playwright test passed and saved `gh08-local-viewed.png` in lane scratch. An initial demo harness failed to import React and then had an incorrect module path; both were corrected before the passing run.

NOT RUN for GH-08: Rust checks (web-only slice).

## GH-11b

Initial baseline `e6b631af672be477e88d16f1116f60072dfb4147`; later rebased on `707317d22264d9af1d9e24f4ea40f9ad467bef37`. GitHub review comments now carry optional original hunk and line-range fields through the helper, contract and host. The timeline and inline Code review card show the original right-side range only when the hunk is complete and internally consistent; missing, partial or malformed data keeps replacement-only rendering. Older payloads without the optional fields are accepted. Remote peers opt in through an advertised capability: old requesters receive their original closed-schema shape, and upgraded peers receive hunk fields. Multiple suggestion blocks retain replacement-only rendering because a single range cannot safely identify each block.

Observed: browser cases mounting the timeline and inline review card failed on the baseline and passed after implementation; later cases mounted the full detail screen for both tabs. Focused Timeline, Code and suggestion browser suites passed 22 tests. The helper's GitHub fake transport suite passed 54 tests, including paged and outdated comments with missing, partial and malformed hunk data. Hunk parser unit tests passed 2 tests. Contract generation passed 6 tests; the roundtrip suite passed 44 tests, including old and new comment payloads. `python3 scripts/v1-lift.py --check` passed with zero problems.

`pnpm -r typecheck`, `pnpm check:ratchets`, `cargo fmt --check`, the final contract generation and the demo Playwright screenshot passed; the screenshot run logged a ResizeObserver loop warning. `check:v1` reports two baseline drifts: the vendored GitHubPullRequestApi hash and TypeScript paths.

`RUST_TEST_THREADS=4 cargo test -p goat2-host-forge` passed 392 tests on `ccec19176d1b203e62cf8f51a9a8afe1d3478aa1`; the forge sources did not change in the subsequent rebase. The fake-host unit gate initially passed 28 tests and failed its hard-coded actions-list assertion; after FCI-1208 landed on the base, the same gate passed all 29 tests.

The peer RPC compatibility test and host-core legacy-response test each passed on `ccec19176d1b203e62cf8f51a9a8afe1d3478aa1`; their source files did not change in the subsequent rebase. The WebSocket host-handler test passed on `707317d22264d9af1d9e24f4ea40f9ad467bef37`. `cargo check -p goat2-host-core -p goat2-host --tests` and clippy on contracts, forge, peer, core, WebSocket and host crates passed on `32706a14482a9aff8ed7261bd6c146486671cd9d`; the subsequent rebase changed web/desktop files and an unrelated MCP test; the full workspace typecheck, ratchets, formatting and lift check passed after the rebase. The focused browser suites passed 24 tests.

The first clippy run failed on a collapsible conditional in peer fallback; it was corrected and clippy passed. The later base updated the lift inventory format; regeneration and `--check` passed.

Integration advanced to `e59d4a922118e4832321dbbad2c177c03356e5b7` while the host test ran; this branch remains based on `707317d22264d9af1d9e24f4ea40f9ad467bef37`.

NOT RUN: checks on a candidate including that newer integration tip; independent review of contract and peer changes (no subagents were authorized); post-merge other-OS host run; live mixed-version peer integration test.

## GH-11b review follow-up

On base `1a31a3aaafe91f29188c1da31a32e0c3db046b17`, outdated timeline and inline review threads now show replacement-only suggestions. Browser regressions failed first and passed after the change. GitHub mapping drops hunks above 8,192 UTF-8 bytes; the helper caps hunk metadata at 128 KiB per timeline and drops it entirely when needed to keep an otherwise valid response within the frame limit. The helper validates the optional fields, and host deserialization and helper decoding enforce both per-hunk and aggregate limits. Comments are never dropped by this trimming. A near-frame-limit test preserves the comment body, and a credential-fence test rejects a secret even when its hunk would be discarded.

Observed: the helper wire test and host oversized-hunk regression failed before the fixes and passed afterwards; the wire suite passed 9 tests, GitHub fake-transport suites passed 56, and the focused Code/suggestion browser suites passed 18. Contract generation passed 6 tests and roundtrip passed 44; `pnpm -r typecheck`, `pnpm check:ratchets`, `python3 scripts/v1-lift.py --check`, and clippy for the touched contracts and forge crates passed. The host/core test-target check passed. The fake-host unit gate passed 28 tests and failed only the unchanged hard-coded actions-list assertion after merge-queue actions landed; the lead assigned that assertion to FCI-1208.

The focused WebSocket host-handler test passed on the same base.

NOT RUN: independent follow-up review; other-OS post-merge host run.
