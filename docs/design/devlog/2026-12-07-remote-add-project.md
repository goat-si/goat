# Add project on another machine (lane RP, P0)

## Goal

With another machine chosen in New chat's Run on (desktop) or as the new task's machine (phone), Add project adds
the project on that machine (folder browse there, a new folder, a new project, clone where GOAT 1 offered it) and
returns to New chat on that machine with the new project selected. Every entry point (hero picker row and button,
sidebar project menu, palette command) behaves the same. When that machine cannot (older host, offline, refused), the
person sees a specific message in place, never a silent return to New chat.

## Baseline & Audit Evidence

Baseline: origin/goat2 `102a48ff14` (2026-12-07).

- Reported (owner, 2026-12-07): desktop New chat, Run on = a remote machine with no projects, Add project -> back on
  plain New chat, nothing added on that machine, no explanation; the phone can hit the same.
- Observed (red e2e `apps/web/e2e/add-project-remote-machine.spec.ts` on `?fake=machine-picker`, before the fix):
  with cc-07 in Run on, the hero picker's Add project opened the palette on **this** machine's sources ("Local
  folder", "Git URL"), no machine named, no alert.
- Inferred from code (baseline): every entry point calls `openCommandPalette({ open: "add-project" })`
  (`apps/web/src/v1/components/chat/DraftHeroHeadline.tsx:89`, `apps/web/src/threads/ThreadMode.tsx:722`,
  `apps/web/src/v1/seam/goat2/sidebar/ThreadSidebarHeader.tsx:326`). Inside the palette the seam lists other
  machines as offline on purpose (`apps/web/src/v1/seam/state/environments.ts:80`), so
  `openAddProjectFlow` has one connected environment and goes straight to this machine's sources. Browse, open,
  create and clone go to the local host client only (`apps/web/src/App.tsx:917-930`,
  `apps/web/src/v1/seam/goat2/palette/openPaletteProject.ts`). Adding there ends in `useHandleNewThread` ->
  `targetNewThread(local project)`, which clears `draft.machine` (`newThreadDraft.ts` `targetNewThread`): New chat on
  This machine. Escape leaves plain New chat. No host frame or peer path adds a project on another machine.
- Inferred from code (phone): `apps/mobile/src/features/threads/NewTaskRouteScreen.tsx` pushed `AddProject` with no
  params, so `AddProjectSourceScreen` picked the first connected machine by name. GOAT 2 phones reach every machine by
  its own Pen target (1-hop policy: the entry host plus one on-demand peer, `apps/mobile/src/connection/one-hop-demand.ts`);
  a pushed screen whose params name an `environmentId` makes the policy dial that machine
  (`apps/mobile/src/features/workspace/connection-surface.ts`). `proxiedByHub` applies to GOAT 1 hub nodes only
  (`HubProxyConnectionTarget`), where `createWorkspaceRootIfMissing` stays false.
- GOAT 1 reference (origin/dev): the palette offers every connected environment and its sources
  (`apps/web/src/components/CommandPalette.tsx:1045-1161`, `action:add-project:<environmentId>:local|new|<source>`).

## Decisions

- Lane RP: split in two slices so the silent drop ends first.
  - Slice 1 (TypeScript only): desktop Add project works on the New chat's Run on machine; while that machine cannot
    take it from here the palette says so in place (`newThread.addProject.remoteUnavailable`, 9 locales) and never
    offers this machine's sources. Phone Add project opens on the new task's machine (route param), which dials it.
  - Slice 2 (host + contracts + web): a machine-scoped peer path for browse / open folder / create / new project /
    clone with its own mesh capability, fail-closed for older owners (`remote_outdated`).
- The target is the New chat draft's machine only while New chat is the screen behind the palette (the palette port's
  `isNewChatOpen`), so Add project from a thread view keeps working on this machine.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_p0_remote_add_project` | lane RP | slice 1 | (pending) |

## Verification Proofs

Slice 1 (on the branch, 2026-12-07):

- `playwright test e2e/add-project-remote-machine.spec.ts` -> red before (no alert, Local folder offered), 3/3 green after.
- `vitest --project browser src/v1/seam/goat2/palette/remoteAddProject.browser.test.tsx` -> red with the palette change
  stashed, 2/2 green with it.
- `vp test run src/features/threads/NewTaskRouteScreen.projects.test.tsx` (mobile) -> red before (`params: undefined`),
  8/8 green after.
- `pnpm -r typecheck` -> exit 0.

## Open Gaps

1. Slice 2: real remote add (host peer path, capability, pen2 test, web routing, clone progress).
2. `apps/web/e2e/composer-machine-picker.spec.ts` is red on the baseline (opens on the main bot, button renamed New
   chat, and the picked model is dropped on a machine switch); not this lane's change.
