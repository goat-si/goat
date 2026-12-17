# Default execution machine and bot default work machine (#6216)

Status: built, plan audited and code reviewed (Astra 6.3, PASS), Draft PR. Base `origin/goat2` a59ce1f4d4.

## Goal

A person who sits at one machine but runs their work on another picks one **default execution machine**, and every
new thread, new bot and new terminal starts there from web, desktop and mobile. The default value `"last"` remembers
the machine the person last started new work on from that client. A bot can also carry its own **default work
machine**, which its prompt names so the bot starts its work threads there.

Class C4: new host setting (public settings contract, `SETTINGS_ACCESS`), new `BotProfile` field and
`update_bot` wire field, bot prompt change, multi-surface UI (web, desktop, mobile), 9 locales.

## Baseline evidence (read on a59ce1f4d4)

- `apps/web/src/newThreadDraft.ts:26,28,233`: last project and model persist; the draft starts with `machine: null`.
- `apps/web/src/newThreadMachines.ts`: `newThreadMachineRows` builds rows (this machine first) from the fleet feed
  with `available`/`state`; recent picks in `goat2:new-thread-recent-machines:v1`.
- `apps/web/src/bot-home/NewBot.tsx:89`: `create_bot` sends no `machine`; models come from this machine's
  providers. `CreateBot.machine` already exists (`client_frame_thread_edits_memory.rs`, gated by
  `host_status.remoteBots`, `packages/goat2-client/src/remoteCommandGates.ts`). `RemoteProvidersScope`
  (`apps/web/src/providers/RemoteProvidersScope.tsx`) already gives a subtree another machine's providers.
- `apps/web/src/terminals/terminalLocations.ts:34,63`: bot threads skipped; this machine's group sorts first.
- Mobile: `apps/mobile/src/features/threads/new-task-environment-options.ts` (new task machines),
  `apps/mobile/src/features/terminal/terminalLauncherMemory.ts` (in-memory last terminal machine),
  `MobileBotEditSheet`, `useMobileBotManage` (create_bot).
