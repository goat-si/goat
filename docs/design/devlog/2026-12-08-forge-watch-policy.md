# Forge GH-29: pull request watch event policy

Base `9fdcdf064ef9d2aa48286c346c6537b8f1aaf599`. Lane F confirmed its token-settings work will start after this policy lands.

Added a person-controlled watch policy with default behavior matching the prior host. Failed and passed checks, human and bot remarks, and conflict/rebase notices can wake, remain as context, or be ignored. Bot allowlisting compares logins case-insensitively and ignores the GitHub bot suffix. Conflict/rebase idle suppression defaults to three days and accepts 1–90 days or no limit. Context is carried in the persisted watch cursor and joins the next wake; bounded overflow is explicitly reported.

Failing first: `cargo test -p goat2-contracts --test pr_watch_policy` failed both tests before implementation because the default field was absent and invalid values were accepted. After implementation, both pass. Host `pr_watch` suite passed 20 tests including policy mode and allowlist tests and retained-context delivery; the first test run exposed a stale timestamp in the new fixture, corrected before the green run. The two-host `remote_settings_subscription_and_update_only_change_target_machine` handler test passed, including policy propagation and isolation. The Settings browser test passed, and a demo screenshot was captured. Contract generation and roundtrip passed (6 and 44 tests). Workspace typecheck and fakeHost unit suite passed (29 tests).

After GH-30 landed as `4692e637ab`, rebased and preserved its newly failed checks and approval-read cache. On tree `e3b8c7b61d1271b8c6e315300a7c0fab41171d93`, 26 watch tests, 69 four-thread forge wiring tests, the two-host settings handler, five-crate Clippy, host test compilation, typecheck, ratchets, the browser test and fakeHost unit tests passed. CLI settings-key and MCP settings-schema discovery tests passed. Rebased through `5a255201c254e9f3234f3010942a524443da7a6f`: on `e7d6c95636994a22fb5b1150f08006f320fb37d4`, generated contracts and 44 roundtrip tests, host test compilation, typecheck, ratchets, browser and fakeHost tests passed. Contract generation and roundtrip passed again on `f9199f2a337e64fe21ce28ce8ce77b58e00d7a02`; the subsequent upstream commit only changed the forge helper and provenance. Host test compilation passed on `7522ac8885e7a1fe0a8469c3afde8fc30355866c`.

NOT RUN: Pre-implementation failing-first executions for the host watch and browser interaction tests; both were added after implementation. No final full-suite rerun on the later helper-only rebase; the exact earlier test trees are listed above.

## Review fixes

Review on `c46679932161af703b49ff35daa7f7d87060fc85` found lost pending context, unsafe mixed-version remote writes, and four event policy and bounds issues. Failing-first watch tests reproduced five failures (pending rebuild and terminal loss, missing independent persistence, queue policy, CodeRabbit acknowledgement and context bounds). The old-peer write test returned `unknown_outcome` instead of `remote_outdated`, and the old-remote UI test failed before capability gating.

Retained events now have stable IDs and live on the watch independently of pending cursor rebuilds; a pending wake records the IDs it carries and removes them only after delivery. Event and byte bounds are enforced with an explicit omission notice. Queue and no-check events use the failed-check mode, CodeRabbit acknowledgements are filtered using the bounded v1 pattern, and comment wake counting uses typed event categories. The settings feed reports a per-target capability; old peers cannot receive policy writes without advertising the new mesh capability.

On the pre-rebase worktree, `RUST_TEST_THREADS=4 cargo test -p goat2-host-core --lib pr_watch` passed 33 tests, including busy-thread replacement and reopened-host delivery. The remote settings test passed both supporting-target and old-peer cases; scoped UI tests passed for both old and supporting hosts.

NOT RUN: Final rebase, generated contracts, final gates, refreshed screenshot and push.

Review verification on `3434992e2c2563a64df8a8c7c8c107409144c507` (with only subsequent test-file whitespace and this note): contract blessing, policy tests and 44 roundtrip tests passed; `RUST_TEST_THREADS=4 cargo test -p goat2-host-core --lib pr_watch` passed 33 tests; four-thread forge wiring passed 70 tests; both old-peer refusal and supporting-target remote settings handler tests passed. Clippy passed on contracts, host-core, host-peer, host-ws and host, all targets with warnings denied. `cargo check -p goat2-host-core -p goat2-host --tests`, workspace typecheck, v1-lift and formatting passed. The scoped Settings and fakeHost unit suites passed 42 tests after reducing test-file whitespace to satisfy the file-length ratchet; ratchets and the Settings browser test passed. Playwright captured current-host and simulated old-host demo views; the latter shows disabled controls and the update note.

## Retained progress during pending rebuilds

The round-two review found that a pending comment wake restored its old pre-progress counter after a retained non-comment event had been deduplicated. A failing-first busy-thread test seeded nine comment wakes, then observed a retained failed check and a comment; the second poll reproduced the incorrect count of 10. The pending base now records the progress reset, so three repeated busy polls keep the count at one and the eventual wake does not stop the watch. `RUST_TEST_THREADS=4 cargo test -p goat2-host-core --lib pr_watch` passed 34 tests after the fix.

On code tree `1b50805bb5666cf586a7b46f1c58cae483b3ad4b`, host-core Clippy with warnings denied and `cargo check -p goat2-host --tests` passed.
