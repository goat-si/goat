# Claude probe lifetimes and config recovery

## Audit

At `3b74f2951fd128274fc7902256456c1e6f95fc97`, the workspace search found two production
`auth status` calls. In `crates/goat2-engine-claude/src/`, routine checks at `probe.rs:324`
and post-login verification at `auth.rs:624` share the timeout and group termination at
`probe/child.rs:136`. Workspace and account discovery also start a control child at
`probe.rs:494`. The engine asks Claude for the account, organization, plan and logout
capability. It has no equivalent direct reader for the system keychain or credentials file.
Checking for a file alone cannot verify sign-in.

The earlier driver at `916b5ccc1b2` verified login in
`apps/server/src/provider/Drivers/ClaudeAuth.ts:71` and kept initialization data when usage
timed out in `apps/server/src/provider/ClaudeProvider.ts:543`. The new protection retains both
behaviors. No code was lifted.

## Decision

At `4c0b48e7305f20fb46625d5d56f45072c029f662`, `probe/rotation.rs:16` coordinates status
and control checks by Claude home within one process. The deadline covers waiting for the
lock. Once a child starts, its worker owns the lock through exit. A canceled or timed-out
caller cannot kill a refresh in progress. A stuck child can keep its own home busy until
it exits or the host shuts down. Other homes remain independent. This does not coordinate
separate hosts or interactive sessions. Version checks retain bounded cleanup.

`launch.rs:172` supplies the backup restore default through both session builders
(`launch/build.rs:311,412`) and `probe.rs:111`. The latter covers version, status,
logout, login terminals, interactive resume, control probes and text generation.
Inherited and per-launch settings, including empty values, retain precedence.
No credential store, persisted schema or public interface changed.

## Verification

- `cargo test --locked -p goat2-engine-claude --no-fail-fast --lib --test launch -- rotation_exclusive restore_config`
  failed all six cases with the base implementation and passed all six with the change.
  A fake child signals readiness before virtual time advances. It acknowledges persistence
  after release. Both concurrent and later callers must time out while persistence is pending.
  The full probe reports unknown auth and keeps cached usage and routes.
- The four rotation cases ran 50 times with four test threads and load on all 16 cores.
  All 200 passed.
- `cargo test --locked -p goat2-engine-claude --no-fail-fast` passed 351 tests with
  zero failures and two ignored. With the inherited restore setting set to zero,
  `cargo test --locked -p goat2-engine-claude --lib --test launch restore_config` passed both cases.
- `cargo clippy --locked -p goat2-engine-claude --all-targets -- -D warnings`,
  `cargo fmt --check`, `python3 scripts/check-layers.py --manifests` (67 crates),
  `node scripts/check-discipline.ts 3b74f2951f HEAD` and `git diff --check 3b74f2951f HEAD` passed.
- `pnpm check:ratchets` passed with the locked root and web dependencies. No ceilings changed.
- NOT RUN: The two ignored live CLI tests require an installed CLI or a paid signed-in turn.
- NOT RUN: Native macOS and Windows tests. The fake process tests ran on Linux.

## Review follow-up

The review of `ccafc0b68d1ef8a0f4fe1b351dcba74d8d89d3da` identified a race between
logout and a detached refresh. All four delayed-save cases reproduced a successful
logout before persistence on that revision. At `4b3fae1c98baf9fb9616d2132478935875b9b133`,
`crates/goat2-engine-claude/src/auth.rs:894` waits for the home lock before stopping
a sign-in, forgetting managed values or starting CLI logout. If the wait expires,
the caller can retry. The extended tests check that the logout child cannot run
before the save and that retry succeeds after it. The six focused cases and both
inherited-setting cases passed again. The full suite again passed 351 tests with
two ignored and zero failures.

The reviewer also noted a liveness tradeoff. A descendant holding stdout open can
prolong the lock even after its launcher exits. Forcing that group to exit could
interrupt the very write being protected. Callers retain bounded waits.