- Hub: `FleetSnapshot.home.nodeId` (`packages/contracts-rs/src/generated/FleetHome.ts`).
- Host settings template: `promptSuggestions` (#5496, devlog 2026-12-12-prompt-suggestions.md): `HostSettings`,
  `HostSettingsFile` normalize, `update_settings` frame, fixtures, `goat2-host-ports/src/control/settings.rs`
  (`AGENT_WRITABLE_KEYS` 21, parse, read), `goat2-host-ports/src/mcp/control_extended.rs` schema,
  `execute_8_9_14.rs` apply, CLI `goat2-host-cli/src/cli/client/settings.rs`, TS `packages/contracts/src/settings.ts`
  + `ServerSettingsPatch`, `SETTINGS_ACCESS`, `packages/goat2-client/src/settings.ts` defaults,
  `packages/client-runtime/src/goat2/notificationsMethods.ts` (mobile host settings read/write),
  web `generalSettingsHost.ts` + fake host.
- Bot brief: `crates/goat2-host-bot/src/bot/brief.rs` `identity_section` (compared on every message in
  `rotation_reason_at`, so a change rotates the session); `BotChange` in `goat2-host-core/src/bot/commands.rs`;
  MCP `bot.create`/`bot.update` in `goat2-host-mcp-dispatch/src/mcp/control_extended/bots.rs`.

## Decisions

1. **Setting shape.** `HostSettings.defaultExecutionMachine: string`, default `"last"`. Values: `"last"`,
   `"hub"`, or a machine node id (the `MachineRef.nodeId` pattern `^[A-Za-z0-9][A-Za-z0-9._-]*$`, 1..256).
   `update_settings` with any other value answers `invalid_request`; a settings file holding an invalid value
   reads as `"last"` (keep_valid style), so an older or hand-edited file never breaks the host. Reset = set
   `"last"`. Stored per host (the machine a client connects to), like every host setting; the Settings page's
   machine scope applies as for other host settings.
2. **Access.** `SETTINGS_ACCESS.defaultExecutionMachine = agent` (it moves no permission; every machine in the list
   is already linked), host `AGENT_WRITABLE_KEYS` 21 -> 22, MCP `environment.settings_update` schema, control CLI
   parse/read. Phone policy: a phone may write it on this machine (as `promptSuggestions`).
3. **"last" is per client.** Each client remembers the machine it last started new work on (new thread sent, bot
   created, terminal opened): web/desktop in localStorage `goat2:last-execution-machine:v1`, mobile in its
   persisted storage. Null or "this machine" = local.
4. **One pure resolver** in `@goat2/client` (`packages/goat2-client/src/defaultExecutionMachine.ts`, exported,
   no DOM/RN imports):
   `resolveDefaultExecutionMachine({ setting, lastUsedNodeId, localNodeId, hubNodeId, fleetKnown, machines })`
   where `machines` = `{ nodeId, name, available }[]`, returning one of
   - `{ kind: "local" }` (setting resolves to this machine: last unset, last is this machine, last offline/removed,
     hub is this machine, hub not set, pinned id is this machine),
   - `{ kind: "remote", nodeId, name, source }` (target machine is available),
   - `{ kind: "unavailable", nodeId, name | null, source: "hub" | "machine", reason: "offline" | "removed" }`,
   - `{ kind: "pending" }` (fleet not known yet; caller stays local without a notice and resolves again).
   `"last"` falls back silently (owner spec). `"hub"` and a pinned id that cannot take work return
   `unavailable`: the caller starts on this machine **and shows a notice naming the machine and why, with a way to
   pick another machine** (issue: never silently start elsewhere). Plus `parseDefaultExecutionMachine`,
   `DEFAULT_EXECUTION_MACHINE_LAST`, `normalizeLastExecutionMachine`, and `defaultExecutionMachineOptions` (the
   picker list: Last used, Hub (<name>), each fleet machine incl. this one, plus an "unknown machine" row when the
   saved id left the fleet so the person can see and clear it).
5. **Entry points.**
   - Web/desktop new thread: when a new draft opens and the person has not chosen a machine for it
     (sidebar +, palette, shortcut, Workspace new thread), `newThreadDraft` targets the resolved machine.
     Explicit targets (thread menu "new thread on machine", Fleet dispatch, Settings route) win. While pending, it
     re-resolves when the fleet arrives as long as the draft is untouched. Unavailable: notice in the composer
     beside Run on ("<machine> is offline, so this thread starts on this machine" + Choose machine). Sending
     records the machine as last used.
   - Web/desktop new bot: NewBot gains a "Runs on" row (only when `host_status.remoteBots` and the fleet lists
     another machine), preselected by the resolver; a remote pick wraps the model chip in `RemoteProvidersScope`
     and sends `create_bot` with `machine`. Unavailable default = notice + local. Creating records last used.
   - Web/desktop new terminal: `groupLocations` sorts the resolved default machine's group first (else this
     machine), marks it "Default"; when the default machine has no folder, a row says so and offers "New thread on
     <machine>"; unavailable default = notice. Opening records last used.
   - Mobile: new task draft initial environment from the resolver (paired env or fleet machine with that node id),
     NewTerminalSheet initial machine from the resolver (replacing only the in-memory last when the setting is not
     "last"), bot creation targets the resolved machine when `remoteBots` (else this machine with a notice when
     they differ). Same notices.
6. **Settings UI.** Web/desktop Settings > General, a "New work" row "Default machine" (select: Last used,
   Hub, machines; status text when the saved machine is offline/removed; Reset to Last used). Settings search
   entry. Mobile: the same row on the Settings screen where host machine settings live (fleet/machines route),
   via `client-runtime` host settings methods. 9 locales each (web json groups, mobile translations).
7. **Bot default work machine (Level 1).** `BotProfile.defaultWorkMachineId?: string` (Rust
   `Option<String>`, `skip_serializing_if = none`, node id pattern; older profiles without it read as None and
   serialize unchanged). `update_bot.defaultWorkMachineId`: absent = unchanged, `null` = clear, string = set
   (`present_nullable`); invalid id = `invalid_request`. `BotChange` applies it. MCP `bot.update` (and
   `bot.read`/list output via the profile) accept/show it; agent-surface docs updated. Web bot settings: a "Default
   work machine" card (select from fleet, Not set = global rules, offline status). Mobile `MobileBotEditSheet`
   row. `create_bot` does not take it (set after creation; keeps the 45 CreateBot literals unchanged).
