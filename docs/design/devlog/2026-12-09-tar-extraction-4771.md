# Tar extraction hardening (#4771)

Base: 0bfafa18dbd9d4a37da038fcc9c8549a3804aeed.

Desktop Linux lists archive names and types before extracting, rejects unsafe names, special entries, and links with absolute or parent components, and extracts without restoring owner or privileged permissions. The host updater and server installer also pass the tar ownership and permissions flags. Parent components in link targets are rejected conservatively even when they could resolve inside the root.

The three real-tar desktop regression cases failed before the fix (3 failures) and passed afterwards; `node --test apps/desktop/src/updates/applyVerifiedUpdate.test.ts` passed 34 tests. `pnpm --filter @goat2/desktop typecheck` and `sh -n scripts/install-goat2-server.sh` passed. libarchive's bsdtar manual documents both options: https://github.com/libarchive/libarchive/blob/master/tar/bsdtar.1.

`cargo test -p goat2-host-service update::stage`: 1 passed; `cargo clippy -p goat2-host-service --all-targets -- -D warnings` and `cargo fmt --check` passed. The first clippy run identified test-module ordering; moving the test to the end fixed it. No `.dSYM` bundles were found in target/debug/deps.

NOT RUN: Vitest (desktop uses node:test); macOS and Windows runtime checks; full host-service and host suites, workspace cargo check, workspace TypeScript checks and ratchets.
