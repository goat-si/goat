# Usage-limit request dead end (dismiss, retry, recovery banner)

## Problem

Owner P0 (2026-12-11, live screenshot): a turn that ended with `exceeded retry limit, last status: 429 Too Many
Requests` opened a thread-level `RequestKind::UsageLimit` request. The web composer showed it as a generic
`Request` card with no options (`Choose an option above`, disabled `Submit answer`); Not now and X sent
`resolve_request` cancel, which the host refused with `outcome Cancel does not fit a UsageLimit request`. The person
could not dismiss, retry or send.

## Root cause (base e3500f3a40)

- Host: `crates/goat2-host-core/src/core/actor/resolve.rs` mapped `RequestKind::UsageLimit` to "no outcome allowed".
- Web: `apps/web/src/v1/seam/goat2/dock/requests.ts` `dockRequests` had no `usage_limit` branch, so the request
  fell into the unknown-kind path, a dismiss-only question that takes over the composer.
- Retry: `retry_thread` only replayed a run named by an open run-scoped request; a session-level request, a
  provider switch (which withdraws the request) or a dismissal left nothing to retry.
- Mobile: `UsageLimitRecoveryCard` (v1 lift) offered schedule actions only, no Retry now / Not now.

## Decisions

- Cancel on a UsageLimit is the person's dismissal: every open usage limit of the thread closes with `cancel`, an
  actor-owned snooze clears, auto-resume has nothing left to fire on. Other outcomes stay refused.
- Retry replays on the thread's current model. Run-scoped, session-level (latest failed run) and, with
  `expectedRunId`, a latest failed run that recorded a usage limit (withdrawn by a provider switch or dismissed) are
  retried. Before replaying without an open run-scoped request the host opens one (`retry_guard_events`), so every log
  prefix keeps the start hold of a partial admission.
- A usage limit never enters the needs-you dock. The web shows one composer banner (Retry now, Change model, Not now,
  X) from the shared `@goat2/client` helper `usageLimitRecovery`; mobile uses the same helper over the existing live
  thread subscription.
- The lifted `ComposerBannerStack` stays the recorded v1 copy; a refused dismissal re-shows the banner under a new id.

## Verification (head a192936001)

- `cargo test -p goat2-host --test core_behaviour usage_limit` 17 passed; `--test provider_switch` 20 passed;
  goat2-host-core usage_limit 6, resolve 10, switch_blocker 26; goat2-host-ports usage_limit 1; fmt and clippy
  `-D warnings` clean. RED before the fix: cancel refused with `outcome Cancel does not fit a UsageLimit request`;
  session and post-switch retries refused with `Only a failed workspace preparation can be retried`.
- Web focused suites 6 files / 57 tests; `@goat2/client` 123 files / 1244 tests; mobile react card suite 15 and
  React Compiler coverage 1768 passed; `pnpm -r typecheck`, `pnpm check:ratchets` (host-core 152059 / 152090,
  react-compiler-bailouts 0/0), `pnpm check:i18n`, `pnpm check:parity`, `python3 scripts/v1-lift.py --check`,
  `node scripts/check-discipline.ts e3500f3a40 HEAD` (0 findings) all clean.
- Browser (demo host `?fake=`, thread `Usage limit recovery demo`): before shows the dead-end card; after shows the
  banner, the composer takes text, Not now closes the request, Retry now starts the run.
- `node scripts/mobile-paired-e2e.ts --platform none --open-thread limit`: a real scratch host opened
  `usage_limit:1:<run>` with the 429 summary on a failed run through the Codex engine.
- Reviews: Terra round 1 (1 P1 partial-admission hold, 3 P2), all fixed; round 2 zero P0/P1 (one P2 fixed).

NOT RUN: iOS Simulator evidence (this Mac has no Xcode; run on a Mac with Xcode); full `cargo test -p goat2-host`;
`cargo check --workspace`. Mobile unit suites `markdownMedia`, `markdownHtml` and `AppSymbol` (files this branch does not touch) fail in
this worktree; on a base e3500f3a40 checkout under `~/Developer` `AppSymbol` fails too and the markdown suites pass, so
they depend on the checkout, not on this change.
