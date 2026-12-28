# Problem Report and Help docs across origins

## Goal
In the desktop app (`Origin: goat2://app`), Copy report, Download .md and Download .json work, and the Help dialog
gets the host's bundled guides. Refs #7625, part 1. The Google Workspace AI-transfer policy (part 2) is not touched.

## Baseline & Audit Evidence
Baseline `6fb06edf287` (2026-12-28).

- Observed: `OPTIONS /diagnostics/problem-report` answered 405, and the `POST` answer carried no
  `Access-Control-Allow-Origin` and no `no-store` (the red run below). The browser therefore reported
  `Failed to fetch` (`packages/goat2-client/src/problemReport.ts:130`).
- Observed: `GET /help/docs` had the same gap. The renderer sends it a bearer header, so it is preflighted
  (`apps/web/src/help/HelpDocsDialog.tsx:145`). `fetchBundledHelpDocs` returns null on a failed fetch, so the dialog
  showed only its built-in text and no error.
- From reading code: `GET /diagnostics` has no HTTP caller in `apps/web`, `apps/desktop` or `packages`. It stays as it was.
  `/ws` is a WebSocket upgrade, which has no preflight.

## Decisions
- The JSON report is served beside its ZIP sibling in `crates/goat2-host-ws/src/problem_report_http.rs` (renamed from
  `problem_report_zip_http.rs`). Both share one request check, and the router cannot be built without an `HttpGuard`.
- `/help/docs` moved to `crates/goat2-host-ws/src/help_docs_http.rs`, still behind `http_wire::snapshot` (`ETag`, zstd).
  The guides hold no secret, so it does not answer `no-store`.
- The old handlers in `ws/mod.rs` are deleted. `HttpGuard` is unchanged.
- The JSON route now checks the bearer token before it reads the body, and answers every JSON error with 422 and
  `{"error"}`, as the ZIP route does. Before, a syntax error was 400 in plain text. Like the ZIP route it no longer
  looks at `Content-Type` (it was 415 when that was not JSON). The bearer token is still required, and the shipped
  client always sends `application/json`.

## Verification Proofs
- Red on the baseline handlers: `cargo test --locked -p goat2-host-ws --lib problem_report_http` -> 3 passed, 3 failed
  (405 instead of 204, and no allowed origin on the report and guide answers).
- Green with the fix: the same command -> 6 passed, and 7 with the test added after the review.
- Independent review (Codex `gpt-6.1-terra`, xhigh), round 1 on `7fc59027a25`: PASS, no P0 or P1. Its P2 (`Vary: Origin`
  on a guide answer without an origin) and its P3s (the `Content-Type` note above, a test that an unauthorized body is
  never read) are taken.
- The results on the final head are in the pull request.
- NOT RUN: the packaged desktop app.

## Open Gaps
- Part 2 of #7625.
