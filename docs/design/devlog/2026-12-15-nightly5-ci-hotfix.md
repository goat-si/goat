# Nightly 20261214.5 CI hotfix

## Scope and audit

Run #49331329598 on `aecfc19d87b435f6ec663a52eb2b554a22b74cb7` reported four failures. Keep the freeze fix in tests. Verify Go formatting, the Rust suites, Clippy, ratchets and discipline on one reviewed head. No runtime policy, UI or budget changes.

- Pen job 151801019974. Observed both #6027 vector tests in `gofmt -l pen/`. Formatted them in `53898985ab`. The listing became empty and `cd pen && go test ./...` passed.
- Host job 151801020910. Reproduced the missing Linear mount at `crates/goat2-host-core/src/core/actor/external_mcp_session_tests.rs:791`. Security fix `119e8a727f` in #6032 explicitly extended mediation to catalog IDs even without a manifest. With no gateway URL, `crates/goat2-host-mcp/src/oauth/inject.rs:149` omits Linear. Exercise a separate direct HTTP server alongside the denied catalog ID and retain both secret lifetime assertions.
- Bot job 151801018962. At `crates/goat2-host/tests/bot_runtime.rs:6339` the test expected refusal for an MCP allowlist alone. In #6032, `crates/goat2-host-connectors/src/scope.rs:195` permits a healthy mediated run. Check the actual scoped mounts and keep refusal, resend and session replacement coverage for narrowed skills.
- Cache job 151801020485. Three ordinary `cargo test --locked -p goat2-client-cache --test suspension_50_cycles` runs passed. An 8 ms diagnostic delay after COMMIT and before `write_finished` in `crates/goat2-client-cache/src/writer.rs:139` reproduced one drained write and two cancellations. SQLite had released the write lock, but the pending count still included a committed write. Hold workers until idle before taking the external lock, then let them queue behind it. Preserve the three-cancellation assertion, deadlines, stale generation checks and durability checks.

## Verification on the changed files

- `54bd1ae9be` on `goat/aad40e1b`. The focused host-core actor test passed. The bot refusal test timed out in all five baseline runs and passed in all five corrected runs. The additional allowlist test passed with exactly Linear routed through the host gateway.
- `7503b0f52d`. The same diagnostic delay passed after synchronization. Removed the probe and verified the writer matched the base. The unmodified writer passed the suspension suite, then 50/50 runs of its test binary under CPU load with four parallel copies and `RUST_TEST_THREADS=4`.
- `node scripts/check-discipline.ts origin/goat2 HEAD` reported zero findings at `7503b0f52d`. The PR records final head verification and review.
- NOT RUN: Release-wide CI. The release coordinator owns the nightly rerun.