8. **Prompt injection.** `identity_section` gains a `## Default work machine` paragraph when the bot has one:
   machine name (JSON string, from the host's fleet list; "unknown name" when the id is not listed) and node id;
   rule: start new work threads/tasks there (naming the exact MCP target fields, verified against the schema),
   unless the person names another machine; if it is offline or unreachable, tell the person and ask before
   starting elsewhere, never move work silently. Online state is not in the text (no rotation on flapping);
   changing the id or the machine's name rotates the session through the existing identity comparison. Main bot
   with defaults and no machine: prefix unchanged.

## Tests (fail first)

- Rust contracts: setting default "last", round trip, invalid file value reads "last", `update_settings` invalid
  value refused, fixtures; `BotProfile` without the field deserializes and re-serializes byte-identical; with it
  round-trips; `update_bot` absent/null/string.
- Host: settings apply + persist + control key lists (22) + MCP schema; bot update sets/clears; brief contains
  the machine name and id when set, unchanged when not; rotation on change.
- TS: `settingsAccess.test.ts` (classified), contracts settings decode default/patch, resolver unit tests
  (last unset/local/remote/offline/removed, hub local/remote/offline/unset, pinned local/remote/offline/removed,
  pending), web draft applies default + explicit wins + pending re-resolve + notice, NewBot sends machine,
  terminal grouping default first, Settings row saves/reset; mobile resolver wiring tests for new task, terminal,
  bot create, settings row, bot edit row; i18n parity.

## Gates

`cargo fmt --all --check`, `cargo clippy -D warnings` + `cargo test` on changed crates, bindings regenerated,
`pnpm -r typecheck`, web/mobile/client-runtime/goat2-client/contracts unit suites, `pnpm lint:oxlint`,
`pnpm check:i18n`, `pnpm check:parity`, `pnpm check:ratchets`, `node scripts/check-discipline.ts`,
`git diff --check`. Draft PR with web Before/After screenshots; iOS Release Hermes simulator QA by the coordinator.

## Delivery

Workers: Codex `gpt-6.3-astra`, reasoningEffort high, serviceTier default. Lead lands the Rust contract fields and
regenerated bindings first, then parallel slices: (R) Rust host + bot, (S) TS contracts + resolver + client-runtime,
(W) web/desktop, (M) mobile. Independent Astra review to 0 P0 / 0 P1, one push, Draft PR `Fixes #6216`.


## Audit round 1 (Astra 6.3 high/default): FAIL, 4 P0 / 6 P1. Amendments (these override the sections above)

A1 (P0-3, misrouting). Automatic routing never starts work on a machine the person did not mean:
- The resolver gains `settingsKnown`; while host settings or the fleet are unknown and the result could be remote
  (`hub`, a pinned id, or `last` with a remote last machine) it returns `pending`.
- `pending` and `unavailable` (hub/pinned) **block** Send (new thread), Create (new bot) and Open (new terminal):
  the control shows why ("Waiting for machines…" / "<machine> is offline" / "<machine> was removed") with two
  actions, **Use this machine** (an explicit local choice for this draft) and **Choose machine** (opens the picker).
  Enter in the terminal launcher does not open an item on a blocked default; mobile terminal no longer auto-picks
  another online machine for a hub/pinned default.
- `last` keeps the silent safe fallback to this machine when the last machine is offline or gone (owner spec).
- Web `generalSettingsHost` loading defaults are not treated as "last": unknown settings = pending.

A2 (P1-7, explicit draft intent). `newThreadDraft` gets a per-draft intent and generation:
`openNewThreadDraft({ intent: "default" })` (sidebar ThreadMode.tsx:557,599, palette useHandleNewThread.ts:34-42,
shortcut v1ShortcutsDispatch.ts:257-260, desktop tray trayMenuFeed.ts:300-301, Workspace.tsx:683) vs
`{ intent: "explicit", machine }` (threadMenu.ts:535-554, FleetMode.tsx:339, dispatchToMachine.ts:82-88,
SettingsRouteContent.tsx:450-451). Any person pick in Run on, including picking this machine, marks the draft
explicit. Only a default-intent draft re-resolves when settings/fleet arrive. Last used is recorded only after a
successful start (ThreadColumn.tsx:532-570 incl. Cmd+J), bot create, or terminal open.

A3 (P0-2, web NewBot). The whole NewBot form (provider entries, saved default, startableSelection, ModelChip,
submit) runs inside the selected machine's provider scope (`RemoteProvidersScope`) when remote; switching machine
resets an incompatible model pick; a client with zero local providers can create a bot on a remote machine.
Settings > Bots & Channels' explicit scope (remoteBotsClient.ts) stays as is: when the page is scoped, NewBot uses
that machine and shows no Runs on row. After a remote create, navigation opens that machine's bot (machine-aware
`onCreated`, Workspace.tsx:827).

