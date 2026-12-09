# Phone protocol range

Base: `0bfafa18dbd9d4a37da038fcc9c8549a3804aeed`. The phone handshake now rejects a host whose maximum protocol is below the phone minimum, and distinguishes that case from a host requiring a newer app. The GOAT 2 phone runtime carries the two messages into the existing unsupported connection presentation; `apps/mobile/src/features/connection/environmentStatusText.ts` displays the error detail. No mobile production files changed.

The GOAT 2-specific `packages/v1/client-runtime/src/goat2/` files are not listed as lifted adaptations; `python3 scripts/v1-lift.py --check` reported 0 problems. GOAT 1's pinned source was not available in this checkout; the existing `packages/v1/client-runtime/src/connection/compatibility.ts` has analogous host/app update messages.

Red first: `pnpm --filter @goat2/client exec vitest run src/handshake.test.ts` failed 2 tests (old host accepted and new host returned `unsupported_version`); `pnpm --filter @goat/client-runtime exec vp test run src/goat2/wire.test.ts -t 'reports both incompatible'` failed 1 test (generic reason). After the fix, `pnpm --filter @goat2/client test` passed 598 tests, and the focused runtime wire/session/phoneHello suites passed 60 tests. Both package typechecks and `pnpm -r typecheck` passed. `pnpm check:ratchets` passed (8,268 source files scanned).

NOT RUN: mobile simulator (no mobile production files changed); full runtime suite.
