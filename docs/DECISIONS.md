# GOAT 2 decisions

Durable decisions only. The live list with open questions is the PRD:
PRD `decisions` (source `prd-src/decisions.md`).
Newest at the bottom.

## 2026-11-28

- **Color.** One blue dot (`#0169CC`, GOAT's unread colour) plus black counts on the rail. No red,
  green or orange state colours. Mobile Threads tab follows the same rule: Input and Approval labels
  blue, Working, Done and PR badges grey. Exceptions: bot face colours and GOAT context-chip accents
  (they say what kind of content a chip is, not a state). `--color-decide` / `--color-done` in
  DESIGN.md are retired. Fleet panel exception (owner 2026-11-30): inside Fleet (graph, Table, Analysis) machine health and
  load keep v1/Paper colours (online `#34C759`, heat orange/red, red alerts); "Needs you" stays `#0169CC` there too. App needs-you dots now use `#0169CC` (`apps/web/src/face/BotFaceV1.tsx`,
  `apps/web/src/paper/parts/`). Needs sign-in / Needs repair dots are `#D83A3A` (`ModelChip.tsx`,
  decision 2026-11-29).
  **Superseded in part (2026-12-24, 2026-12-25):** unread is the blue dot, needs you and needs sign-in are the amber dot;
  see those entries below.
- **Execution.** The record is structured events: Codex app-server, Claude Agent SDK, ACP for the
  rest. Bots and threads render the same orchestration v2 view. A terminal is a per-pane lens and a
  hand-off ("open this session in the TUI" = `codex resume` / `claude --resume`), never a second
  driver of the same session. CLIs with no protocol get a basic UX from their session log plus hooks,
  marked "basic".
- **CLI runner.** CLIs must be able to run inside herdr-core (`hc`, Apache-2.0): start
  `<agent> acp` (or app-server) in an hc terminal so a person can attach at any time, while the UI
  draws from events. hc only keeps terminals alive and runs them remotely ("Core draws nothing");
  the conversation ledger stays in GOAT.
- **Toolchain.** Same as GOAT: vite-plus (`vp`) + tsc-rs + oxlint, without GOAT's bottlenecks.
  GOAT today carries 48 `goat/*` JS-plugin lint rules, an 819-file code-budget baseline, 559 lint
  backlog entries and a 950+ line `vite.config.ts`. In goat2: save/commit loop runs native oxlint
  rules only; JS-plugin rules stay few and run on changed files; typecheck is per package with
  cache; baselines start at zero and may only shrink; config is split by concern; `check:changed`
  gets a time budget and CI reports when a change exceeds it (number to be set).
- **macOS top bar.** Keep the code value, 52px (`MACOS_WORKSPACE_TOPBAR_HEIGHT`). It does not look
  tall in the real app; Paper boards are what looked large, so Paper follows a capture of the app.
  **Superseded (2026-11-28):** see "Top bar 40px" below.
- **Mobile account button.** Top-left account button stays in the same place on every top-level
  tab (Bots, Threads, Inbox, Library). Inside a pushed screen (bot chat, thread, panes) that spot is
  Back.
- **Archive location (open).** After 90 days a thread folder (compressed) moves off the laptop:
  Cloudflare R2, AWS S3, or a "hub machine" (one of your own machines with a big disk). Proposal:
  hub machine by default, R2 as an opt-in.
- **Bot reply modes (proposal, open).** Two outcomes after the first reply: answer-and-done (the
  first message is the whole answer) and ack-and-report-later (one line naming the first step, work
  continues, the result arrives as a new message). GOAT today splits on "does the turn call a tool"
  (`channelBotSessionBrief.ts:52`, receipt = first assistant message, 20 s / 55 s fallbacks in
  `ChannelSessionFirst.ts`); other bot apps let the agent send a short note when work will take long and
  move running work to the background when a follow-up arrives. Proposal: read-only lookups that finish within 10 s stay answer-and-done; the ack
  is an explicit `send_to_user(kind: ack | result)` tool; keep GOAT's 20 s / 55 s safety and one
  receipt per input; follow-ups get an immediate reply while running work moves to the background;
  finished background work wakes the bot. Full write-up: PRD page `bot-reply`.
- **No spinner beside a face.** A working bot is shown by its moving face on web, desktop and
  mobile; list/tile/rail faces step about once a second, only the open chat's face animates
  smoothly; spinners stay only where no face is drawn. Evidence: observed in other bot apps' UI, GOAT `AGENTS.md`
  no-continuous-repaint rule. MOTION.md rules 8-9.
- **Left rail bots (hard rule).** The leftmost rail shows only the main bot (GOAT) by default.
  Any other bot is added only through the rail's "…" button (placed right above the rail divider)
  and its search popover. Pinning a bot tile or listing it in the sidebar never adds it to the rail.
  This replaces the earlier "collapsed rail shows GOAT then pinned faces".
- **Main bot on the rail.** Clicking it opens the main bot chat and switches the second sidebar to
  the bot sidebar (pinned tiles, Needs you, Bots), from any mode (threads, inbox).
- **Repo and names.** GOAT 2 lives on the `goat2` branch of `goat-si/goat` (no common ancestor with
  `dev`; local only for now). Each feature gets a `goat2_<feature>` branch and a worktree of the same
  name at `~/Developer/goat2_<feature>`, lowercase English snake_case (`goat2/<x>` is impossible
  while a `goat2` branch exists). Package folders stay kebab-case, code and record fields camelCase,
  as in GOAT 1. First worktree: `~/Developer/goat2_thread_store`.
- **Language and runtime.** Part 1 is TypeScript + Node + Effect 4. GOAT 1's bottlenecks were
  structural (full-list reads, whole-message resends, a shared Codex process, no caps), not the
  language. The packaged host runs as Electron 44's Node 24.22 (`ELECTRON_RUN_AS_NODE`, as GOAT 1),
  so host code uses Node 24 APIs only. Rust only for herdr-core and the computer-use helper; a host
  piece moves to Rust only if the stall recorder shows repeated >100 ms stalls from it that
  `worker_threads` does not fix.
  **Superseded (2026-11-28):** see "Host is Rust from the start" below.
- **Part 1 thread structure.** Decided 2026-11-28; see the PRD Part 1 chapter
  (PRD `part1`): per-thread folder with `goat.jsonl` as the
  only source, card index rebuilt from folders, one Codex process per thread, caps 4 runs / 2 starts
  / 4 children per bot / depth 1, quitting the app ends the work (meaning corrected 2026-11-29 below: stopping a
  machine's GOAT server ends that machine's work only), append-only text streaming.
- **Host is Rust from the start (supersedes the TypeScript + Node entry above).** UI stays
  TypeScript/React. Codex via the official `codex-app-server-protocol` crate, Claude by driving the
  `claude` CLI's stream-json control protocol directly (what the Agent SDK wraps), ACP via Zed's
  `agent-client-protocol` crate, MCP on `rmcp` keeping GOAT 1's agent-surface shape. GOAT v1
  behaviour (thread.send/wait/watch/report_result, queue edit/promote-to-steer, child wakes, follow-up
  modes, restart settlement) is ported with equal behaviour, checked against v1's capability flags
  and recorded-session scenarios. Builds run through GOAT v1 on other hosts, not in Aside.
- **Top bar 40px (supersedes "macOS top bar 52px").** The rail is 44px, so the top bar is 40px on every
  desktop screen. Paper boards updated 2026-11-28 ~21:35 KST and re-exported to `design/paper/part1/`.
- **Thread timeline = GOAT v1's rendering.** Working row ("Working for <timer>"), work-log groups and
  "Worked for {duration}" folds are lifted from v1 `apps/web/src/components/chat/`, not redrawn from Paper.
- **The old prototype UI is obsolete.** The Dev app and the published prototype must show the Paper UI
  (lane F), not the pre-rail prototype.
- **Lift from GOAT v1 first, always from the real code.** Whatever can be carried over from v1 (components,
  types, algorithms, copy, icons, tokens, tests) is carried over; new code only where v1 has nothing usable or a
  GOAT 2 decision differs. Agents must read v1 source (`~/Developer/goat` `origin/dev`), never screenshots or
  memory, and record every lift in `docs/PROVENANCE.md`. Applies to code and to Paper boards.
- **Workspace flush to the window bottom.** No bottom/right inset around the workspace; left corners rounded 14px (top-left and bottom-left), borders top + left only: no bottom or right line. Paper boards fixed 2026-11-28.
- **Composer model picker: two controls, as in GOAT 1** (Jun 2026-11-29, corrects the same-day "one chip, two
  layers" note; Paper P4 `1QM8-2`, states P4b `2O3S-0`, bot field P5 `1QYE-2`). The model control opens the model list
  (v1 `ProviderModelPicker`: rail, favorites, search, list); the separate effort control ("High") opens v1
  `TraitsPicker.tsx` `ComposerTraitsPicker` as is (step name, `model ›` which opens the model list, slider with step
  dots, other options as segmented toggles). A model without effort steps shows no effort control. The model list has
  no effort row and no sign-in banner (`ModelPickerProviderNotices` dropped): a provider that needs you gets a red
  status dot (v1 `ProviderInstanceIcon` `statusDotClassName`, 8px, 2px ring), also on the model logo when it is the
  chosen provider; clicking it shows sign-in in place (`Sign in` opens the P2 flow, `Open Providers`). The bot model
  field (P5) is a model field plus a separate effort field. Page colour: every "Needs sign-in" dot on the Providers
  boards is the same red as "Needs repair" (`#D83A3A`), no longer blue.
  **Superseded (2026-11-30, 2026-12-25):** one panel, see "Composer model picker v2"; needs sign-in is the amber dot.
- **Needs-you requests dock at the composer** (owner, 2026-11-29). Decisions, approvals, questions and sign-in/secret requests from bots and threads show directly above the composer until answered, expired or withdrawn, as GOAT v1 does (`ComposerPendingApprovalPanel`, `ComposerPendingApprovalActions`, `ComposerPendingUserInputPanel`, `ApprovalDockBanners`); the transcript keeps one quiet line. Three or more collapse to one row. Paper: bot home family + `2TLS-3`.
- **One GOAT server per machine; stopping it ends only that machine's work** (owner, 2026-11-29; corrects the
  meaning of "quitting the app ends the work"). Work running on another machine's GOAT server never stops because
  some other machine's app or server quit, slept or disconnected; its results wait on that machine (on-disk outbox,
  delivered once by request id) and reach the asker when it comes back. Stop cascades only on an explicit human stop.
  Each machine runs exactly one server per data dir: the desktop app attaches to the running server if `host.json`
  names a live, answering one, otherwise it starts it, and never runs a second server next to a headless or
  SSH-started one (GOAT v1's two-servers problem, v1 `structure/decisions/ADR-0024-one-host-server.md`
  @ `916b5ccc1b2`). Headless machines (servers, VMs) install the server with a small script (lift v1
  `scripts/install-goat-server.sh`) and run it as a service (launchd, systemd user unit, Windows Task Scheduler
  as Pen does). On a desktop, keeping the server after the app quits is a setting (proposed default: app-owned,
  ask before quitting while this machine has running work). Part 1 behaviour stays valid for the app-owned mode;
  the target changes (lanes E, G, Part 4 = device mesh and remote): a live answering host is attached, not killed; the token is per server
  start, read from `host.json`; quit never stops a server the app did not start. Design:
  PRD `lifecycle`.
