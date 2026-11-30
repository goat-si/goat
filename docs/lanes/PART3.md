# GOAT 2 Part 3 lanes (browser, computer use, right panel, terminal, files, diff, PR)

Design source of truth (read first): https://goat2.lidgeai.com/prd/part3/ (private, Cloudflare Access).
Every machine has the private clone: `~/Developer/goat2-design/prd-src/part3/*.md` (+ `browser.md`, `secrets.md`);
run `git -C ~/Developer/goat2-design pull -q` first. The full lane hand-off page is
https://goat2.lidgeai.com/prd/part3/lanes (`prd-src/part3/lanes.md`); the order and machines are
https://goat2.lidgeai.com/prd/roadmap#병렬-실행-순서 (`prd-src/roadmap.md`). What "done" means for daily use on
the owner's Mac: https://goat2.lidgeai.com/prd/standalone (`prd-src/standalone.md`, rows S1-S25).

**Every rule in `docs/lanes/PART1.md` and `docs/lanes/PART2.md` applies unchanged**: lift from GOAT v1 first (read
real source, record in `docs/PROVENANCE.md`), `structure/` is the code-structure SSOT (propose changes to the owner),
PRD edits only after owner approval, fixed decisions, workspace + kache (never override `RUSTC_WRAPPER`), cxc-loop,
parallel subagents allowed, the merge lock script (incl. the conflict-marker check), **merge only after a fresh
independent review PASS on the exact lane head**, only P0/P1 block, `goat2` always builds, plain `git push origin
goat2` (a rejection means redo merge + gates), lane G rebuilds GOAT 2 (Dev) after merges that touch host/ui/desktop,
never touch `dev`. Ask the owner: `aside session queue <ownerSessionId> "[goat2_<lane> thread <id>] ..."` (owner id
in `structure/50_lanes.md`).


> **Worktree paths (owner rule 2026-11-29):** the `~/Developer/goat2_<name>` paths below are the lanes' branch names only. New lanes get a **GOAT-managed worktree** created at launch (`workspaceStrategy worktree`, base `goat2`, GOAT's worktrees folder on that machine); work in the folder GOAT gives you. See AGENTS.md section 2.

## Part 3 additions
- **v1 pin `916b5ccc1b2`** (same as Parts 1-2). On `juns-macbook-pro`: `~/Developer/goat_v1_ref` (detached at the
  pin). On `mac-studio` / `macbookpro2`: `~/Developer/goat` at that sha (`git -C ~/Developer/goat show
  916b5ccc1b2:<path>`). Read v1 with codemode (`search.content`, `fs.readMany`) and cite `file:line @ 916b5ccc1b2`.
  Lift once, do not chase v1.
- **Thread view belongs to lane F** (`docs/DECISIONS.md` "Thread view is GOAT v1's code"): `MessagesTimeline*`,
  work-group rows, `WorkLog`, `ChatMarkdown` + parts, the composer and `SidebarThreadRow` are lifted by lane F.
  Part 3 lanes never re-lift those files; they add on top after lane F's merges.
- **Clean room.** Some PRD pages cite other products as behaviour references. Those are behaviour only: no code,
  no symbol names, no file paths and no product names from them in this repo. Code may be lifted (with a
  PROVENANCE row: repo, commit, file, license) only from GOAT v1 and the MIT/Apache sources the PRD names
  (Synara, omowright, goat-cu / cua-driver MIT parts, `@pierre/*`, dnd-kit, libghostty-vt, herdr-core).
- One agent tool: the agent sees **`screen_run` only** (always listed; returns "not ready + next step" instead of
  hiding). v1 `preview_*` and `cua-driver` tools stay host-internal.
- Asks (app/site/sensitive action, secure input, merge) go **only** to the composer needs-you dock
  (`structure/70_needs_you_dock.md`); never inline cards in the timeline.
- Neutral palette; `#0169CC` only for "needs you". File icons and git colours are v1's (`@pierre/trees` sprite +
  `apps/web/src/pierre-icons.ts`); diff engine `@pierre/diffs` (v1 version + patch).
