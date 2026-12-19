# G2 daemon readiness when the pipe writer is fd 3

The Rust core job 155907117944 on goat2 a2e6438f1316d3500b73fca558ea8934f4471495
reported that nodec did not start, with exit None and an empty Go log. The goal was to
reproduce this at the ready pipe and keep the 45-second bounds, signal and file checks intact.

## Diagnosis

In crates/goat2-pen-cli/tests/g2b_state.rs:179-182 the test starts nodec before its login.
The harness sets FD_CLOEXEC on both pipe ends in tests/g2_support/mod.rs:355-361.
A concurrent close can make descriptor 3 available between descriptor allocations. When
the writer is already 3, dup2(3, 3) succeeds without clearing the flag. Exec then closes
the writer. Go's pen/internal/cli/up.go:217-221 writes the ready line without checking
the result. A running daemon can therefore leave an empty log while the parent reads EOF,
then waits for an exit that never arrives. The original CI log does not identify the fd.

Commit 0ef0c598d61e27b15ec8d77d70faf1112cd5cdd5 clears the flag with F_SETFD in the
forked child only for this case. Other descriptors still use dup2. Errors fail spawn.
No product, service order, assertions, deadlines or retry behavior changed.

## Checks

- Linux, Go 1.26.0, cargo test --locked -p goat2-pen-cli --test g2b_state passed 4/4
  before and after. The default Go 1.22.2 could not build the login helper with GOTOOLCHAIN=local.
- A temporary Linux linker wrapper on pipe and pipe2 gave nodec's real ready pipe a
  close-on-exec writer at 3. The unchanged founder test failed on the base with the same
  empty log and exit None (47.64 s). With identical allocation it passed on the fix (57.91 s).
- A separate temporary probe ran 50 Go and 50 Rust G2 starts with the writer forced to 3
  under four CPU load workers, one daemon at a time. All 100 signalled ready and were reaped.
- Codex gpt-6.1-terra high default independently reviewed the harness diff and found no blockers.
  The review was read-only. The parent ran the checks.

NOT RUN: Hosted CI, other suites, cross-platform or release gates. The descriptor allocation
in the failed CI process could not be measured retrospectively.
