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

- Slice 2 shape (follows lane L6's `ui_remote_panels.pr_worktree/1`, coordinator 2026-12-07): the owner advertises
  `ui_remote_panels.add_project/1`; the person's host relays `browse_directory` / `open_project_folder` /
  `create_project` carrying `machine` as `PeerRpcBody::UiProjects` (closed allowlist, no `machine` inside, so never two
  hops) and refuses an owner without the capability with `remote_outdated` before sending anything. The owner needs
  `PeerCapability::ControlThreads` (the trust that already starts a thread there), runs browse as the local Add project
  does and open/create as its own project commands, with the sender's request key bound to the Pen-proved peer by
  SHA-256. The relaying host sets `MachineNewThreadOptions.addProject` from the owner's hello (owners never send it).
  The phone policy keeps these frames with `machine` desktop-only: a phone reaches every machine itself.
- Clone on another machine (GOAT 1 offered it) needs that machine's clone progress feed relayed; slice 2 offers the
  other machine's folders (browse, open, Create & Add) and hides its clone sources until a later slice carries clone.
  "New project" (title-only) is not offered on any machine in GOAT 2 yet (`useNewProject` seam), so it is not part
  of this.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_p0_remote_add_project` | lane RP | slice 1 | landed #4208 `2fa25e783e`, fix-forward #4211 `766c8ed7d4` (2026-12-07) |
| `goat2_p0_remote_add_project_s2` | lane RP | slice 2: host peer path + web routing | landed #4228 `5b45bd1fd1` (2026-12-07); terra xhigh r1 REQUEST_CHANGES (P1 fixed red-first), r2 APPROVE @ `e0adc8d037`, r2 P2s fixed |

## Verification Proofs

Slice 1 (on the branch, 2026-12-07):

- `playwright test e2e/add-project-remote-machine.spec.ts` -> red before (no alert, Local folder offered), 3/3 green after.
- `vitest --project browser src/v1/seam/goat2/palette/remoteAddProject.browser.test.tsx` -> red with the palette change
  stashed, 2/2 green with it.
- `vp test run src/features/threads/NewTaskRouteScreen.projects.test.tsx` (mobile) -> red before (`params: undefined`),
  8/8 green after.
- `pnpm -r typecheck` -> exit 0.

Slice 2 (on the branch, 2026-12-07):

- `cargo test -p goat2-contracts`: all green, including `tests/rp_remote_add_project.rs` (closed `machine`, older answers).
- `cargo test -p goat2-host-peer`: 32 passed (closed allowlist, ControlThreads for every role, capability advertised).
- `cargo test -p goat2-host-core --lib -- privileged_peer_rpcs_fail_closed ui_projects_browse_open_and_create`: 2 passed.
- `cargo test -p goat2-host --test remote_ui_thread_start -- remote_add_project`: 2 passed. Two real hosts over the
  Pen 2 peer stack: browse, open and create on peer-b through peer-a's UI socket and command path; an older owner gets
  `remote_outdated` and receives nothing.
- `playwright test e2e/add-project-remote-machine.spec.ts`: 4/4. `vitest --project browser .../remoteAddProject.browser.test.tsx`:
  3/3, and 2 of them red with the web change stashed (base behaviour).

Review fixes (2026-12-07): P1 remote project's latest thread opened by its card key (`useHandleNewThread.test.ts`, red on
the earlier head); P2 an add with an unknown outcome keeps and replays its request key, an uncertain Create & Add first
(`openPaletteProject.test.ts`). After merging origin/goat2 `2f5a80f6e1`: workspace check, clippy on the touched crates,
contracts / host-peer / host-core / host-ws phone / `remote_ui_thread_start` tests, typecheck, ratchets, v1-lift, e2e and
screen tests green.

Landing (2026-12-07): goat2 merged into the branch once, no rebase. A later merge push mangled the generated
`MachineNewThreadOptions.ts` and `HostFrame.schema.json`; `8698d21f7f` regenerated them. Fast CI on `8698d21f7f`: green except
the ratchet `rust-file-lines-over-1000` 251/250, which goat2 itself was red on at `30c5532dcf` (this change adds no Rust file over
1000 lines). Squash `5b45bd1fd1`.

Post-merge Linux run (lidge, `5b45bd1fd1`, observed by the lidge worker): `cargo build -p goat2-screen-cell` pass;
`cargo test -p 'goat2-host*' --no-fail-fast` 7034 passed, 1 failed, 22 ignored. The one failure is
`goat2-host-mcp` `mcp::tests::registry_schema_fields_match_structs` (`origin.report` attachments, deterministic 3/3), a goat2 base
red this change does not touch, fixed by `9aa117b9755` (#4328). `cargo test -p goat2-contracts -p goat2-host-peer`: 699 passed.

NOT RUN: `cargo test --workspace`; a real two-machine desktop run.

## Open Gaps

1. Clone on another machine: relay `clone_project` / `cancel_project_clone` and the `subscribe_project_clones` feed
   over `/mesh/panel_stream` with their own capability, then show that machine's clone sources.
2. Windows paths: the palette parses a typed path for this machine's platform; another machine's platform is not known
   to the UI yet, so a Windows machine's `C:\` paths are refused when typed from a Mac (browsing by `~/` works).
3. `apps/web/e2e/composer-machine-picker.spec.ts` is red on the baseline (opens on the main bot, button renamed New
   chat, and the picked model is dropped on a machine switch); not this lane's change.