A4 (P0-1, mobile bots). Phone policy deliberately refuses remote `create_bot`/`update_bot` (phone_policy.rs:165-176,
527-535); this change keeps that boundary. Mobile New bot creates on the resolved default when it is a machine the
phone is **directly paired** with (its own environment connection, no `machine` field); when the default is a
fleet-only machine the sheet says "Bots on <machine> are created from a computer, or pair this phone with it" and
offers Use this machine. Mobile bot edit sets `defaultWorkMachineId` only on bots of directly paired machines (same
boundary). The worker verifies the create response path (execute_6_7.rs:112-116 returns ids; botMethods.ts:1058-1064
expects `value.bot`) and fixes the client reader if the mobile create path really hits it, with a test.

A5 (P0-4, approval binding). `defaultWorkMachineId` joins `bot.update` empty-patch detection and the approval digest
(goat2-host-ports/src/mcp/control_extended.rs:96-124,258-302) with distinct absent / clear / set encodings and the
legacy digest unchanged when absent; approval text (goat2-host-control-runtime/src/control/gate.rs:86-141),
prevalidation (goat2-host-mcp/src/mcp/control_extended.rs:159-201) and the closed catalog schema
(goat2-host-mcp-catalog/src/catalog/control_extended.json) updated. Test: an approval for one machine id is not
reused for another or for clear.

A6 (P1-5, mixed versions and replication).
- New hosts advertise `host_status.executionMachineDefaults: true`. Clients show the global setting row and the bot
  default-machine card only when the host they write to advertises it; for a remote-forwarded bot update the client
  checks the returned profile and says "<machine> needs an update" when the field did not stick.
- Pool replication: older receivers must not fail. The worker checks pool_replica.rs:74-85 (`deny_unknown_fields`)
  and carries the field only where the receiver accepts it (embedded BotProfile without deny, or capability-gated);
  pool_sync.rs:420-427, standin.rs:80-105 copy it; failback keeps the Hub's value. registry.rs:482-501 initializes
  None; execute_6_7.rs:211-241 and bot/commands.rs:451-486 wire update_bot.
- Phone roster projection (phone_roster.rs:40-61,179-201) carries the field read-only; TS v1 schema
  packages/contracts/src/botProfile.ts, channelGateway.ts:443-453 and client-runtime botMethods.ts:550-590,1096-1144
  carry it.

