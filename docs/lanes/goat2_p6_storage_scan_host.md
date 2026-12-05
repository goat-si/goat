# Q11 · Settings storage management

Scope is Part 6, done condition 7, at `goat2-design@304191c`. The starting GOAT 2 revision is `3b15ff404f2`. The parity reference is GOAT 1 at `916b5ccc1b2`.

| Condition | Starting point | Lane verdict |
| --- | --- | --- |
| Warn once when disk pressure rises and open Settings > Storage for that machine | The web app already subscribes to disk pressure. The existing browser test covers repeated elevated and critical readings and the Storage action in `apps/web/src/v1/seam/goat2/diskPressureNotifications.browser.test.tsx:46`. | Existing coverage identified. Packaged verification pending. |
| Show usage of GOAT-owned storage, including thread folders | The diagnostics endpoint could rescan storage. Settings disabled the scan in `apps/web/src/v1/seam/components/settings/SettingsScopeContext.tsx:77`. | Partial. The Linux scanner tests cover logical byte totals, recovery entries, nested blobs, caches, model folders, symlink skipping, limits and 200 threads. Host and UI verification pending. |
| Identify worktrees, build output, old runtimes and snapshots available for cleanup | Part 5 already inventories registered worktrees and snapshot refs. Its inventory leaves worktree size unknown in `crates/goat2-host-core/src/worktree/inventory.rs:880`. | Pending. The current scanner counts managed worktree folder contents together. |
| Show paths and sizes, require one-hour person consent, and revalidate before deletion | Diagnostics already has a 3,600-second ticket and a selection digest in `crates/goat2-host-diagnostics/src/storage.rs:25` and `:261`. It persists tickets in `diagnostics-consent-tickets.json`. Part 5 executes planned worktree removal through the snapshot service in `crates/goat2-host-core/src/worktree/cleanup_run.rs:957`. | Pending. Existing facilities alone do not establish the Settings approval flow or the PRD plan hash. |
| Keep thread folders read-only throughout scan and cleanup | Thread blobs live below each thread folder. Restore staging and trash also live under the threads root. | The scan opens directories read-only and inspects file metadata. The cleanup exclusion still requires end-to-end verification. |

GOAT 1 budgets 120 seconds for folder measurements and permits six concurrent workers (`apps/server/src/storage/storageScan.ts:100`). It inspects worktrees, build outputs, missing registrations, ownerless folders and runtime versions (`:377`, `:429`, `:453`, `:580`, `:672`). Its POSIX measurement explicitly counts shared clones and hard links (`apps/server/src/storage/measureFolder.ts:10`). The GOAT 2 scanner reports logical bytes and leaves recoverable bytes unknown. The Part 5 snapshot ledger records the ref and commit without a byte count (`crates/goat2-host-worktree/src/worktree/snapshot.rs:506`).

## Verification

- On Linux, `cargo test --locked -p goat2-host-diagnostics storage_measure` ran seven tests at `003f64734` and nine after the Linux mount confinement change at `db93f8388`. The latter includes simulated mount-boundary and kernel-refusal outcomes.
- At `da2e2d157`, the authenticated WebSocket test `live_storage_measurement_over_ws`, the host WebSocket crate's `refuses_symlink_root` test and all 38 diagnostics tests passed on Linux. Fifteen tests passed across the `storage_measurement`, `generated`, `dev_import` and `pr_card_state` contract test targets.
- At `c7173f3a2`, the web client's storage measurement and host status suites passed all eight tests, and `pnpm --filter @goat2/web typecheck` exited zero. A separate run of two browser hibernation tests failed in `apps/web/src/v1/seam/goat2/browser/BrowserFindAndProfile.test.tsx:402` and `:510`. Baseline status is unverified.
