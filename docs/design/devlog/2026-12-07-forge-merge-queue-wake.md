# Forge merge queue removal wake

Base: `ad6722a71f99817ee68d648ad50cdaee79917917`. Port T3 Code's removal event ID cursor and merged suppression from `apps/server/src/orchestration-v2/pullRequestWatch.ts:269-284,453-458` at `1516df5c74da`; the vendored GitHub provider already reads the last removal event. The helper copies that event only for github.com, the public and private detail contracts carry it, and the persisted watch cursor deduplicates it. Existing watches without the new cursor use the watch start time for their first baseline.

Red first: the helper mapping and validation tests failed before their implementation; `cargo test -p goat2-host-core merge_queue_removal_wakes_once_and_survives_restart` failed on the missing wake before the Rust change.

Checks: `scripts/disk-preflight.sh` passed; `node --test apps/forge-helper/test/private-wire.test.ts` passed 19; `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated` passed 6; `cargo test -p goat2-host-core pr_watch` passed 9; `cargo test -p goat2-contracts` passed; `cargo test -p goat2-host-forge` passed 300; `cargo clippy -p goat2-contracts -p goat2-host-forge -p goat2-host-core --all-targets -- -D warnings` passed; `pnpm -r typecheck` and `pnpm check:ratchets` passed.

NOT RUN: live GitHub queue operations; cross-OS post-merge validation.