- **The device mesh keeps working when any one machine or relay is down; the goal is agentic Kubernetes** (owner,
  2026-11-29). No single point: a person-chosen Home machine is the preferred leader of a small replicated control
  log (proposal: openraft over a Pen service stream, 1/3/5 always-on voters) and hands over when it is down; LAN direct paths are built from the first remote step (decided). Proposal, not yet
  fixed here: Pen nearly as is, relay metered from day one, direct free, no model
  traffic relayed by default, no connect-all at startup, at least two relays. PRD `mesh-design`.

## 2026-11-29

- **Thread view is GOAT v1's code, not Paper parts (owner, 2026-11-29).** The thread view is the part of GOAT
  the owner shaped most carefully, so everything in it renders from v1 components lifted verbatim, and the
  Paper-generated parts (`P.Tl*`, `P.Tls*`, `WorkFold`, `stepRow`) are retired there: sidebar rows
  (`SidebarThreadRow.tsx` incl. its status slot: grey `text-muted-foreground` spinner + `sidebarWorkingLabel`,
  Waiting / Input / Approval / Failed icons), launch fold and shelves, the timeline (`MessagesTimeline*`,
  `TimelineWorkGroupRows`, `TimelineWorkEntryRow`, `WorkLog`, "Working for" / "Worked for"), message markdown
  (`ChatMarkdown` and its parts) and the composer (`ChatComposer`, `ComposerSurface`, `QueuedRunsControl`).
  Only the data seam is new (GOAT 2 log -> v1 item shapes). For this area the code is the source of truth and the
  Paper boards are redrawn from it afterwards, not the other way round. Where a GOAT 2 rule differs (blue only
  for needs-you, docs/structure/72 sections, docs/structure/70 dock) it is applied as a small, recorded change on top of
  the lifted v1 file.

