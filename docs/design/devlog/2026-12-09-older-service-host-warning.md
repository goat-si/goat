# Older service host warning

Baseline: `0bfafa18dbd9d4a37da038fcc9c8549a3804aeed`.

Desktop attaches to a live service host without replacing it. Its recorded version now travels on the authenticated endpoint to the renderer, which compares it with the desktop updater version and displays an alert for an older service. App-owned hosts retain their existing replacement path. `crates/goat2-host-service/src/host_process.rs` defines host.json without a protocol range; the protocol-bearing phone hello is a separate connection and does not describe this desktop endpoint.

Observed: the six-case vitest initially failed the older-service assertion against a temporary implementation returning false (1 failed, 5 passed); the baseline has no older-host check; after implementation it passed. Endpoint and preload node tests passed (10 tests); the supervisor attachment test passed (1 test). The initial web typecheck caught the v1 import boundary; the alert was exported through the v1 surface entry and the check restarted. The ratchet also caught unsorted locale keys and an extra effect; the catalogs were sorted and the endpoint subscription uses an external store.

NOT RUN: packaged desktop live-host visual verification and cross-platform checks.

Verification on the working tree: `pnpm --filter @goat2/desktop typecheck` passed; `pnpm check:ratchets` passed; `pnpm --filter @goat2/web exec vitest run --project unit src/desktop/olderHostWarning.test.ts src/desktop/OlderHostBanner.test.tsx` passed (7 tests); `node --test apps/desktop/src/app/hostEndpoint.test.ts apps/desktop/src/preload.hostEndpoint.test.ts` passed (10 tests); the targeted `hostAttach.test.ts` attachment case passed (1 test). `node --test scripts/lib/web-i18n.test.ts scripts/lib/web-i18n-hardcoded.test.ts` passed (15 tests). `pnpm --filter @goat2/web typecheck` passed after an offline workspace install, including the final layout adjustment.
