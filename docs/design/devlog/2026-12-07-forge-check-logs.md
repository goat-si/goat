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
