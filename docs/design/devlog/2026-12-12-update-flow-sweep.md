# Update flow sweep

## Host update activation lock

- Base: `d00f54238d3bd57f32b2c1f6b34255d6fb8acfd9`.
- RED: `cargo test -p goat2-host-service update::activation::tests -- --nocapture` on `cb4fa6d50af`: 8 passed, 3 failed; the locked update reached release key loading and commit and rollback deleted a foreign journal.
- Keep a separate prefix file locked from recovery through staging and activation; refuse concurrent updates and check journal ownership before modifying it. The signed manifest binary updater does not use the activation journal.
- NOT RUN: Windows execution and other-OS post-merge verification.

## Shared launcher and service activation locks

- Base: `c2b70f682298daa1e2792b3e91540d24a843fb32`.
- RED: `cargo test -p goat2-host-service shared_launcher_lock_and_service_activation -- --nocapture` on `9b37f6c5d9d`: the second prefix obtained its lock and service activation reached service inspection instead of refusing. The test uses a scratch home and fake service manager commands.
- Hold a lock keyed by the canonical launcher directory before the prefix lock, through recovery and activation. Service activation takes the same locks before reading service status. Recovery refuses a journal for a different launcher directory. Unix lock opens reject symlinks atomically.
- NOT RUN: Windows execution and other-OS post-merge verification.