- Every surface starts only when its tab opens; hidden tabs pause; nothing is diagnosed at app start.
- Secrets never reach the model, `goat.jsonl`, logs, screenshots, phone mirrors or fixtures.
- **Verification in GOAT 2 (Dev):** each lane's done list ends with its standalone rows. After lane G installs the
  Dev build on `juns-macbook-pro`, the lane (or lane D) runs that scenario in the Dev app there and reports
  `S<n> PASS @ <goat2 sha>` to the owner; the owner ticks `standalone.md`.

## Order (gates)
1. **P3-C** first. Others wait for its first merge, except P3-T, which starts now on its host module and drawer
   lift and rebases on P3-C for the surface kind.
2. After P3-C's first merge: P3-K, P3-V. After P3-C **and** lane F's thread-view merges (timeline, markdown,
   composer, sidebar rows): P3-W, P3-R.
3. After P3-W's tab frame: P3-F, P3-D; P3-B also needs P3-K. P3-S after P3-B + P3-V. P3-U after P3-S + P3-K.
4. P3-A after P3-R + P3-W. P3-G after P3-D + P3-V. P3-M after P3-B + P3-U (not a standalone gate).
5. P3-D2 (lane D) compares each merge with v1 recordings throughout.
Same-file rule: P3-W merges the tab frame first; P3-B / P3-F / P3-D / P3-A / P3-G add only their own tab content.
Host module owners: `screen` P3-S, `cua` P3-U, `files` P3-F, `checkpoint` P3-D, `forge` P3-G, `secrets` P3-V,
`terminal` P3-T; the host skeleton stays lane E's.

## Lanes

### P3-C contracts (Part 3)
- Branch `goat2_contracts_p3`, worktree `~/Developer/goat2_contracts_p3`, machine **juns-macbook-pro**. Lane C rules.
- Scope: additive types in `goat2-contracts` / `goat2-engine-api` + generated `packages/contracts-rs`: right-panel
  surface kinds (incl. work-thread and agents tabs), agent cursor snapshot with `fx`/`fy`, `screen_run` cell
  result + engine `attempts`, secure-input request kinds, usage snapshot, checkpoint / diff scope, forge / PR
  summary, the 3 new timeline item kinds (`FileSearch`, `Checkpoint`, `ThreadCreated`). First merge = the
  smallest set the wave-1 lanes need; announce to all Part 3 lanes before merging.
- PRD: https://goat2.lidgeai.com/prd/part3/stack (`~/Developer/goat2-design/prd-src/part3/stack.md`), `part3/lanes.md`.
- v1: `apps/web/src/rightPanelStore.ts:23-33`, `AgentCursorSnapshot` (contracts), `packages/contracts/src/screenTargetApi.ts`,
  `secretRequest.ts`, `orchestrationV2.ts` item kinds.
- Done: types above, TS + JSON Schema regenerated, drift test green, fixtures, no breaking change; forward-tolerant
  enum rule from step 3h-1 applies to every new persisted enum.

