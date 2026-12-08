# Remote project scripts in the web client (follow-up to #4631)

## Goal
A thread that runs on another machine shows that machine's project scripts in the thread details (the ≡ popover),
live: when the owner's project list changes, the control follows. A script runs in the remote thread's own terminal
(terminals are already forwarded, `REMOTE_THREAD_OPS` terminal_open owner). When the connected host cannot read another
machine's projects (no `host_status.remoteProjects`), or the owner is older (`remote_outdated` from #4631's sender
gate), the popover says so in one status line and offers nothing to run. Editing a remote project's scripts is refused
with a reason (`update_project` has no `machine`). `mcp_app_request` stays refused for remote threads
(`packages/contracts-rs/src/remoteThreadOps.ts` `no("Using app views of")`; P3-R has no MCP app backend).

## Baseline & Audit Evidence
Baseline `origin/goat2` @ 542abc26aa (includes the #4631 squash b069f3d1a9). Inferred from reading code:
- The host relays `subscribe_projects {machine}` (`crates/goat2-host-ws/src/ws/remote_projects.rs` handle_ui_frame,
  forward_projects_feed): one `projects` frame per change; an `error` frame with the subId ends the feed
  (remote_outdated, another refusal, or three unreachable reads in a row).
- No `host_status` flag says the host routes it: `crates/goat2-contracts/src/subscribe/host_frame_status.rs` has
  `remote_skills`, `remote_preview` and others but nothing for projects. A host before #4631 refuses the unknown
  `machine` (`subscribe_projects` was closed, `deny_unknown_fields`) with `bad_frame`; the flag lets the client
  say "update the connected host" instead of showing that.
- Web: `HostClient.watchProjects` (`apps/web/src/host/client/feeds.ts:341`) is one local subscription;
  `useThreadProjectScripts` (`apps/web/src/v1/seam/goat2/terminal/projectScripts.tsx`) passes a null projectId for a
  remote card, `useProjectScriptRunner` returns no run for one, `ThreadProjectScriptsControl` returns null for one,
  and `V1ThreadDetailsPopover.tsx:249` mounts it only for `!card.machine`.

## Plan
1. Contracts: `remote_projects: bool` on `HostFrame::HostStatus` (serde default, skipped when false, optional in TS);
   the host sets it on local UI connections (`local`, `crates/goat2-host-ws/src/ws/feeds_status.rs`, next to
   `remote_skills`; a phone socket refuses the frame, `phone.rs` LocalUiOnly). Regenerate TS and
   schema (`GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated`); struct literals in tests get the
   field. `packages/goat2-client/src/remoteCaps.ts` lists `remoteProjects` (its mapped type fails the typecheck
   otherwise).
2. Web client: new sibling module `apps/web/src/host/client/remoteProjectsFeed.ts` (`RemoteProjectsFeedController`,
   shaped like `fleetUsageFeed.ts`): one `subscribe_projects {machine}` per machine nodeId however many views watch;
   sent only while host_status.remoteProjects is true and the socket is open; renewed on reconnect; an `error` on the
   subscription ends it (state `outdated` for `remote_outdated`, otherwise `refused`, with the host's message) until
   the next connection, or until the last watcher leaves and a new one comes; `unsubscribe` when the last watcher
   leaves. Without the flag the feed reads `outdated` with "Update GOAT 2 on the connected host to show project scripts
   of <machine>." `HostClient.watchProjects(cb, machine?)` delegates to it when `machine` is given; frames are routed in
   `frames.ts` before the local projects branch; onOpen/onClosed in `connection.ts`.
3. UI (`projectScripts.tsx`): `useThreadProjectScripts` reads the owner's feed for a remote card (by its projectId, or
   its folder against the owner's project roots); the runner runs a remote script in the thread's drawer terminal
   (terminal frames forward to the owner); `ThreadProjectScriptsControl` for a remote thread shows the control when the
   feed is live and the owner lists the project, a status line with the reason when the feed is outdated or refused, and
   nothing while pending or for a project the owner does not list. Add, edit and delete on a remote project fail with
   "Change project actions of <machine> in GOAT 2 on that machine." (`update_project` carries no machine). The popover
   mounts the control for remote threads too.
4. Fake host: `world.remoteProjects` (nodeId -> projects) advertises `remoteProjects` and `remotePanels`, answers
   `subscribe_projects {machine}`, refuses an unlisted node with `remote_outdated` and the host's own message; a scene
   method pushes an owner change.

## Verification plan
Red first: `remoteProjectsFeed.test.ts` (unit: subscribe with machine only after the flag, live update, remote_outdated,
older host, unsubscribe, reconnect) and `projectScripts.browser.test.tsx` cases (a remote thread renders the owner's
scripts, follows an owner update, runs in a forwarded terminal; an outdated owner and an older host show a status line
with no Run button). Then `pnpm --filter ./apps/web typecheck`, `pnpm --filter @goat2/client typecheck`, the touched
vitest files, `cargo test -p goat2-contracts`, `cargo check -p goat2-host-ws -p goat2-host --tests`,
`pnpm check:ratchets`, `node scripts/check-discipline.ts`.

## Audit A1 (Grok xai/grok-4.7): FAIL, adopted where it applies
The reviewer read this worktree while the build was in progress, so its P1 "steps 1 and 2 already landed" describes
this branch's own uncommitted work, not the baseline (`origin/goat2` @ 542abc26aa has no `remote_projects`). Adopted:
- P1 flag value: `remote_projects: local`, never on a phone socket (done before the review returned).
- P1 remote edits: add, edit and delete of a remote project fail in the client before `update_project` is sent
  (`remoteProjectScriptActions`), so a local project with the same id is never changed; covered by a browser test.
- P1 worktree state: the remote control keeps `effectiveWritableThreadCwd(card).disabledReason` (a preparing,
  failed or legacy worktree card shows its reason and offers no Run); a ready card runs through the existing drawer
  runner with the owner's folder (`writable.cwd` from the popover), whose terminal frames carry `machine`.
- P2 older-host story corrected above (`bad_frame`, not the wrong list).
- P3 phone: no change; the flag is shared through `remoteCaps.ts` and omitted on phone sockets.

## Decisions
- The feed state carries `host_outdated` apart from `outdated` so the UI localizes its own sentence
  (`rightPanel.remoteScriptsHostOutdated`); an owner's refusal shows the host's message.
- Editing a remote project's scripts stays on that machine until `update_project` takes `machine` (GOAT 1 edits the
  thread environment's actions; out of scope here).
- `mcp_app_request` stays `no("Using app views of")` in `remoteThreadOps.ts` (P3-R: no host MCP app backend).
- Scenes `remote-project-scripts` and `remote-project-scripts-outdated` (`?fake=`) serve the e2e and screenshots.

## Check C1 (Grok, same reviewer): PASS
No P0/P1. P3 fixed forward: the flag doc, feed header and test comment said an older host answers with its own
projects; they now say `bad_frame`. P3 open: `useThreadTerminalCwd` still does not resolve a remote card without a
folder against the owner's project root (`!card.machine`), so the header terminal toggle stays disabled there; script
Run is unaffected (`scriptRunCwd` falls back to the owner's `workspaceRoot`).

## Verification Proofs
On 64fafa8580 plus the comment-only fix above:
- Red first on the base UI/client (implementation files set aside through a patch): `client.remoteProjects.test.ts`
  4/4 failed (subscribe_projects sent at once without machine, no state); `projectScripts.browser.test.tsx` 3 failed,
  5 passed.
- Green: `client.remoteProjects.test.ts` 4/4; unit set (client, client.remote, hostCapabilityHooks, remoteThreadOps,
  projectScriptRun, c515-projects, i18n) 178/178 after the `MACHINE_SCOPED_BUT_REFUSED` fix (`remoteThreadOps.test.ts`
  failed on `origin/goat2` since #4631 added `machine` to `mcp_app_request`); `projectScripts.browser.test.tsx` 8/8;
  `e2e/remote-project-scripts.spec.ts` 2/2.
- `pnpm -r --if-present typecheck` exit 0; `pnpm check:ratchets` exit 0; `node scripts/check-discipline.ts` 0
  findings; `python3 scripts/v1-lift.py --check` 0 problems; `cargo test -p goat2-contracts` exit 0;
  `cargo check -p goat2-host-ws -p goat2-host --tests` exit 0; `cargo fmt --check` exit 0.
NOT RUN: `cargo test` of goat2-host-ws / goat2-host (only the `HostStatus` field and its value changed; checked with
`cargo check --tests`); a live two-machine Pen 2 run; macOS/Windows CI; mobile simulator (no `apps/mobile` change).