- **Default runtime mode is `full-access`, for every engine (owner, 2026-11-29).** A thread, bot, MCP-launched
  thread or scheduled run that does not pick a mode starts `full-access`; the composer access control defaults to
  Full access. Each engine maps it to its widest mode: Codex (danger-full-access sandbox, never-ask approvals as v1),
  Claude (`bypassPermissions`), SDK engines (Cursor, OpenCode, Muse, Pi), built-in ACP agents (Grok, fx,
  Antigravity) and ACP registry agents (their own yolo / bypass / auto-approve mode, chosen from the modes the agent
  reports; if none exists, the closest one plus a visible note). A mode a person lowers stays on that thread.
  Unchanged cap: an unlinked person's ceiling (Part 8) stays `approval-required`.
  **Superseded in part (2026-12-27):** Cursor and Gemini CLI support ended (#7610, `a59551ce55e`, 2026-12-28), so neither starts a run.
  The `full-access` default is unchanged.
- **Pen 2: GOAT 2's own copy of Pen** (owner, 2026-11-29). The GOAT v1 Pen node, relay and contract (Go) move into
  `pen/` on this branch and become GOAT 2 only: no compatibility with or migration from GOAT v1 meshes (the owner is the
  only Pen user). Separate identity dir (`~/.goat2/pen`), OS service name, relay hosts and protocol name, so it can run
  next to GOAT v1 Pen on one machine. The host talks to it over its control socket (`service.register`,
  `watch.snapshot`). No separate `goat-si/pen` repo; GOAT 2 lanes still never touch `dev`. Login, billing, push, the
  public gateway and GOAT VM management live in a private `goat-si/goat-cloud`; GOAT VM uses one `VmProvider` shape,
  Boat first (GOAT-held key, lifting v1 `BoatClient`). Plan: PRD `part4/plan`.
  **Superseded in part (2026-12-28):** Pen 2 is Rust (`crates/goat2-pen-*`); the Go node was removed (#7588, `ef29b6b0de2`).
  `pen/` keeps the protocol, conformance vectors, installers and scripts.
- **Assistant answers keep single line breaks** (owner, 2026-11-30): deliberate GOAT 2 difference from v1, which renders
  soft breaks as spaces except in "★ Insight" blocks (`packages/shared/src/markdownPipeline.ts:770`); GOAT 2 passes
  `lineBreaks` for every assistant answer, so "one item per line" output shows one item per line. Code blocks, tables and
  lists are unchanged.
  **Superseded in part (2027-01-02):** the bot chat keeps them only in "★ Insight" blocks, see "Docs follow the code".
- **Assistant answers keep single tildes literal** (owner, 2026-11-30): deliberate GOAT 2 difference from v1, whose
  assistant markdown uses remark-gfm defaults (`packages/shared/src/markdownPipeline.ts:273/:289`), so '1만~2만 줄' struck
  the text between two tildes. GOAT 2's assistant lists set `singleTilde: false` like v1's user list; `~~double~~` still
  strikes. See docs/parity/answer-tildes.md.
- **UI without a Paper board is built now** (owner, 2026-11-30): screens that have a Paper board follow it; screens without one
  (Settings sub-pages projects / storage / source-control / integrations (Skills & MCP) / relay, ConfirmDialogHost,
  ToastProvider, CustomSnoozeDialog, AddProjectToMachineDialog, ThreadFindBar, BotSettings / BotMemory editing, banners and
  dialogs) are implemented now from Paper tokens / colours / window frame + `docs/DESIGN.md` + GOAT 1's real UI code (cite
  file:line in PROVENANCE). Do not park a control whose backend exists as `Planned`; the 2026-11-28 Planned-shell rule stays only
  for screens whose backend does not exist yet. No lying controls: a visible control either works or says why it cannot.
- **Composer model picker v2: one panel with model list + effort + speed** (Jun 2026-11-30, supersedes the 2026-11-29
  "two controls" entry above; image `design/proposals/model-list-effort-speed.png`). Pressing the model chip is enough: one
  panel opens with v1's provider rail (red status dots stay, #D83A3A) + search + model list in the middle, a **vertical effort
  slider on the right** (level name on top, "Effort" under it) that follows the selected/hovered-then-picked model and is hidden
  when the model has no steps, and a **Speed row at the bottom**: one compact segmented control (v1 ToggleGroup) with exactly
  the tiers that model offers (Codex: Standard | Fast | Ultrafast; others: Standard | Fast; no row when it offers none).
  The separate effort popover/button goes away; the chip shows "<model> · <effort>" (+ speed icon when not Standard) and every
  part of it opens this same panel. Sign-in panel on a red-dot provider stays as before.
- **Paper is optional; never put every screen into Paper** (Jun 2026-11-30, strengthens the same-day "UI without a Paper board
  is built now"): no screen waits for a Paper board, and lanes and the owner must NOT draw boards for every screen. Without a
  board, build from Paper's design sense (tokens, colours, spacing, window frame) + `docs/DESIGN.md` + GOAT 1's real UI code.
  Boards are drawn or updated only when Jun asks for a design or a new visual direction must be agreed before code.
- **Composer shows only the context ring** (Jun 2026-11-30): the provider quota ring ("Weekly · N% left · resets …") is removed
  from the thread composer; only the context-window ring stays (threads and bot chat). Provider quota stays on the Usage
  surfaces (Settings › Providers / usage page), not next to the model chip.
- **Bots always wear GOAT's own face** (Jun 2026-11-30): every bot avatar on desktop, mobile app and mobile Paper boards is drawn
  with GOAT 1's face engine (`client-runtime/src/goatBot/face.ts`, `faceHead.ts`, `GoatBotFace.tsx`; mobile
  `features/goat-bot/GoatBotFace.tsx` @ 916b5ccc1b2), never initials, emoji or generic avatars.
- **Thread rows: desktop and mobile are SEPARATE, each GOAT 1's own row as is** (Jun 2026-11-30, 20:45; corrects the
  same-day "three lines" entry and the "desktop = mobile card" entry, both the owner's mistakes). **Desktop** = GOAT 1 desktop
  `apps/web/src/components/sidebar/SidebarThreadRow.tsx` `variant="card"` @916b5ccc1b2 (already lifted; variant chosen as v1
  Sidebar.tsx `resolveNestedRowVariant`): line 1 provider icon, title, hover actions (PR, snooze, settle), blue needs-you dot;
  line 2 project folder name, origin, PR badge, globe + short device name for remote rows; "▸ N threads" under a parent.
  **Mobile** = GOAT 1 mobile `ThreadListV2` card (thread-list-v2-items.tsx) as is, with one deliberate change (Jun 20:55): the
  status slot is icon-only like desktop (spinner for working, v1 desktop's icons for waiting/failed/done; no 'Working 3m' text,
  no live duration); visible text stays only for Approval and Input, as on desktop. The two rows differ, but are equally simple.
  Neither gets a preview line or extra badges.
- **Home gets a "Now" strip on top** (owner decision on Jun's "홈은 위에 하나 더", 2026-11-30): above the pinned bots on the
  desktop bot home and the mobile Bots tab, one row of up to 3 compact cards across all machines: things that need you first
  (blue dot, the question in one line, Answer), then running threads (live "Working 3m", machine, provider logo). Tap opens it.
  Hidden when nothing needs you and nothing runs. No new data: it reads the existing cards/inbox feeds.
  **Superseded (2026-12-05, D3):** desktop Bot Home (`a9f8fda6dcb`, `b6c0e721123`) and the mobile Bots tab (`a1836ee6cf1`)
  show bots only: no "Now" strip and no "Bot activity" list of coding threads. Decisions live in Inbox, and a bot with
  something for you wears a blue dot.
- **Model picker lists the whole catalog** (owner 2026-11-30, from Jun's screenshot of picker v2 showing only the selected
  rail provider's models): with an empty search the list holds every enabled provider's models in one scrolling list, a
  header per provider in rail order (Favorites first, then providers; a locked-out provider only when it needs sign-in).
  A rail icon jumps to its section and the rail selection follows the scroll position; search filters across every
  section, still a header per provider; arrow keys move through the whole list. The provider lock, the current model's
  check, stars, the effort column and the speed row stay as before. `apps/web/src/providers/ModelChip.tsx`.

- **Composer keeps v1's two-row structure; only the resting editor is one line** (Jun 2026-12-01 03:15, corrects the
  compact 1-line pill of 6d750f0a139): row 1 the editor (placeholder line), a gap, row 2 v1's controls row (+, runtime
  mode, model chip, context ring, send) in v1's arrangement. Resting editor height = one line, grows with content to the
  max. No single-row pill mode; expanded state = v1. No visible stash/bookmark button (42a33f90694). Threads and bots.

- **One search entry per place; the account icon is always at the rail bottom** (Jun 2026-12-01 03:17, UX ruling by the
  owner): the rail has no Search icon (it duplicated the sidebar's). Global search is Cmd+K (v1 command palette). The thread
  sidebar's "Search" field is GOAT 1's inline thread search (v1 SidebarThreadHeader "Search threads" + SidebarSearchResultRow),
  not a second palette button. The account icon sits pinned to the bottom of the rail on every screen (home/bots, threads,
  inbox, fleet, settings), never in the middle of the icon list.

- Subagents open in the right panel; Full View promotes to the main view (Jun, owner 2026-12-01 13:16).

## 2026-12-03

- **Public GOAT 2 release pipeline and desktop channels** (owner, 2026-12-03 17:0x, 17:5x, 18:2x). GOAT 2 cross-platform binary releases (`darwin-arm64`, `linux-x64`, `linux-arm64`, `win-x64`, `win-arm64`) publish publicly to `goat-si/goat2-releases` (source stays on `goat-si/goat` `goat2` branch; nothing is committed on `dev`). Every release is cut from a `goat2` commit by pushing a `goat2-v<version>` tag (or `goat2-dryrun-v<version>` for an end-to-end dry run without publishing); both `goat2-v*` and `goat2-dryrun-v*` tag patterns must be protected by GitHub tag rulesets because dry-run tags also schedule `mac-studio`. Hosted `prepare` enforces `goat2` ancestry, exact-commit green `CI` across all 5 required jobs, annotated tag target binding to `EVENT_SHA`, and `Promoted-From:` provenance verified against the promoted nightly's `goat2-release-manifest-nightly-*-<sha12>.json` full 40-char `.commit` before scheduling any build runner (`mac-studio` for signed/notarized macOS arm64; `desktop_other` using explicit Rust target triples, v1 `goat-ci.yml:117` `LIDGE_RUNNERS` fallback for `linux-x64`, and hosted `ubuntu-24.04-arm`/`windows-2025`/`windows-11-arm`, unsigned Linux/Windows desktop per v1 `goat-nightly.yml:379,722`). `assemble` binds to environment `goat2-release-assemble` and `publish` binds to `goat2-release-publish`. Production releases mandate Ed25519 signing (`GOAT2_RELEASE_ED25519_PRIVATE_KEY` + `GOAT2_RELEASE_PUBLIC_KEY` or `apps/desktop/resources/release-public-key.pem`), failing early in `desktop_mac`/`desktop_other` if no public key is provisioned, verifying packaged public keys via `--expect-public-key-file`, and running `assemble --require-feed-signature` to emit signed desktop update feeds and `SHA256SUMS.sig` (verified by `crates/goat2-host/src/update.rs` and required/uploaded by `publish-release.ts`). Release titles (`GOAT 2 Nightly <ver> (<sha12>)` prerelease, `GOAT 2 <ver> (<sha12>)` full release) and desktop/manifest asset filenames (`GOAT-2-<channel>-<ver>-<sha12>-darwin-arm64.{dmg,zip}`, `GOAT-2-<channel>-<ver>-<sha12>-linux-{x64,arm64}.tar.gz`, `GOAT-2-<channel>-<ver>-<sha12>-win-{x64,arm64}-setup.exe`, `goat2-release-manifest-<channel>-<ver>-<sha12>.json`) carry both the channel and 12-character `goat2` commit SHA, while headless server archives (`goat2-host-darwin-arm64.tar.gz`, `goat2-host-linux-{x64,arm64}.tar.gz`, `goat2-host-windows-{x64,arm64}.zip`, each carrying the full 4-binary runtime inventory `goat2-host`, `goat2`, `goat2-acp-mcp-bridge`, `goat2-screen-cell`) plus `latest` and `feeds/host-<channel>.json` match `install-goat2-server.{sh,ps1}`. Stable promotion (`node scripts/goat2-release.ts promote <nightly-tag> to stable`) rebuilds all 5 targets from the exact promoted nightly's immutable commit with `--channel stable` (matching v1 `goat-nightly.yml:9-15`) so `GOAT 2.app` gets its own `si.goat.goat2` identity, fresh Developer ID signing, and Apple notarization without trusting mutable release assets. Publishing enforces monotonic SemVer rollback protection and publishes the GitHub Release live before syncing `main` feeds and installers. Desktop channels run side by side without colliding:
  - **Dev**: `GOAT 2 (Dev).app`, bundle id `si.goat.goat2.dev`, scheme `goat2-dev://app`, data dir `~/.goat2-dev` (Dev Pen channel), host port `3873`, helper `si.goat.goat2.dev.computer-use`, no update feed.
  - **Nightly** (L1 `d23021ae66`, live owner install — unchanged): `GOAT 2 (Nightly).app`, bundle id `si.goat.goat2.nightly`, scheme `goat2-nightly://app`, data dir `~/.goat2` (Release Pen channel), host port `3874`, helper `si.goat.goat2.nightly.computer-use`, update feed `https://raw.githubusercontent.com/goat-si/goat2-releases/main/feeds/nightly.json` (channel-locked to `nightly`).
  - **Release (stable)**: `GOAT 2.app`, bundle id `si.goat.goat2`, scheme `goat2://app`, data dir `~/.goat2-release` (Release Pen channel), host port `3875`, helper `si.goat.goat2.computer-use`, update feed `https://raw.githubusercontent.com/goat-si/goat2-releases/main/feeds/latest.json` (defaults to `latest`; may opt into `nightly`).

## 2026-12-06

- **Root `DESIGN.md` is the canonical UI SSOT (supersedes `docs/DESIGN.md` Paper draft).** Phase 1 Desktop/Web standardizes on **Recessed Precision / Layered Neutral**: pure carbon Light (`#F5F5F5 -> #FAFAFA -> #FFFFFF`, code well `#F7F7F8`, bottom merge `#FAFAFA`) and OLED deep black Dark (`#0B0B0C -> #070708 -> #020203`, code well `#0A0A0B`, composer `#0E0E10` + `--composer-float`, bottom merge `#020203`), dual `14px` left-arc seams (`border-top` + `border-left` only) on both Sidebar and Main Well, unified `96px` 3-pane bottom merge fade with `z-index: 30` crisp bottom controls, intact `KEYCAP-DEPTH-01`, `14px` default interface font size (`>= 12px` floor), pure monochrome ink primaries (`FE-COLOR-RESTRAINT-01`), unified `1.75px` monochrome UI SVGs + `@goat2/provider-icons` + `@goat2/bot-face` (zero 2-letter uppercase monograms), and `NEW-CHAT-MODEL-01` last-used model pre-selection.
  **Superseded in part (2026-12-17):** the surface colours and the `96px` merge fade; see the 2026-12-17 entry.
- **Topbar layout freeze & bell removal.** The `40px` topbar keeps `[● ● ●][◧][<][>]` fixed beside macOS traffic lights, right-aligns `[GOAT logo SVG]` flush to the sidebar edge (removing `GOAT` text and the topbar notification bell), separates the `13px` Main Well breadcrumb without a vertical divider line (tracking sidebar width 1:1), and freezes the right 4-chip order (`[Side chat] [Thread details] [Terminal] [Right panel]`).
- **Unified Settings IA (4 groups · 10 pages + `Fleet & Devices ↗`) & strict `720px` single-column layout.** Compresses 7 groups / 24 pages into 4 groups · 10 pages (`App`: `General`, `Appearance`, `Account`; `Agents`: `Providers`, `Bots & Channels`, `Skills & MCP`; `Workspace`: `Projects & Git`, `Memory & Storage`; `System`: `Computer Use`, `Security & System` + `Fleet & Devices ↗` jumping to the unified `Fleet` control center) with zero setting loss and permanent redirects for all legacy routes. Every Settings page renders in a `max-width: 720px` single-column vertical stack inside `<SettingsPageShell>` with `>` inner drill-down sub-settings (no horizontal 2-column splits inside Settings), universal `<- Back to [prev] (Esc)` return to `ui.returnContext`, and `?scopeMachine=` preservation across every cross-link.
- **Live WYSIWYG Memory canvas.** `Memory & Storage` pairs a left folder-accordion file tree (`episodic / work / entities / playbooks / user / reference / routines` + root `MEMORY.md / USER.md / TAXONOMY.md`) with an open editorial TipTap 3 (`@tiptap/starter-kit`) Live WYSIWYG canvas (`Overview` + single `Edit`/`Done` pill), removing developer `B/I/</>/H2` formatting toolbars and `WYSIWYG | Markdown` mode toggles.
- **Zero-lag hover, rendering stability & Phase 2 Mobile deferral.** List/rail/toolbar hover is 100% pure CSS `:hover` (`0ms` enter / `90ms` leave; zero `onMouseMove` React state) with a `55ms` intent delay on the sidebar seam (split dividers and pane rails answer at `0ms` since 2026-12-24, [DESIGN.md](../DESIGN.md) §8.2). Live streaming enforces `RENDER-STABILITY-01/02` (stable markdown block keys across stream completion, no `opacity: 0` code-block replay, `min-h-[28px]` Thinking slot, 2-frame pin-to-end + `300ms` load-older guard on bot send). `apps/mobile` is intentionally untouched in Phase 1 and adopts the same tokens/IA in Phase 2 with `GOAT Dev iPhone` before/after simulator captures.
  **Superseded in part (2026-12-23):** the React Native app was removed (#7118, `0f120b43f23`); the phone apps are native,
  `apps/mobile-ios` and `apps/mobile-android`.
## 2026-12-07

- **Pen connections on this network are off until the person turns them on** (owner, 2026-12-07, lane R; plan
  [docs/design/pen-lan-off.md](design/pen-lan-off.md)). (1) Pen's direct LAN listener and LAN discovery stay off until the
  person turns on "Connections on this network" (Settings › Machines); Pen listens on loopback and reaches peers through
  its relays. (2) One mDNS implementation: Pen's; the host's own sweep is removed. (3) Windows is relay only: no listener
  beyond loopback and no mDNS, so Windows Defender Firewall never asks; outbound direct dials to other machines'
  listeners stay allowed; a relay-less Windows host with a phone paired directly loses that phone until it signs in.
  (4) Code join: works when the existing machine has the switch on, and the existing machine opens its listener while its
  person has the Add a machine dialog open (a renewable lease, 10 minutes without renewal); never on Windows, whose
  screen points to signing in on both machines; relay-based code join is a backlog item. (TS-3, 2026-12-09: the
  Add a machine dialog also keeps a code join rendezvous on the relays open on every platform, so a Windows machine
  takes a code join through a relay, and Windows tailnet mode runs behind `tailscale serve` to a loopback
  listener; docs/design/pen-lan-off.md "Stage TS-3".) (5) Migration, decided once on
  the first start after the update from Pen's `lanAdvice`: a machine with a usable relay (an uplink reached up this run,
  no deletion hold) gets the switch off and keeps working through the relay; a machine without one that something
  reaches directly (another member, a paired phone, a live invite) keeps it on (macOS/Linux) and Settings says why; a
  lone machine gets it off. Pen CONTRACT v1.12 (`direct.set`, `direct`, `lanAdvice`). Why: on 2026-12-07 every
  machine checked listened on `*:47021`, and DESKTOP-7ITA50E held 4 and 5 dismissed-prompt Block rule pairs for
  `goat2-pen.exe` and `goat2-host.exe`.
  (6) A Pen started outside GOAT's host (a service unit, a hand-run `up`) starts without the listener too; the host's
  switch opens it live, and `GOAT2_PEN_DIRECT=lan` keeps it for a Pen that runs without a host.

## 2026-12-09

- **Remote live access is allowed by default; a person opts out per surface** (owner, 2026-12-09; devlog
  [2026-12-09-live-access-opt-out-s1-s2-s10](https://github.com/goat-si/goat/blob/1ad71be510c6b7b8072777bd2a71d084daf40bd5/docs/design/devlog/2026-12-09-live-access-opt-out-s1-s2-s10.md)).
  `HostSettings.remoteLiveAccess` sets devices, desktop and browser to `off`, `view` or `control` each, default
  `control` for trusted full peers and paired phones. It is a person's setting: agents never change it (a person on
  another machine with settings trust may). The owner host enforces it on every remote live path and advertises
  `live_access/1` once it does; lowering a surface ends remote previews, takeovers and queued or in-flight input there
  at once. Lockscreen and secure-screen withholding, sensitive-app blocking, emergency stop and peer trust are unchanged.
  **Superseded in part (2026-12-29, 2026-12-31):** agents may change it, as the entries of those dates say.
- **Computer use stays on by default, servers included; only a person turns it on** (owner, 2026-12-09, #4146).
  Agents may turn `computerUseEnabled` off through the agent surface but never on (`setting_person_only_enable`), on
  this machine or another. OS grants, per-app admission, auditing, privacy and stop controls are unchanged. The owner
  cannot tell an agent's settings write relayed by another GOAT 2 host from a person's, so an older sending host is not
  held to this.
  **Superseded in part (2026-12-29, 2026-12-31):** agents may turn it on, as the entries of those dates say.

## 2026-12-17

- **Recessed Precision Phase 01–02 token canon supersedes the 2026-12-06 OLED deep-black & 96px merge-fade baseline** (owner, 2026-12-17; [DESIGN.md](../DESIGN.md), [Phase 01 devlog](https://github.com/goat-si/goat/blob/1ad71be510c6b7b8072777bd2a71d084daf40bd5/docs/design/devlog/2026-12-17-recessed-precision-phase01-canon-and-baseline.md), [Phase 02 devlog](https://github.com/goat-si/goat/blob/1ad71be510c6b7b8072777bd2a71d084daf40bd5/docs/design/devlog/2026-12-17-recessed-precision-phase02-tokens-and-palettes.md)).
  Desktop/Web standardizes on Recessed Precision neutral surfaces: Light Shell `#F1F2F4` -> Sidebar `#F6F6F8` -> Canvas `#FBFCFD` (Code Well `#F5F6F8`, Surface `#EFF1F5`, Composer `#FDFDFE`, 100% Opaque Overlay `#FFFFFF`, Ink `#15171B`/`#363E49`/`#555E6B`) and Dark Shell `#0B0B0D` -> Sidebar `#101013` -> Canvas `#16171A` (Recessed Code Well `#101114`, Surface `#24262C`, Composer `#2B2E35`, 100% Opaque Overlay `#363940`, Ink `#F1F2F5`/`#BCC2CF`/`#9BA3B3`), flush-dock `0px` margin with left-only `14px` seams and zero `96px` bottom merge-fade overlay, optical `0.5px` retina hairline tokens (`@media (resolution >= 1.5x)`), Korean sans fallbacks without bold-only `@font-face` hijacking, and zero `<feTurbulence>` paper grain. Web/desktop palettes live in `@goat2/client/theme-palettes` (the separate web copy was removed on 2026-12-27, once both were equal). `DEFAULT_INTERFACE_FONT_SIZE` stays `16` until Phases 16–17 clear sub-`12px` `rem`-scaled utilities under `INV-07`.

## 2026-12-24

- **Unread is the blue dot, needs you is the amber dot** (owner, 2026-12-24; [DESIGN.md](../DESIGN.md) §2.2 and §4.3,
  landed with #7249, 66126efff4). This replaces the "one blue dot" rule under 2026-11-28 **Color** above.
  `--signal-unread` marks unread work, `--signal-needs` marks what waits for a person, on desktop, web, iOS and Android.

## 2026-12-25

- **Needs sign-in is the amber dot** (owner, 2026-12-25; [DESIGN.md](../DESIGN.md) §1.2). A provider or an account that
  waits for a sign-in uses `--signal-needs`, the colour of "needs you", everywhere in the web app. It was red in the first
  run and blue in Providers. It stays a step to do and no failure (#4258). Needs repair stays red, and a sign-in or an
  install that is running stays blue. "Not installed" was not part of this decision.

## 2026-12-29

- **An agent may propose turning computer use on and changing remote live access; a person's signed approval applies it**
  (owner, 2026-12-29; devlog [2026-12-29-ucp-p1-human-approval-lease](https://github.com/goat-si/goat/blob/1ad71be510c6b7b8072777bd2a71d084daf40bd5/docs/design/devlog/2026-12-29-ucp-p1-human-approval-lease.md)).
  This amends both 2026-12-09 entries, which kept agents away from these settings. On an agent's proposal,
  `computerUseEnabled` turns on and `HostSettings.remoteLiveAccess` changes only under a `human_approval/1` approval of class
  R2 (turning computer use off stays open to agents): the
  target machine signs the offer, the person answers with one click in GOAT, and the target verifies both. A request whose
  origin is unknown counts as an agent's. `control.run` is that path. Everywhere else the refusals of 2026-12-09
  (`setting_person_only_enable` among them) stay in force.
  **Superseded in part (2026-12-31):** in full access `control.*` and `environment.settings_update` run directly; see below.
- **Biometric hardware key-store binding (`biometry_current_set`) is permanently retired** (owner, 2026-12-29).
  Face ID / Touch ID biometric key-store binding is NOT required for phone remote approvals (R2–R4). Explicit in-app
  confirmation on the unlocked paired device (`UvMethod::InAppConfirmation`) is sufficient user presence.
- **One click in GOAT approves a change to GOAT** (owner, 2026-12-29; devlog
  [2026-12-29-ucp-p1-live-approval-wireup](https://github.com/goat-si/goat/blob/1ad71be510c6b7b8072777bd2a71d084daf40bd5/docs/design/devlog/2026-12-29-ucp-p1-live-approval-wireup.md)). `in_app_confirmation`
  is the user presence of `human_approval/1`: a click in the app of the machine itself, or on a paired phone its owner
  trusts. Face ID, fingerprints and a system password are never asked for. Typed words, a messenger's buttons and other
  machines do not answer such a card.
  - A person may allow a change for one hour in the same run. That covers R1 with any value and R2 as exactly the change
    shown. It never covers R3, a change that widens access, `remoteLiveAccess` or `computerUseEnabled`.
  - R4 trust actions are in no plan and in no lease. The Vault fence is in no plan either: GOAT takes it only from the
    person's own device, which a click on a card does not prove.
- **Secrets for another machine travel sealed or not at all** (owner, 2026-12-29). Provider API keys and MCP environment
  secrets for a remote machine stay forbidden in plaintext (`remote_api_key_local_only`). They may cross Pen peers only in
  `secret_envelopes/2`, bound to the sink they are for and with Pen Lock on.
- **Aside's `shareActiveThreadMcp` is ON by default unless explicitly turned off** (owner, 2026-12-29).
  `shareActiveThreadMcp` is ON by default for Aside accounts (explicit `"false"`, or legacy `null`/empty patch from older
  clients, turns it off and persists `"false"`). While on, GOAT gives each running Aside turn its own `goatTurn` ID, and
  only local full-access MCP calls carrying a valid `goatTurn` for that running turn act as that thread (calls omitting
  `goatTurn` remain outside-client calls); turning it back on via `provider.update` runs directly in a person's
  full-access run and asks elsewhere (2026-12-31).
- **Agents and bots of the owner control GOAT directly in `full-access`, with three guardrails** (owner, 2026-12-31;
  devlog [2026-12-31-ctrl1-unified-owner-authority-gates-pen](design/devlog/2026-12-31-ctrl1-unified-owner-authority-gates-pen.md)).
  Replaces the 2026-12-29 decision that kept trust-root pairing, `machine.trust` and `machine.forget` behind a person's
  confirmation in every mode. A top-level User thread and a top-level conversation of an active local-owner bot have the
  same authority. Gated writes run directly in a `full-access` run a person stands behind and open one approval card in
  other modes and in scheduled or unattended runs. Three actions need a person in every mode: `vaultFenceEnabled`,
  `machine.decommission` and `identity_set`. `secret.fetch` still asks for a secret whose owner chose an ask rule, and refuses
  one that is never shared. With no rule or "use without asking" it runs directly, without the Vault fence. The `pen.*` pairing tools are on by default, use the same gate, and return
  a new invite once in the tool answer. Receipts, logs, errors and status never keep it. The rule for agents is in
  [AGENTS.md](../AGENTS.md#control-authority-and-approvals-owner-2026-12-31).
- **Face ID / Touch ID biometric prompts and `biometry_current_set` hardware binding are permanently retired**
  (owner, 2026-12-29; devlog [2026-12-29-ucp-r4-guided-pairing-popup](https://github.com/goat-si/goat/blob/1ad71be510c6b7b8072777bd2a71d084daf40bd5/docs/design/devlog/2026-12-29-ucp-r4-guided-pairing-popup.md)).
  For `human_approval/1` (including R4 single-use VM/device pairing popups), an explicit 1-click in-app confirmation by the
  human on desktop or a paired phone (`UvMethod::InAppConfirmation`, wire value `"in_app_confirmation"`, displaying exact
  target machine name, node/key fingerprint or 6-digit SAS code, and action summary) counts as valid user presence. No Face
  ID, Touch ID, or hardware biometry gate is required. `DeviceKey` (unattended signing without explicit human confirmation)
  still never proves user presence and stays strictly refused for R2/R3/R4.

## 2026-12-31

- **In full access agents change every GOAT setting and run every control action directly** (owner, 2026-12-31; devlog
  [2026-12-31-ucp-unlock-settings-and-actions](design/devlog/2026-12-31-ucp-unlock-settings-and-actions.md)). This covers
  `control.*` and `environment.settings_update`, for threads and for bots, and replaces what the entries of 2026-12-09 and
  2026-12-29 say about these two paths.
  - Three changes always ask a person with one click and take no lease: `vaultFenceEnabled`, `machine.decommission` and
    `identity_set`.
  - Outside full access everything above routine opens the approval card of `control.run`. Saving or replacing a secret
    never asks.
  - Agents read the value of every setting. The value of a saved secret stays private. Agents never change or delete a
    login, a card, a code generator or an item marked never share.
  - The run that makes an invite or a client token gets it once, in the answer of `control.run`. GOAT writes it to no
    receipt.
  - A secret for another machine still travels sealed or not at all, so a step that carries one takes no host.

## 2027-01-02

- **Docs follow the code where the two disagreed** (owner, 2027-01-02).
  - **Pen 2 limits:** `pen/protocol/CONTRACT.md` takes the values of the shipped node and relay, for example 512 active
    sessions per node and 1024 sockets per source on the relay.
  - **Single line breaks:** the thread view keeps them in every assistant answer. Answers in the bot chat and the worker
    panel (`apps/web/src/BotMarkdown.tsx`) keep them only in a "★ Insight" block, as GOAT 1 does. See
    docs/parity/answer-line-breaks.md.
  - **GOAT Apps:** installing an app turns on its access for the owner's agents and bots together, as one switch. Network
    and access from outside GOAT stay off until the person turns them on (`GoatAppPermissions::granted_at_install`).
