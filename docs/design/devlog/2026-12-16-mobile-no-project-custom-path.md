# Mobile: start a new thread with No project or a folder path

## Goal
On GOAT 2 Mobile, New Thread never dead-ends on a machine with zero registered projects. On any machine the phone
can start a thread on (a paired host, or a machine of a paired host's Pen 2 fleet), the project picker always offers
**No project** and **Folder path**. No project starts the thread in the machine's default folder; Folder path starts it
in a folder the person types (POSIX, `~`, or Windows path), with no registered project. A machine with zero projects
selects No project by default so the person can type and send at once.

## Baseline & Audit Evidence
Baseline: `origin/goat2` 413e24d5c4 (2026-12-16). Inferred from reading code at that commit unless marked.

- Host (no change needed). `start_thread` with neither `projectId` nor `cwd` starts in the host's default folder;
  with `cwd` it starts there; `~` is expanded on the host that runs the thread
  (`crates/goat2-host-core/src/core/commands/execute_0_1.rs:451`, `crates/goat2-host-worktree/src/worktree/home_path.rs`).
  The remote branch forwards `cwd` and `projectId` unchanged over Pen 2 `ui_start_thread/1`
  (`execute_0_1.rs:130`, `crates/goat2-host-core/src/mcp/remote_dispatch/peer_ui.rs:111`). The phone socket allows
  `StartThread` with `orchestration:operate` (`crates/goat2-host-ws/src/ws/phone_policy.rs:288`).
- Client runtime. `launchGoat2Thread` / `launchRemoteGoat2Thread` map a `goat2-folder:<path>` project id to
  `start_thread` with `cwd: <path>` and no `projectId` (`packages/client-runtime/src/goat2/commandMethod.ts:323`).
  The No project folder id is `goat2-folder:~` (`packages/contracts-rs/src/folderPlacement.ts:36`), so a No project
  start sends `cwd: "~"`, where the web sends no `cwd` (`apps/web/src/newThreadDraft.ts:544`).
- Web. No project = `start_thread` without `cwd`/`projectId` (`apps/web/src/NewThreadHero.tsx:51`).
- Mobile blockers found:
  1. The GOAT 2 server config never carries `scratchWorkspaceRoot` (`packages/client-runtime/src/goat2/session.ts:1298`),
     so `availableScratchWorkspaceRoot` is always null and the picker's No project row and "Start without a project"
     button never show on GOAT 2 (`apps/mobile/src/features/threads/NewTaskRouteScreen.tsx:323`). The fallback
     `projectEnvironment.openScratch` calls `projects.ensureScratch`, which no GOAT 2 handler serves.
  2. A paired machine with zero projects shows "No projects found" with only Add project (`NewTaskRouteScreen.tsx:121`).
  3. A fleet machine with zero projects is refused with "{machine} has no projects yet"
     (`apps/mobile/src/features/threads/use-new-task-fleet.ts:143`); a fleet machine's picker never offers No project
     (`NewTaskRouteScreen.tsx:337`).
  4. Switching a No project draft to another machine lists only machines with a scratch root (none on GOAT 2) and
     calls `openScratch` (`apps/mobile/src/features/threads/new-task-flow-provider.tsx:574`, `:897`).
  5. No mobile surface accepts a folder path for a new thread.
- Audited, unchanged: `NoteStartWorkRouteScreen` ("No projects available on this node.") targets
  `notes.startWork`, whose contract requires an existing project (`packages/contracts/src/notes.ts:179`) and which no
  GOAT 2 host serves; scheduled tasks' "No projects available" picks a project for a schedule, not a new thread.

## Decisions
- Mobile-only start locations (lead, 2026-12-16): No project and Folder path are client-side folder projects
  (`goat2-folder:~` and `goat2-folder:<path>`) that join New Thread's project list, so drafts, model choice, the
  machine picker and the send path stay one flow. No host, contract or Rust change: the host already accepts both.
- No project sends no `cwd` (lead): `resolveProjectTarget` treats the No project root `~` as "no folder", the
  web's behaviour, so the host picks its default folder on whichever machine runs the thread.
- Folder path validation on the phone: empty or whitespace is refused; the path must be absolute POSIX (`/`), home
  relative (`~`, `~/`), a Windows drive (`C:\` or `C:/`) or UNC (`\\server\share`). The host's own refusal
  (missing folder) is shown in the existing "Could not start the thread" alert.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_mobile_no_project_custom_path` | mobile no-project lane | mobile + client-runtime, draft PR #6142 | 2a276c327d code head (2026-12-16); this devlog commit on top |

## Verification Proofs
On 2a276c327d (Linux lane machine): mobile tests exit 0 (11,382 passed, 2 existing skips); client-runtime tests
exit 0 (5,026 passed); `pnpm -r typecheck`, `pnpm lint:oxlint`, `pnpm check:ratchets` exit 0;
`pnpm check:i18n` 0 problems in 9 languages; surface parity 0 findings; discipline 0 findings. Review: two rounds
(Codex gpt-6.1-terra), round 1 P1 fixed, round 2 PASS.
NOT RUN: Release Hermes iOS Simulator proof and screenshot (no Xcode on the lane machine).

## Open Gaps
- Review round 1 (Terra, b7958c63ac) P1, fixed: a draft in a project or typed folder switched to a fleet machine with
  zero projects was moved to No project silently. Now only a No project draft moves; any other draft answers
  `chooseProject` and the picker for that machine opens (No project, Folder path, its projects). Red-first: the test
  "asks for a destination on a fleet machine without projects, keeping the draft's project" failed with the old line.
- P2 (fix forward): a paired host that still advertises `scratchWorkspaceRoot` keeps the legacy `projects.ensureScratch`
  path for No project (`NewTaskRouteScreen.tsx`, `new-task-flow-provider.tsx`). GOAT 2 hosts never send it, so GOAT 2
  always takes the start location path.
- P2 (fix forward): `goat2-folder:~` is also the shell's own No project group; mapping it to "no cwd" matches what
  that group means (threads without a folder placement) and the host default is the home folder. The web uses a
  separate id (`goat2-no-project`, `apps/web/src/newThreadDraft.ts:28`); a shared sentinel could replace both later.
- NOT RUN: Release Hermes iOS Simulator proof (lidge has no Xcode); the coordinator runs it on a Mac.

## Implementation and red-first evidence

Implemented the mobile start-location picker, remembered and restored folder drafts, paired/fleet switching,
zero-project default, and the client-runtime default-directory mapping. No host or Rust code was changed.
The regression tests were run against `413e24d5c4aa902357d3a742742f0ebc4dc72083` before implementation:

- Client runtime: `maps local No project` and `maps remote No project` failed because `cwd` was `~`; the folder
  and Windows path cases passed.
- Mobile: `moves a draft to No project on a fleet machine without projects`, `lists a picked fleet machine's
  projects and starts there`, `offers No project and folder path on a paired machine with zero projects`, each
  `validates folder path` case, `selects No project on a fleet machine`, and `defaults to No project only when no
  pickable projects exist` failed. The start-location test module could not load because the module did not exist.
  The fleet start-location cases also failed on the old provider.
- The old fleet-picker assertion that No project was absent was updated to assert both new rows.

NOT RUN: Release Hermes paired iPhone simulator proof on this Linux host; the landing lane must run it on a Mac and
upload the changed screen against the final PR head.

A typed folder `~` gets the same ID as No project (`goat2-folder:~`), so both start without a `cwd`. Decision
(lead, 2026-12-16): accepted. The host's default folder is the home folder: `HOME` on Linux and macOS, the user home
on Windows, falling back to the process folder only when Windows reports no home
(`crates/goat2-host-service/src/config.rs:310`). Typed `~/x` keeps its own ID and is expanded on the running host.

The first full mobile gate found one React Compiler coverage failure in the new picker row construction (11,379
passed, 1 failed, 2 pre-existing skips). The rows were restructured as a component with event handlers passed directly;
the targeted compiler case passed afterward. The first ratchet run also caught an extra feature-layer import and a
provider crossing 1,000 lines; both were fixed in code, without changing any ratchet or baseline.

Final-source verification before commit: `scripts/disk-preflight.sh` exit 0 (519 GB free); `pnpm --filter
@goat/mobile test` exit 0 (11,381 passed, 2 existing skips, 1,164 files); `pnpm --filter @goat2/client-runtime
 test` exit 0 (5,026 passed, 417 files); `pnpm -r typecheck` exit 0 (21 packages); `pnpm lint:oxlint`, `pnpm
check:i18n`, `pnpm check:ratchets`, and `node scripts/check-surface-parity.ts` each exit 0. The mobile catalog
contract passed all 10 tests. These checks ran against the same source tree that was committed, before the commit.
The final discipline check runs against the resulting commit.