### P3-K agent cursor
- Branch `goat2_agent_cursor`, worktree `~/Developer/goat2_agent_cursor`, machine **juns-macbook-pro** (light TS +
  spec; needs this Mac's screen for the overlay check).
- Scope: `packages/agent-cursor` (spec json + TS motion port), goat-cu theme `goat.default`, host cursor module
  that alone owns phase + point; one look and one motion in the in-app browser, external-browser mirror, mac /
  Windows / Linux overlay, phone.
- PRD: https://goat2.lidgeai.com/prd/part3/cursor (`prd-src/part3/cursor.md`), Paper Part 3 file page 커서.
- v1: `apps/server/src/cua/ScreenCursorPhases.ts`, `ScreenCursorPublisher.ts`, `apps/web/src/components/preview/AgentBrowserCursor.tsx`;
  goat-cu `cua-cursor-motion` + `fixtures/golden.json`.
- Done: TS port passes goat-cu golden trajectories; the GOAT helper no longer draws its own cursor. Dev: part of S22/S23.
- Gate: P3-C first merge.

### P3-T terminal + side chat
- Branch `goat2_terminal`, worktree `~/Developer/goat2_terminal`, machine **macbookpro2**.
- Scope: host `terminal` module over herdr-core `hc` local socket (no node-pty), bounded history; drawer 180px-75%,
  up to 4 splits, move drawer ↔ right-panel tab, one session drawn in one place; side chat as a panel tab with its
  own composer and "Send to main thread"; "open this session as TUI" hand-off (`codex resume`, `claude --resume`).
- PRD: https://goat2.lidgeai.com/prd/part3/sidebar (`prd-src/part3/sidebar.md`, terminal + side chat sections), `part3/lanes.md`.
- v1: `apps/web/src/terminal/ghostty/*`, `ThreadTerminalDrawer.tsx`, `terminalDrawerLayout.ts`, `components/terminal/*`,
  `apps/server/src/terminal/BoundedTerminalHistory.ts`, `apps/web/src/components/sideChat/*`.
- Done: Dev S13 (open, split into two, `git status`, history survives an app restart).
- Gate: starts now (host module + drawer); the panel-tab move waits for P3-C + P3-W.

### P3-V secrets (stages 0-2)
- Branch `goat2_secrets`, worktree `~/Developer/goat2_secrets`, machine **macbookpro2**.
- Scope: host `secrets` module and the dock secure-input card: stage 0 hand-off, stage 1 card (login / code /
  secret / card, origin-bound, one-use ref 24h), stage 2 1Password refs; external password-manager hand-off as the
  PRD secrets page orders it. Vault (stage 3+) is out.
- PRD: https://goat2.lidgeai.com/prd/secrets (`prd-src/secrets.md`).
- v1: `apps/server/src/secrets/SecretRequests.ts`, `packages/contracts/src/secretRequest.ts`, `ServerBrowserSecretFill.ts`,
  login / card fill, `apps/server/src/secrets/onePassword.ts`.
- Done: values never in model / log / screenshot / phone (test asserts it). Dev S6 (login code answered in the dock).
- Gate: P3-C first merge.
- Shared redaction & fallback rules (proposed 2026-11-29): `P3-V` owns the single secret-field/pattern redaction ruleset applied by `P3-B` at capture time (no duplicate ruleset). External vault delegation calls enforce a 60 s timeout and fall back automatically to Stage 0 (direct human sign-in) on timeout or failure.

### P3-W right panel (Part 3 additions)
- Branch `goat2_sidebar`, worktree `~/Developer/goat2_sidebar`, machine **mac-studio**.
- Scope: Chrome-style right-panel tabs (96-192px, scroll arrows, no dropdown), top row = tabs + plus + full view /
  collapse, "+" open menu with disabled reasons, ≡ details (Workspace / Git / Agents, no Usage), usage ring next to
  lane F's model chip (engine events only), Spaces chip + control pill, full view + floating chat, narrow N1/N2/sheet.
  Not the left thread sidebar (lane F, `structure/72`).
- PRD: https://goat2.lidgeai.com/prd/part3/sidebar (`prd-src/part3/sidebar.md`).
- v1: `RightPanelTabs.tsx`, `RightPanelTab.tsx`, `usePanelTabLayout.ts`, `rightPanelStore.ts`, `rightPanelLayout.ts`,
  `RightPanelSheet.tsx`, `rightPanelSurfaceAvailability.ts`, `PanelLayoutControls.tsx`, `ThreadDetailsCard.tsx` / `ThreadDetailsPanel.tsx`.
- Done: tab frame merged first (others build on it); Dev S15.
- Gate: P3-C first merge + lane F thread-view merges.

### P3-R timeline additions
- Branch `goat2_timeline_render`, worktree `~/Developer/goat2_timeline_render`, machine **mac-studio**.
- Scope: only what lane F's lift leaves: 4 tool-call visibility modes (`showAll` default), grouping summaries
  ("Explored" for reads/searches), McpApp / html-render rows (iframe on expand), minimap, rows for the 3 new item
  kinds, big outputs read on expand (`item.readOutput`), tool-output updates batched 100ms. Markdown / code-block
  fixes stay lane F's.
- PRD: https://goat2.lidgeai.com/prd/part3/toolcalls (`prd-src/part3/toolcalls.md`).
- v1: `toolCallVisibility.ts`, `TimelineToolActivityIcon.tsx` extras, `McpAppFrame.tsx` and siblings, html-render rows,
  timeline minimap, `packages/client-runtime/src/work-log/*`; Synara `ToolCallGroupSummaryRow` (MIT, PROVENANCE).
- Done: Dev S5 side by side with GOAT v1 on the same prompt (lane D records it).
- Gate: P3-C first merge + lane F thread-view merges.

### P3-F files
- Branch `goat2_files`, worktree `~/Developer/goat2_files`, machine **macbookpro2**.
- Scope: host `files` module (Rust list / ignore / watch, watch only open folders), Files tab: tree at the panel's
  right edge (collapsible), v1 icons + git colours, viewers (md, image, PDF, CSV, notebook, office, binary, large
  file 16 KB first); also serves MCP `workspace.*` for P5-M.
- PRD: https://goat2.lidgeai.com/prd/part3/files (`prd-src/part3/files.md`).
- v1: `FileBrowserPanel.tsx`, `FilePreviewPanel.tsx`, previews + workers, `pierre-icons.ts`, `WorkspaceEntries.ts`,
  `WorkspaceSearchIndex.ts` behaviour.
- Done: Dev S14.
- Gate: P3-W tab frame.

### P3-D diff + review + checkpoints
- Branch `goat2_diff`, worktree `~/Developer/goat2_diff`, machine **macbookpro2**.
- Scope: host `checkpoint` module (git refs per turn, `refs/goat/checkpoints/...`), Changes tab with scopes This turn /
  Thread / Uncommitted / Branch vs base / PR, file list at the right edge + collapse = diff-only view, user line
  comment → composer, bot review card under the line, file list first and patches on expand, 10 MB cap, workers 2-6.
- PRD: https://goat2.lidgeai.com/prd/part3/diff (`prd-src/part3/diff.md`), https://goat2.lidgeai.com/prd/part3/review-pane (`part3/review-pane.md`).
- v1: `DiffPanel.tsx`, `DiffPanel.logic.ts`, `diffPanelStore.ts`, `DiffWorkerPoolProvider.tsx`, `diffs/*`, `checkpointing/*`,
  `composerContext.ts` review comments.
- Done: Dev S11.
- Gate: P3-W tab frame.

### P3-B built-in browser
- Branch `goat2_browser`, worktree `~/Developer/goat2_browser`, machine **mac-studio**.
- Scope: `<webview>` tabs with address row (Ask at the right end), Annotate / Capture, find / zoom / downloads /
  passkeys; agent control pill; one shared CDP screencast; server browser in a new `apps/browser-helper` (Node, per
  device; tab caps 8/agent, 32/device, 30 min idle); split v1 `Manager.ts` into tab life / input / screencast / recording.
- PRD: https://goat2.lidgeai.com/prd/browser (`prd-src/browser.md`), Paper Part 3 page 브라우저.
- v1: `apps/desktop/src/preview/*` (`Manager.ts`, `SharedScreencast.ts`, `HumanInputGuest.ts`, Annotation*, Passkey*),
  `apps/web/src/browser/*`, `apps/server/src/preview/ServerBrowser*.ts`, `serverBrowserLimits.ts`.
- Done: Dev S22 (browser half). Lane G bundles `browser-helper`.
- Gate: P3-W tab frame + P3-K.
- Additional built-in browser quality gates (proposed 2026-11-29): compact accessibility snapshot (~70% token reduction vs raw accessibility dump, 16 KiB cap, diff-first), multi-rectangle occlusion check (`RectUnion`), cross-origin iframe stitching, capture-time DOM redaction consuming `P3-V`'s single secret-classification ruleset (no duplicate ruleset in `P3-B`), and non-intrusive `1440x900` fixed viewport override (`Emulation.setDeviceMetricsOverride`) on hidden/background tabs with zero focus steals and full teardown restore.

### P3-S `screen_run` + engines
- Branch `goat2_screen_run`, worktree `~/Developer/goat2_screen_run`, machine **macbookpro2**.
- Scope: new crate `goat2-screen-cell` (rquickjs child per thread), host `screen` module, engine adapters:
  `screen.tab/openTab/app/launch`, `ref(n)`, 16 calls per cell, `screen.state` survives turns; engine order,
  localhost rule, `attempts` on the pill, never a silent switch and per-device lazy diagnosis exactly as the PRD
  engines page says; the first-time-user table passes.
- PRD: https://goat2.lidgeai.com/prd/part3/engines (`prd-src/part3/engines.md`).
- v1: `apps/server/src/screenCode/*` (`ScreenRunService.ts`, `ScreenRunChild.ts`, `ScreenRunLimits.ts`, `ScreenCellRowRecord.ts`),
  `screenTargetApi.ts`, `orchestration-v2/ScreenSkills.ts`; omowright `src/engines.ts` behaviour (MIT).
- Done: Dev S22 (agent half: a Codex thread opens localhost, clicks, verifies). Plus: screen.app / launch and a mixed tab+app cell against the typed CUA adapter port with a fake app, and real not-ready / nextStep permission answers (owner 2026-11-30). The real "tab + Keynote in one cell" acceptance belongs to P3-U.
- Gate: P3-B + P3-V.
- Runtime & scope alignment (2026-11-29): `crates/goat2-screen-cell` runs as a per-thread lightweight Rust child process (`rquickjs`) with memory/time caps and OS sandbox isolation (not in-process inside `goat2-host`). Raw background CDP attach to external Chrome is excluded from Part 3 (`BrowserEngine` remains unchanged; a dedicated Chrome MV3 extension is deferred to the post-Part 3 roadmap). `site.note` adds a 1-line domain-matched auto-injection on `tab.goto(url)` with source attribution and an opt-out toggle (proposed 2026-11-29).

### P3-U computer use
- Branch `goat2_computer_use`, worktree `~/Developer/goat2_computer_use`, machine **macbookpro2** (final check on
  juns-macbook-pro's screen).
- Scope: host `cua` module, `apps/desktop/native/computer-use-helper*`, goat-cu pin: app approval in the dock (once /
  always / deny), leases, human input pauses ("Paused, you used the screen · Resume"), stop / stop all; fix the two
  v1 audit gaps (approved-app batches, background runs not counted as screen-taking); screen tab C1/C3.
- PRD: https://goat2.lidgeai.com/prd/browser (`prd-src/browser.md`, computer-use sections), Paper page 컴퓨터 유즈.
- v1: `apps/server/src/cua/*` (`ComputerUseLeases.ts`, `ComputerUseOverlay.ts`, `ComputerUseCursorTools.ts`),
  `packages/shared/src/cuaDriverManifest.ts`, helper app.
- Done: Dev S23. Also: the real "tab + Keynote in one cell" acceptance on a Mac, with goat-cu plugged into P3-S's CUA adapter port (owner 2026-11-30).
- Gate: P3-S + P3-K.
- Driver pin & acceptance criteria: pin `goat-cu` at release tag `cua-driver-rs-v0.69.0-goat.1` = `47b4f00f3bf3e1d96591de3e798e971123a42232` (owner 2026-11-30 16:20, bumped from `4691caa3`: #335 macOS live-call probe isolation, #336 upstream trycua/cua v0.62.0 -> v0.69.0 catch-up with GOAT #285-#335 deltas kept, #337 version + tag; release CI 46364137574 14/14 green incl. slow lanes; use the release assets with their SHA256SUMS + SLSA attestation, no CI-artifact pin). Previous pin `4691caa3` (bumped from `36758aac`: goat-cu main after #322-#331 plus the post-merge-review hotfixes #332 macOS, #333 Windows P0-1, #334 Linux, each PR 3-OS CI 13/13; confirm goat-ci success on main `4691caa3` before the first acceptance run; includes `P3-K`'s `#319-#321`). **Windows hold lifted (owner 2026-11-30):** the post-merge review's Windows `P0-1` (input preflight bypassed by 7 mutating tools) and the 3-OS P1s are fixed in the pinned `4691caa3`; P3-U re-runs its guard scenarios on all three OSes against this pin. The driver already carries the gates below; P3-U wires them into the host/UI and proves them with GOAT 2 scenarios, it does not re-implement them. Acceptance gates: 3-OS Save/Open dialog and OS security-prompt guards (macOS SecurityAgent, Windows UAC/LockApp, Linux polkit); macOS `#158` key hand-back race fix and `AlreadyKey` focus skip (`>= 95%` background pass-rate regression gate) plus a 2 ms screen-lock precheck; 3-OS crash-safe held-input journal and stray background popup cleanup; Windows background-first actuation with foreground-fallback disclosure, UIPI pre-refusal, capture-exclusion affinity (`WDA_EXCLUDEFROMCAPTURE`), and synthetic input swallow detection (`windows-harness` MIT may be referenced with a `docs/PROVENANCE.md` entry).

### P3-A agents list
- Branch `goat2_agents_view`, worktree `~/Developer/goat2_agents_view`, machine **mac-studio**.
- Scope: 1-3 inline rows, 4-12 summary row, 13+ needs-you/failed first + "View all N" → Agents tab (virtual list,
  filters, bulk stop), subagent detail page, composer chip; status batched 1/s, hidden agents not rendered.
- PRD: https://goat2.lidgeai.com/prd/part3/agents (`prd-src/part3/agents.md`).
- v1: `ProviderSubagentBar.tsx`, `ThreadRelationshipsControl.tsx`; Synara (MIT) `SubagentRunCard`,
  `SubagentRunningChip`, `SubagentsDockPane`.
- Done: Dev S16.
- Gate: P3-R + P3-W.

### P3-G forge + PR (+ commit / push)
- Branch `goat2_forge`, worktree `~/Developer/goat2_forge`, machine **macbookpro2**.
- Scope: `apps/forge-helper` (Node, v1 packages) behind a Rust `forge` trait in the host; branch-toolbar git actions
  (Commit / Push / Create PR, v1 `GitActionsControl`); PR chip in the thread header, PR tab (Summary / Guide /
  Timeline / Code, checks), PR list; merge / close via the dock; v1 caches (list 30s, detail 60s, checks 15s) only
  while a PR surface is open; tokens via P3-V, never to the bot; forge settings page.
- PRD: https://goat2.lidgeai.com/prd/part3/forge (`prd-src/part3/forge.md`).
- v1: `packages/source-control-*`, `PullRequestService.ts`, `threadPullRequestLink.ts`, `mcp/toolkits/pullRequests/*`,
  `components/pullRequest/*`, `apps/web/src/components/GitActionsControl.tsx` + `.logic.ts`.
- Done: Dev S12 (commit → push → create PR from a worktree thread; PR chip within 10s).
- Gate: P3-D + P3-V.

### P3-M mobile browser (not a standalone gate)
- Branch `goat2_mobile_browser`, worktree `~/Developer/goat2_mobile_browser`, machine **mac-studio**.
- Scope: float 184px, full-screen browser with control pill + bottom address row, CU card with Take over / Stop,
  external-browser mirror (screenshot when watched, fps label), "Do this on the Mac" fallback.
- PRD: https://goat2.lidgeai.com/prd/part3/lanes (`prd-src/part3/lanes.md`), Paper page 모바일.
- v1: `apps/mobile/src/features/browser/*` (`ThreadBrowserFloat.tsx`, `BrowserPreviewRouteScreen.tsx`,
  `preview-stream.browser.ts`), `features/threads/ThreadComputerUse*`.
- Gate: P3-B + P3-U.

#### P3-M map (2026-11-30, thread mcp:c1c12f95-ddf5-4b3b-8414-3ab71331763a)

The UI is already here: M-0 lifted every file named above byte-identical to v1 @916b5ccc
(`apps/mobile/src/features/browser/*`, `threads/ThreadComputerUseCard.tsx`, `threadComputerUseEntry.tsx`) and
it is mounted as in v1 (`ThreadDetailScreen.tsx:1247` float, `:251` opens route `ThreadBrowserPreview`,
`Stack.tsx:882`). What is missing is every data source under it. P3-M's work is those sources, not the views.

| v1 piece @916b5ccc | Reads in v1 | GOAT 2 source | Exists on goat2? |
|---|---|---|---|
| Float 184px (`ThreadBrowserFloat.tsx:17` `PLAYER_LONG_SIDE`), full screen (`BrowserPreviewRouteScreen.tsx`), tab menu | `state/preview.ts:66-117`: `preview.list {threadId}` + `preview.events` (serverEpoch/revision replay), filtered to `runtime === "server"` (`:129-137`) | per-thread browser tab list frame (lane C `BrowserSurface`; desktop keeps it in web localStorage for now, `structure/00_map.md:47`) | no frame |
| Live picture + touch/keys back (`PreviewStreamWebView.tsx`, `preview-stream.browser.ts`) | `state/preview.ts:183-218`: hub ticket for `/api/preview-stream` (`client-runtime/src/preview/serverBrowserStream.ts:21`), served by v1 `apps/server/src/preview/ServerBrowserStream.ts` | stream of P3-B's screencast plus input, over the phone's `goat2` service line | no route |
| Bottom address row 40px, Back/Forward/Reload pills (`BrowserPreviewRouteScreen.tsx:253-286`) | same stream's command channel | same | no route |
| CU card (`ThreadComputerUseCard.tsx`, `threadComputerUseEntry.tsx`) | thread turn items + `useTurnItemDetail` | `subscribe_thread` items (M-B) | wire yes, phone codec no |
| Phone socket for all of the above | v1 hub proxy | `pen/mobile` `Dial` (M-A) | Go package yes; `gomobile bind` not run (owner-only toolchain) |

Not in v1 mobile, so written new from the PRD (part9/screens.md section 8, browser.md, engines.md section 7):
the agent band with Take over / Stop on the full-screen browser (M2) and on the CU card (M3), the "has control"
line under the float (M1), the Aside mirror with "Live · N fps", and the "Do this on the Mac" line.

Two facts the PRD does not settle. (1) v1's phone shows only server-browser tabs (`runtime === "server"`,
v1 `ServerBrowser*.ts`), never the desktop webview tabs; GOAT 2's equivalent is P3-B's `apps/browser-helper`,
which is not built yet, while engines.md section 7 has the phone watch the desktop's own tabs through
`SharedScreencast.ts`. (2) Every row above needs a host frame or route owned by lane C / P3-B / P3-S first.
Owner decision 2026-11-30: follow GOAT 1, the phone shows browser-helper server tabs first; desktop tabs through
`SharedScreencast` are a deliberate later slice. Proposals for (b): `docs/lanes/P3M-proposals.md`.
Slice order: (a) this map; (b) contracts for the tab list + stream (lane C, P3-B); (c) a mobile `preview` source
behind `state/preview.ts` on those frames, with the views untouched; (d) the new agent band, mirror and
"Do this on the Mac" pieces. (c) and (d) can only be verified in a real phone run after M-A and M-B land.

### P3-D2 parity (lane D continues, `goat2_parity`, juns-macbook-pro)
- Per lane: v1 vs GOAT 2 scenario (browser open/act/verify, CU approve+act+stop, `screen_run` mixed cell, diff
  scopes, PR read) recorded and compared; deliberate differences written in `docs/parity/`.

Lane E keeps the host skeleton and reviews new host modules. Lane G bundles `browser-helper`, `forge-helper`,
`goat2-screen-cell` and the computer-use helper, and rebuilds Dev after merges.