A7 (P1-6, mobile Hub and environment mapping). The mobile fleet feed keeps Home identity
(`home.nodeId`, fallback `controlPlane.homeNodeId` as hubPolicy.ts:110-125): fleetInterest.ts and
client-runtime fleetFeed.ts stop discarding it. Settings and the persisted last machine are scoped by the connected
(primary) host. Node ids map to paired environments or fleet machines (new-task-fleet-machines.ts:53-83). Restored
and queued drafts keep their machine (new-task-flow-provider.tsx:159-178). Entry points covered: BotsTabNewBotSheet,
MobileBotRosterPanel, MobileBotTemplateSheet (templates use the target machine's model), MobileBotEditSheet,
NewTerminalSheet (remember after a successful open), new task.

A8 (P1-8, prompt). The machine guidance is its own `## Default work machine` section in the **bot session brief
only** (not restricted/worker prefixes, which reuse identity_section). `SessionRecord.defaultWorkMachineId` records
the id the session was briefed with; only an id change rotates (a rename or a transient missing name does not).
The name is display data: JSON-string encoded, control characters stripped, labelled as the name the machine
reports; routing uses the validated node id. Exact tool fields in the text: `thread.start` `machine:
{nodeId, name}`, `task.create` `target.host: "<nodeId>"`, `thread.launch` `host` (with a folder, project or
`scratch: true`). Unset bot = existing behavior (no section); the client-side `last` cannot apply to a bot.

A9 (P1-9 + P2, inventory and access). Access changes to **person**: "It decides where the person's new work
runs; a person chooses it." (`SETTINGS_ACCESS`, host `PERSON_ONLY_KEYS` 34 -> 35, total 55 -> 56,
`AGENT_WRITABLE_KEYS` stays 21). All count sites: control/settings.rs:134,195,263, mcp/control_extended.rs:442,
goat2-host-cli/src/cli/tests.rs:2442,2454, goat2-host-mcp-dispatch/src/control/tests.rs:1990,2065,
goat2-host/tests/mcp_control_extended.rs:51,654-655,695-696; human + agent string parsing, validation, patch
builders and readback (control/settings.rs:1014,1244,1377,1440,1736,2061,2149). packages/goat2-client/src/appState/
notifications.ts read/patch/result types. Regenerate HostSettings, ClientFrame, BotProfile TS and ClientFrame,
HostFrame, HostSettingsFile, BotProfile schemas; all five settings fixtures. Phone may write the key on this
machine (person setting from the person's phone, as `promptSuggestions`).

A10 (P1-10, tests and gates). Added fail-first tests: phone refusal of remote bot create stays; older host ignoring
the field -> readback message; mixed-version replica decode; hostile machine label in the brief; approval
binding; NewBot provider switch and zero local providers; blocked Send/Create/Open/Enter on pending and unavailable;
explicit local pick wins; last recorded only after success; mobile terminal offline / no folder / no terminal
access cases. Gates add the three seam suites and exact-head `ci:rust-test`, `ci:rust-full`, `ci:web`,
`ci:mobile` (labels are the coordinator's, per the brief; this lane opens the Draft PR without labels) and
`cargo clippy ... -- -D warnings`. Paired Release Hermes simulator evidence: coordinator's local queue (brief).


## Audit round 2: 4 P0 resolved, 5 P1 open. Amendments A11-A15 (override earlier text)

A11 (P1-5, per-destination support). A host reports the key only if it stores it: `HostSettings` always serializes
`defaultExecutionMachine`, so a settings frame from an older host lacks it. The Settings row for a machine (this one
or a remotely scoped one) shows only when **that machine's** settings frame carries the key, otherwise "Update <machine>
to choose a default machine". The key is never part of an All-environments fan-out (single-machine scope only). After a
write the row trusts only the destination's next settings frame (readback), never the relay's acknowledgement.
Bot updates forwarded to another machine use the same readback rule (A6). Test: upgraded relay + older destination.

A12 (P1-6, Hub on the compact fleet feed). The compact fleet subscription (host_frame_status.rs:54-85 summary and
delta, producer crates/goat2-host-ws/src/ws/feeds_fleet.rs:171-205) gains an optional `homeNodeId`: the summary carries
it when Home is set; the delta carries `homeNodeId: string` when it changed and `homeNodeId: null` when Home was
cleared (absent = unchanged); a Home-only change is published even when membership did not change. Reducers
client-runtime fleetFeed.ts:29-59 and goat2-client appState/fleetInterest.ts:114-118 keep it (full snapshots take
`home.nodeId`, fallback `controlPlane.homeNodeId`). Older clients ignore the field; contracts tests cover set,
change, clear, unchanged.

A13 (P1-7, intent survives navigation). The draft owns the machine decision; navigation is target-neutral:
`openNewThread()` (Workspace.tsx:683) only shows the draft and never changes its machine. Callers set the draft
first and atomically: default entry points call `beginNewThreadDraft({ intent: "default" })`; explicit ones
(dispatchToMachine.ts:81-88, threadMenu.ts:535-554, FleetMode.tsx:339, SettingsRouteContent.tsx:450-451 and the
palette's remote project alias, useHandleNewThread.ts:33-38) call `beginNewThreadDraft({ intent: "explicit",
machine })`. The palette port (palettePort.ts:38, V1CommandPalette.tsx:37) passes the intent through. Tests: each of
the three explicit paths against a conflicting default keeps its machine.

A14 (P1-9, counts). Person-only 34 -> 35 assertions also at goat2-host-cli/src/cli/tests.rs:2461,
goat2-host-mcp-dispatch/src/control/tests.rs:2068, goat2-host/tests/mcp_control_extended.rs:75,656; the agent write
path keeps refusing the key (control/settings.rs:1088,1378-1384) with a test.

A15 (P1-10, one shared last on mobile). Mobile keeps one persisted last machine per connected (primary) host, written
after a successful new task start, bot create or terminal open, and read by all three. NewTerminalSheet's initial
machine is the resolver's result for every setting (the session-only `lastTerminalMachineId` is no longer a selection
rule; per-machine folder memory stays); mobileTerminalSheet.ts:169-177 no longer picks an unrelated online machine
for a hub/pinned default (blocked with Use this machine / Choose machine, A1); with `last` and an offline last machine
it opens on this machine. Tests: thread -> terminal, bot -> terminal, app restart, offline last -> this machine.

## Build and verification (2026-12-18)

Commits on the lane branch: e4f68debeb (contracts + bindings), d2cdf0391f (shared resolver in `@goat2/client`),
b42aa9c81e (implementation: Rust host + bot, shared TS, web/desktop, mobile), c236090a14 (review round 1 fixes),
1bd8a74c58 (review round 2 fix). Workers: Codex `gpt-6.3-astra`, reasoningEffort high, serviceTier default.

Plan audit (Astra 6.3): FAIL (4 P0 / 6 P1) -> FAIL (5 P1) -> PASS after amendments A1-A15.
Code review (Astra 6.3): round 1 FAIL 4 P0 / 6 P1 (stale fleet/settings replay, unreadable settings read as
"last", stale mobile quick-create default, explicit mobile terminal pick reverting; Android settings row,
blocked terminal folders, NewBot destination default and Media Studio restore, late remote navigation, mobile
persistence test); round 2 FAIL 0 P0 / 1 P1 (candidate Pen socket taking over the session record); round 3 PASS
0 P0 / 0 P1 at 1bd8a74c58.

Notes:
- The settings frame always carries `defaultExecutionMachine` so a client can tell an older host (A11); the wire
  budget for `config-cold-open` and `config-warm-304` rose 3,200 -> 3,296 decoded bytes (Wire-Budget-Raise in
  b42aa9c81e).
- Pool replication sends `defaultWorkMachineId` only to peers advertising `pool.replica.work-machine/1`
  (`PeerRpcBody::pool_replica_push`); older receivers keep decoding the closed profile.
- Web fleet/settings freshness lives in `SessionHostClient` (client-runtime) so the web host client ratchet holds.
- Mobile shows the Default machine row under Settings > Machines on iOS and Android.

Verified on 1bd8a74c58 (fresh runs by the lead): `cargo fmt --all --check`, `cargo check --workspace
--all-targets`, `cargo clippy` on the 13 changed crates + goat2-host `--all-targets -- -D warnings`,
`cargo test --no-fail-fast` on the 12 changed library crates (4,228 passed, 2 failed, see below) and 10 goat2-host
integration targets (197 passed), `pnpm -r typecheck`, `pnpm lint:oxlint`, `pnpm check:ratchets`,
`pnpm check:i18n`, `pnpm check:parity`, `node scripts/check-discipline.ts a59ce1f4d4 HEAD` (0 findings),
`git diff --check`, and the unit suites of packages/contracts, shared, goat2-client, client-runtime, apps/web and
apps/mobile.

Failures not caused by this change:
- goat2-host-bot `issue_6215::local_only_routines_never_block_the_bots_other_timers_or_copies` fails identically
  at pool_6215_tests.rs:176 on base a59ce1f4d4 (run in the review worktree).
- goat2-host-mcp-dispatch `thread_groups::tests::force_stop_answers_when_the_engine_never_stops` failed once under
  parallel load and passed 5/5 alone; this change does not touch thread_groups.

NOT RUN: the iOS Release Hermes simulator QA (coordinator's local queue, per brief); CI opt-in jobs (labels are the
coordinator's, per brief); full browser e2e and packaged desktop; live multi-machine run against real hosts.
