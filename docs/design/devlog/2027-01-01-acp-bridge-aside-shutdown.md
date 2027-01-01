# ACP bridge replies and Aside shutdown

## Plan and audit

Carry #7867 (ccfedc3b59df) onto bccea66027f5 in `carry/pr-7867-acp-bridge-aside-pgid`.
At the base, `crates/goat2-aside-acp/src/cli.rs:405,779` waits for helper output
and signals only the leader. `src/server.rs:409-500` joins a writer that active
turns can hold open after stdin closes. GOAT 1 at 916b5ccc1b2
(`apps/server/src/mcp/AcpMcpStdioBridge.ts:154-171,192-193`) forwards MCP
payloads and checks initialization. The Rust lazy proxy and Aside lifecycle are GOAT 2 paths.

- Apply the bridge patch to relay, stdio framing and routing. Verify HTTP and SSE EOF,
  oversized requests and replies in both directions, and idle reclaim.
- Isolate CLI groups, bound helper output and reap after signalling. Keep the current
  streaming pipes, batch parser, diagnostic redaction and turn tracking.
- Close pending client requests before cancelling CLI and remote turns. Bound the shared
  completion wait and scrubbed writer shutdown. Keep the wire API unchanged.
- Check negative cases with the two Rust suites, formatting, clippy, discipline,
  ratchets and independent review before opening the PR.

## Implementation and verification

Observed on Linux with code commit 1a4a04865ad2 (tree 3839928943e7).

- All bridge production files match ccfedc3b59df. The oversized fixture lives beside
  the existing Python server and uses its launcher to keep the integration suite under
  1,000 lines. The two bridge test files document why socket and binary tests exercise
  production code in other files. No test case or assertion was removed.
- The current `cli_stderr.rs`, `cli_batch.rs`, `turn_id.rs` and post-exit streaming
  protocol supersede the old parser and drain hunks. The short-command path reads both
  pipes before reaping so a timeout still has a reserved process group. It rejects
  output above 4 MiB per pipe. Streaming errors are scrubbed before the 16 KiB cut.
- Baseline bccea66027f5 with the new regressions failed for missing SSE payload,
  empty successful HTTP response, oversized stdio timeout and a surviving descendant.
  A real `aside-acp` probe initialized, stopped reading stdout, sent another 1,023
  initialize requests and closed stdin. The baseline was still blocked after 9 s.
  The carry reported a timeout and exited 1 in 2.02 s.
- `cargo test -p goat2-acp-mcp-bridge -p goat2-aside-acp` passed 278 tests
  (88 bridge, 190 Aside), zero failures or ignored tests. Both new fake-child
  regressions passed 50/50 with readiness markers, four Rust test threads,
  up to three parallel runs and 16 low-priority CPU workers.
- `cargo fmt --check` exited 0. `node scripts/check-discipline.ts origin/goat2 HEAD`
  reported zero findings.
- `cargo clippy -p goat2-acp-mcp-bridge -p goat2-aside-acp --all-targets -- -D warnings`
  and `pnpm check:ratchets` exited 0.
- NOT RUN: macOS and Windows suites, live Aside, and full workspace suites.
  The carry uses the two Linux crate suites and local fixtures.

## PR #8294 oversized frame follow-up

At f98a28d0be86, `crates/goat2-acp-mcp-bridge/src/lazy_stdio/io.rs:219,291`
loses escaped key names and over-limit IDs. The client handler in
`src/lazy_stdio/routing.rs:15-48` can then leave a request unanswered.
GOAT 1 at 916b5ccc1b2 (`apps/server/src/mcp/AcpMcpLineReader.ts:20-40`)
discards oversized lines without recovering routing metadata.

Plan to exercise both pipes before the fix, decode bounded key tokens, separate
notifications from frames with unrecoverable IDs and reuse session shutdown
or child failure to release pending work. Check the real proxy and reaper,
crate tests, formatting, clippy, discipline and ratchets. No wire format changes.

Observed on Linux with code commit 67ee01a39bd4.

- Against f98a28d0be86, the one-byte read test lost the escaped ID and
  `cargo test -p goat2-acp-mcp-bridge --test lazy_stdio oversized_`
  timed out in all three tests. The fixed scanner decodes at most 38 raw
  key bytes with serde_json. An ID over 1,024 raw bytes makes the frame
  unrecoverable even when it also contains a method.
- The client path stops the child and exits with status 1 on lost correlation.
  The child path fails the outstanding calls and clears pending server IDs.
  A notification leaves the session open. A recoverable client response
  uses the normal generation check and restores the server's original ID.
- All three proxy tests passed 50/50 under load with four Rust test threads,
  two concurrent binaries and 16 idle-priority CPU workers. The tests cover
  both directions, including a rewritten server ID and idle reclaim.
- `cargo test -p goat2-acp-mcp-bridge` passed 91 tests, zero failed or ignored.
  `cargo fmt --check` and `cargo clippy -p goat2-acp-mcp-bridge --all-targets -- -D warnings`
  exited 0. `node scripts/check-discipline.ts origin/goat2 HEAD` found zero issues.
- NOT RUN: macOS, Windows and workspace-wide test suites for this bridge follow-up.
