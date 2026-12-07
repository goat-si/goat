# Forge check log prototype

Base: `aac9b2e43b4d276d56def30eddddc79a7ec008f3`.

A helper-only prototype in `apps/forge-helper/src/drivers/github-check-log.ts` validates
job and storage URLs, checks the job head supplied by its caller, omits credentials from
storage requests and caps the response at 4 MiB. It is not wired to any provider, protocol,
host or UI and is not a delivered feature. The GitHub REST client classifies 302 as an
error and its HTTP transport refuses cross-origin redirects; the authenticated Location
read must be implemented without exposing signed URLs or credentials before integration.

- `scripts/disk-preflight.sh`: passed, 1020 GB free.
- `pnpm install --frozen-lockfile`: passed.
- `node --test apps/forge-helper/test/github-check-log.test.ts`: 6 passed.
- `pnpm --filter @goat2/forge-helper typecheck`: passed after fixing a nullable match.
- Red first: the same test command failed before the new module existed; the added head
  and storage tests also failed before `readCheckLog` existed.
- NOT RUN: full helper tests, Rust tests and clippy, workspace typecheck and ratchets,
  discipline check, browser test, contract generation, independent security review.

## Round 2 integration

Added `pr.check_log` to the helper, scoped host service, contracts, remote routing and
PR panel. The API Location request uses the pinned credential, with redirect disabled;
the validated storage request omits credentials and rejects redirects. The single
Node fetch for Location does not participate in SourceControlRateLimit bookkeeping.
No live GitHub requests were made.

- `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated`: 6 passed.
- `pnpm -r typecheck`: passed after generated contracts and demo frame support.
- `pnpm check:ratchets`: passed, non-null assertions 319/320.
- `pnpm --filter @goat2/web test:browser src/v1/seam/goat2/forge/CheckLog.browser.test.tsx`: passed.
- `node --test apps/forge-helper/test/github-check-log.test.ts`: 8 passed.
- `cargo clippy -p goat2-host-forge --all-targets -- -D warnings`: passed.
- `cargo test -p goat2-host-forge`: 299 passed before subsequent scoped test was added.
- `cargo test -p goat2-host-forge check_log`: 2 passed, including scoped service.
- `pnpm --filter @goat2/forge-helper test`: failed: first suite 112 passed; second suite 80 passed, 4 failed (`test/host/process.test.ts`, `test/v1/gitlab-cli-wire.test.ts`, `test/v1/gitlab-token-rotation.test.ts`, `test/v1/gitlab.test.ts`). Cause not determined.
- NOT RUN: independent security review, live GitHub integration.
- `node --test apps/forge-helper/test/pr-reads.test.ts`: 5 passed including check-log wire fencing.
- `cargo test -p goat2-host --test forge_wiring`: 63 passed; after adding the check-log case, the focused `pr_reads_dispatch_over_websocket_and_reject_outside_cwd` test passed.
- `cargo test -p goat2-contracts`: passed after adding missing fixture and regenerating artifacts.
