# P4-C web entry split and exactly-once send

## Goal
A production web page that talks to a real host starts faster: the fake host and its demo world are never downloaded or
evaluated unless `?fake=` or the prototype demo asks for them, and v1 surfaces the first frame does not need (Settings
screens, Fleet, Inbox, the thread right panel) load as their own chunks after the first frame. The composer stays typable
before the host socket connects, and a message submitted early or during an endpoint switch (P4-A) goes out exactly once.

## Baseline & Audit Evidence
- Baseline `origin/goat2` @ `fb44541de7` (2026-12-09).
- Observed (`pnpm --filter @goat2/web build` on the baseline): one entry chunk `assets/index-*.js` of 11,291,357 bytes,
  3,949 modules. The fake host and demo fixtures were about 413 KB of rendered code in it, reached only through
  `apps/web/src/host/HostProvider.tsx` (static imports of `fakeHost.ts`, `demoWorld.ts`, `fakeProviders.ts` and others).
- Observed: `apps/web/src/v1/seam/goat2/surfaces.ts` imported `FleetScreen`, `InboxScreen`, `GeneralSettingsScreen`,
  `StorageSettingsScreen`, the disk/worktree sections and `V1ThreadRightPanel` statically, so the lazy routes in
  `apps/web/src/app/Workspace.tsx` (Fleet, Inbox, Settings, Artifacts) still put those modules in the entry chunk.
  Eight light callers imported `V1ThreadRightPanel.tsx` only for `rightPanelThreadRef`, the toggles and `useThreadRightPanel`.
- Inferred from code: the composer is gated only by `dock.inputDisabled` (request state), never by the connection
  (`apps/web/src/threads/thread-mode/ThreadColumn.tsx`); HostClient's outbox already queues while offline and flushes on
  open/caught-up. `WebSocketTransport.send` silently dropped a frame written while the socket was closing.
- No endpoint cache exists on `goat2` yet; P4-A adds endpoint choice.

## Decisions
- `createHostFromLocation` returns null for fake/demo locations; `loadHostFromLocation` and `main.tsx` import
  `host/demoHost.ts` dynamically for them. Real hosts still render synchronously in the first task.
- Deferred surfaces use `deferredSurface` (`v1/seam/goat2/deferredSurface.ts`): own Suspense with a null fallback (no caller
  needs a boundary), `preloadDeferredSurfaces` after the first frame (idle callback), and each instance keeps the element
  type it mounted with, so the chunk arriving never remounts a visible subtree.
- Right-panel controls moved to `rightPanel/rightPanelControls.ts`; `V1ThreadRightPanel.tsx` re-exports them for callers
  and tests that import them from there.
- `SwitchableTransport` wraps the WebSocket transport: per-generation fencing of state, frame and refusal callbacks;
  send_input frames that never left are held by clientRequestId and written once on OperationalReady (inner open), before
  HostClient hears "open"; a send_input already in flight in this generation (no command_result yet) is dropped; a refusal
  clears the injected `EndpointCache` at once and drops held frames (the outbox keeps the draft as unconfirmed).
  `switchTo` is the API P4-A calls; an open connection reports closed first so HostClient ends its subscriptions.
- The build fails if an entry chunk contains a module listed in `apps/web/entryIsolation.ts`
  (`vite-plugin-entry-isolation.ts`); `src/test/entryIsolation.test.ts` checks the same on the static source graph.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_part4_p4c_web_entry_split_outbox` | Part 4 Wave 1 P4-C lane | web entry split, SwitchableTransport | see PR (2026-12-09) |

## Verification Proofs
- `pnpm --filter @goat2/web build`: entry chunk 11,291,357 -> 10,001,071 bytes (3,949 -> 3,667 modules); new chunks
  `demoHost`, `V1ThreadRightPanel`, `FleetScreen`, `InboxScreen`, `GeneralSettingsScreen`, `StorageSettingsScreen`.
- Failing first: with the source changes stashed, `src/test/entryIsolation.test.ts` fails listing
  `main.tsx -> host/HostProvider.tsx -> host/fakeHost.ts ...`, `hostSelection.test.ts` fails, and the production build exits 1
  with "Entry chunk holds modules that must load on demand".
- `src/host/switchableTransport.test.ts` (6 tests): offline draft flushed once after open; a write the socket refused held and
  written once after reconnect; generation fencing; refusal clears the endpoint cache first; duplicate clientRequestId
  written once; double submit under HostClient reaches the host once.
- `pnpm --filter @goat2/web typecheck`, `pnpm check:ratchets` (exit 0), `node scripts/check-discipline.ts origin/goat2 HEAD`.
- NOT RUN: Playwright e2e and browser-project vitest (`test:browser`) on cc-03; the disk preflight refuses at 35 GB free
  and no browser runtime is set up there. Demo mode is covered by `hostSelection.test.ts` (`?fake=` loads the FakeHost).
- NOT RUN: Rust (TS-only lane).

## Open Gaps
- P4-A wires `SwitchableTransport.switchTo` and an `EndpointCache` implementation; until then switching has no caller.
- `V1ThreadDetailsPopover` (~540 KB rendered) and `V1CommandPalette` (~330 KB) stay in the entry: both are reachable at
  boot; splitting them needs a design for the palette's keyboard entry and the started-thread canvas.
