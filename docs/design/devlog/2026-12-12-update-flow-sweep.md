# Update flow sweep

## Host update activation lock

- Base: `d00f54238d3bd57f32b2c1f6b34255d6fb8acfd9`.
- RED: `cargo test -p goat2-host-service update::activation::tests -- --nocapture` on `cb4fa6d50af`: 8 passed, 3 failed; the locked update reached release key loading and commit and rollback deleted a foreign journal.
- Keep a separate prefix file locked from recovery through staging and activation; refuse concurrent updates and check journal ownership before modifying it. The signed manifest binary updater does not use the activation journal.
- NOT RUN: Windows execution and other-OS post-merge verification.
