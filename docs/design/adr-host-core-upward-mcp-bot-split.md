# ADR: move the MCP host halves and the bot services up out of `goat2-host-core`

- **Status:** accepted; both crates landed 2026-12-11 (`goat2-host-mcp-dispatch` #5179, `goat2-host-bot` #5241). Some bot
  modules listed here stayed in host-core; [41_host_crates.md](../structure/41_host_crates.md) has the current split.
  The text below is the 2026-12-10 proposal.
- **Date:** 2026-12-10
- **Base:** `origin/goat2` `e5d3e47385a`. Every count and `path:line` below refers to that commit. Paths are relative to
  `crates/goat2-host-core/src/` unless they start with `crates/`, `docs/` or `scripts/`.
- **Builds on:** [PART_HOT_W4.md](../lanes/PART_HOT_W4.md) §4.4, which left "bot or mcp out of host-core behind ports" as
  "design first". This ADR is that design.
- **Companion files:** the full compiler output behind every table is in
  [adr-host-core-upward-mcp-bot-split-audit.md](adr-host-core-upward-mcp-bot-split-audit.md), produced by
  [adr-host-core-upward-probe.py](adr-host-core-upward-probe.py).

## 1. Decision

Two new crates sit above `goat2-host-core` and below the `goat2-host` facade. Host-core calls up into them only
through traits that host-core itself defines, and the facade installs the implementations when it opens the host.

| Crate | Layer | Holds | Production lines that leave host-core |
|---|---|---|---|
| `goat2-host-bot` (new) | 6 | 22 bot service modules plus the `bot/mod.rs` hooks and `BotState` | about 15.4k |
| `goat2-host-mcp-dispatch` (new) | 7 | 10 MCP host-half modules plus `core/mcp_ops*` and the `McpHost` implementation | 26,340 |
| `goat2-host` (facade) | 6 → 8 | unchanged; it also wires the two new crates | 0 |
| `goat2-parity` | 7 → 9 | unchanged | 0 |

What stays in host-core, and why:

- **`mcp/remote_dispatch` and its attachments** (20,614 lines): the peer and remote engine. UI commands, control,
  worktree restore and the actor call it directly: 46 distinct items at 74 sites in 19 files of code that stays. Moving
  it would need a port of about 40 methods, which is exactly the oversized trait this ADR rules out.
- **The bot policy kernel** (3,685 lines: `capabilities`, `registry`, `routing`, `escalation`, `asks`, `models`,
  `model_policy`, `untrusted`): the actor asks these synchronously on every turn
  (`capabilities::effective_thread_capabilities` at 34 sites, `registry::bot_of_thread` at 21, `routing::exceeds` at 31).
- **23 shared `Host` helpers filed under `core/mcp_ops`** (1,678 lines): plan-mode checks, fences, `park_caller` and
  the peer-side executors that `remote_dispatch`, the actor, `grants` and `control` call.

**Result for `host-core-src-lines`: 152,045 → about 110.7k (−27%).** The ~85k target is not reachable by moving
`mcp/` and `bot/`: removing both folders whole, with every caller left broken, would leave 98,383 lines. Getting
from 110.7k to 98.4k would mean moving `remote_dispatch` and the bot kernel, which needs the large ports this design
refuses (§5.2, §6.2). Anything below 98.4k has to come from other modules (`control` 7,149 lines, `worktree` glue
5,415, `thread_actions` 4,274) and is out of scope here.

## 2. How this was measured

Three methods were used, and every number comes from one of them:

1. **Lines** use the ratchet's own rule (`measurePartHotW4` in `scripts/lib/ratchet-part-hot-w4.ts`: production files
   only, test files and `cfg(test)` items excluded). Today that gives 152,045 lines in 343 files (ceiling 152,090,
   `scripts/ratchets.json:132`).
2. **Lexical paths:** `python3 docs/design/adr-host-core-upward-probe.py paths` masks comments, strings and
   `cfg(test)` items, expands `use crate::{..}` groups and resolves `super::` paths, giving 5,101 `crate::` paths in
   production files.
3. **Compiler probes:** the same script narrows Rust visibility in a scratch edit of `crates/goat2-host-core/src`,
   runs `cargo check -p goat2-host-core --lib --message-format json` and reads rustc's privacy errors back as edges.
   It refuses to start on a dirty tree or while another probe holds its lock, and it writes back the original of
   every file it rewrote, also on SIGINT, SIGTERM and SIGHUP. A file changed by someone else during the run is left
   alone and reported. It exits 2 when `cargo check` fails for any reason other than privacy, so a broken build never
   reads as zero edges.
   - `backrefs SET` turns every visibility in SET (`pub`, `pub(crate)`, `pub(super)`, `pub(in ..)`) into
     `pub(in crate::<member>)`. Each E0603 (private item), E0624 (private method) or E0616 (private field) outside SET
     is then one line that reaches into SET.
   - `needs SET` narrows every visibility outside SET that is wider than its file's two-segment module
     (`pub(crate)`, `pub(super)` at depth one or two, `pub(in crate[::x])`). Each error inside SET is then something
     SET would need made `pub` once it lives in another crate. It also counts reads of `struct Inner`'s 61 field
     names lexically, because a child module of `core` can see `Inner`'s private fields and rustc cannot flag those
     reads.
   - Both commands run two passes, all items and then only indented ones (impl items, struct fields), because rustc
     can stop checking method and field privacy once a path error is reported. The result is the union.

The probes cover the library target only. Tests are counted separately (§8). Macro-generated paths are covered,
because rustc expands macros before it checks privacy.

## 3. Why upward extraction has no cycle

- Only the facade depends on host-core (`crates/goat2-host/Cargo.toml:94`, and `:169` with `test-support`). So a crate
  that depends on host-core and is used only by the facade cannot close a cycle. `cargo` rejects cycles, and
  `scripts/check-layers.py` rejects any dependency on a higher layer, so host-core at layer 5 can never name a layer-6
  or layer-7 crate.
- Extending `goat2-host-mcp` (the MCP router) would create a cycle. Host-core is layer 5 and already lists it as a
  same-layer dependency (`crates/goat2-host-core/Cargo.toml:15-16`, `:58`), and uses it at `core/host_mcp.rs:30`,
  `core/host_open.rs:162`, `core/mod.rs:27`, `core/mod.rs:84`, `core/mcp_oauth_scope.rs:11`,
  `core/mcp_ops/thread_search.rs:4` and `core/facade_access.rs:81`. Code that names `Host` cannot go into that crate.
- The router already reaches the host only through `Arc<dyn McpHost>` (`crates/goat2-host-mcp/src/mcp/mod.rs:228`).
  The facade builds that object at `crates/goat2-host/src/server.rs:713-714` (`Arc::new(host.clone())`), so swapping
  in a different implementing type is a one-line change in the facade.
- The orphan rules decide the shape of the MCP move. `impl McpHost for Host` (`core/mcp_ops.rs:327-2186`; the trait has
  170 methods, `crates/goat2-host-ports/src/api.rs:959-2294`) cannot live in a third crate (E0117), and the 22
  `impl Host` blocks in `core/mcp_ops*` cannot either (E0116). The new crate therefore defines
  `pub struct McpSurface(Host)`, which implements `McpHost` and carries those methods. No method is added to `McpHost`.
- The hook traits live in host-core, not in `goat2-host-ports`. Their signatures take `&Host` and host-core types,
  and ports is layer 4, below host-core. PART_HOT_W4.md §4.5 states the same rule: a trait goes in ports only when its
  signature names no host-core type. The consumer owns the interface, as `ProvidersHost` does today
  (`core/providers_host.rs:14`).

```mermaid
flowchart BT
  ports["L4 goat2-host-ports"]
  core["L5 goat2-host-core<br/>Host, Inner, actor, commands,<br/>remote_dispatch, bot kernel,<br/>hook traits"]
  router["L5 goat2-host-mcp (router)"]
  bot["L6 goat2-host-bot<br/>implements BotTurnHooks,<br/>BotGuardHooks, BotServices"]
  disp["L7 goat2-host-mcp-dispatch<br/>McpSurface(Host): McpHost,<br/>implements PeerToolSurface"]
  facade["L8 goat2-host (facade)"]
  parity["L9 goat2-parity"]
  core --> ports
  router --> ports
  core --> router
  bot --> core
  disp --> bot
  disp --> core
  disp --> router
  facade --> disp
  facade --> bot
  facade --> core
  parity --> facade
```

## 4. Sizes

| Measure | Files (.rs) | Raw lines (all .rs) | Production lines (ratchet rule) |
|---|---|---|---|
| `goat2-host-core/src` | 343 production | 269,581 | **152,045** |
| `mcp/` + `mcp.rs` | 86 in `mcp/` (68 production) | 53,167 | 34,404 |
| `bot/` | 50 (34 production) | 39,375 | 19,258 |
| host-core minus both folders | | | 98,383 |

| Move set | Production lines | Destination |
|---|---|---|
| `mcp/{artifacts, control_extended, device_dispatch, docs, environment, extra_dispatch (+pr_search), host_status, part5_ops, schedule, ssh_connect}` | 13,740 (24 files) | `goat2-host-mcp-dispatch` |
| `core/mcp_ops.rs` + `core/mcp_ops/` | 14,278 (25 files) | `goat2-host-mcp-dispatch` |
| minus shared helpers that stay (§5.3) | −1,678 | stay in core |
| **MCP cluster total** | **26,340** | |
| `mcp/remote_dispatch` family (with `artifact_transfer*`, `completion_gate`, `remote_dispatch_artifacts`) | 18,819 | stays |
| `mcp/agent_attachments`, `mcp/remote_attachments` | 1,795 | stays (`remote_dispatch` calls them at 40 sites) |
| `bot/` minus kernel | 15,573 | `goat2-host-bot` |
| minus small items moved into the kernel or ports (§6.5) | about −170 | stay or go down |
| **Bot total** | **about 15.4k** | |
| bot kernel | 3,685 | stays |
| hook traits, accessors, `McpSurface` install (added to core) | about +350 | core |

Arithmetic: 152,045 − 26,340 − about 15,400 + about 350 ≈ **110.7k**. The two exact rows are file-level
measurements. The estimated rows are function-level relocations and new code, and the S2 and S4 PRs report the
measured number.

## 5. MCP coupling audit

### 5.1 The whole folder

`backrefs mcp`: **231 lines in 45 files** outside `mcp/` name an item inside it, plus 43 lines that name only
`mcp.rs`'s re-exports of `goat2-host-ports` or `goat2-host-mcp-catalog` (fixed by importing from the lower crate).
By calling module: `core` 192, `bot` 19, `control` 8, `worktree` 6, `opencodex_child_sync` 4, `artifacts` 2. By
target: `mcp::remote_dispatch` 127, `mcp::schedule` 33, `mcp::agent_attachments` 19, `mcp::keys` 17, the rest under 5
each, plus 18 method calls (mostly on `RemoteDispatchService`) and 5 field reads of `RemoteDecisions`. Every line is listed in the audit file (A1).

### 5.2 Why `remote_dispatch` stays

Outside the move sets, code that stays in core uses 46 distinct `remote_dispatch` items at 74 sites in 19 files. These
include the `RemoteDispatchService` held in `Inner` (`core/host_mesh.rs:37`, built at `:70`), the `WsHost` commands
that forward to a peer (`core/commands.rs:2235-2850`, `core/commands/routing.rs:162-752`), machine drain and remote
settings (`control/machine.rs:785`, `control/remote_settings.rs:244`), worktree restore
(`worktree/restore/fresh.rs:140`, `worktree/restore/in_place.rs:77`), fleet RPCs (`opencodex_child_sync.rs:68`,
`:151`, `:191`), and the bot's remote decisions and cancels (`bot/decisions.rs:639-798`, `bot/tools.rs:142-279`,
`bot/pool_sync.rs:631`). A port for this would be about 40 methods. `agent_attachments` and `remote_attachments` stay
with it: the first cluster probe showed `remote_dispatch` calling them at 40 lines (for example
`mcp/remote_dispatch/thread_launch.rs:172`, `mcp/remote_dispatch/peer_dispatch.rs:375`).

### 5.3 The cluster that moves, and every edge back into it

`backrefs <MCP cluster>`: **52 lines in 29 files**, plus 13 lines that name only re-exports. Each one is classified:

| Class | Lines | What it is | Resolution |
|---|---|---|---|
| (c) genuine back-reference | 2 | `mcp/remote_dispatch/remote_surface.rs:151` → `part5_ops::handle_host`, `:169` → `extra_dispatch::handle_host`: a peer runs one of this host's tools | `PeerToolSurface` trait in core, 1 method (§5.5) |
| UI command filed under `mcp/` | 2 | `core/commands/execute_8_9_14.rs:138` → `part5_ops::box_person_worktree_handoff` (`mcp/part5_ops.rs:881`, 6 lines); `core/commands/routing.rs:80` → `artifacts::ui_command` (`mcp/artifacts.rs:486`, 209 lines) | move both functions into `core/commands/` |
| shared `Host` helpers filed under `core/mcp_ops` | 47 | 22 methods and one function, listed below | keep in core: `core/mcp_ops/access.rs` moves whole to `core/tool_access.rs`; the others move to a new `core/peer_exec.rs` |
| `core::mcp_ops::thread_send_refusal` | 1 | `mcp/remote_dispatch/peer_send.rs:547` | moves with the helpers |
| re-export only | 13 | `mcp::schedule` validators (`core/commands/execute_11_13.rs:22`, `:61`), `core::mcp_ops::outside_client_for_caller` and `task_with_role_prefix`, `extra_dispatch::queue_effect` | import from `goat2-host-ports` |

The shared helpers are defined in `core/mcp_ops*` and called from code that stays: `is_thread_in_plan_mode`
(`core/mcp_ops/access.rs:8`, 18 callers in `actor`, `commands`, `control/gate.rs`, `grants.rs`,
`scheduled_tasks/gate.rs`, `cua/desk/approval.rs` and `remote_dispatch`), `supplied_card_in_plan_mode` (`:19`, 4),
`fence` (`:41`, 3), `park_caller` (`:124`, 2), `whole_log` (`:134`), `input_with_key` (`:157`, 2),
`is_owned_child_or_launch` (`:305`), `readable_local_thread` (`:344`); `peer_schedule_read` and
`peer_schedule_write` (`core/mcp_ops/schedules.rs:612`, `:665`), `watch_remote_for_external_mailbox`
(`core/mcp_ops/inbox_watch.rs:432`), `thread_list_peer_authorized` (`core/mcp_ops/thread_list.rs:8`, 291 lines),
`add_baseline` and `reply_wait_on` (`core/mcp_ops/waits.rs:156`, `:287`), `run_wait_on`
(`core/mcp_ops/thread_read_wait.rs:222`), `host_diagnostics_options` and `host_diagnostics_value`
(`core/mcp_ops/attachments_requests.rs:522`, `:567`), `install_screen_surface_policy` (`core/mcp_ops/screen_run.rs:33`),
`apply_thread_resend`, `drop_resends_on_archive` and `apply_outside_client_organize` (`core/mcp_ops/organize.rs:186`,
`:261`, `:325`), and `thread_send_refusal` (`core/mcp_ops.rs:224`). Spans: `access.rs` 356 lines plus 1,322 lines of
functions (the two UI-command functions included), 1,678 in all. This is a lower bound: S2's compiler run shows
whether any private helper has to come along.

### 5.4 What the cluster needs from the code that stays

`needs <MCP cluster>` sorts every reference from the cluster to code outside it:

- **(a) already public:** 473 distinct paths at 819 sites name items that are already `pub` through `pub` modules
  (lexical paths from the cluster minus the paths the probe reported). These only change prefix, from `crate::` to
  `goat2_host_core::`.
- **(b) crate-private today, made `pub` in S2:** 144 items and modules at 204 lines (`core` 33, `bot` 31, `control` 29,
  `mcp` (`agent_attachments`, `remote_dispatch`) 13, `worktree` 6, `scheduled_tasks` 1, `thread_actions` 1, two
  relative `super::` items; 28 of the 144 are `pub(crate) use` re-exports of lower crates, imported directly instead),
  plus 73 methods at 280 call sites (`runtime_of` 30, `is_shutting_down` 23, `scheduled_tasks` 17,
  `external_mailboxes` 16, ...).
- **`Inner` fields:** 16 fields read at 268 sites (`store` 81, `mcp` 33, `opts` 27, `bot` 20, `screen` 20, `forge` 17,
  `providers` 15, `secrets` 15, `settings` 14, `mesh` 10, `files` 9, five more under 3). `host-core-inner-pub-fields`
  is 0 (`scripts/ratchets.json:124`), so these become `pub fn` accessors on `Host` next to the existing ones in
  `core/facade_access.rs` (for example `scheduler()` at `:56`). There is one accessor per field, and most fields are
  already domain sub-structs (`mcp`, `bot`, `screen`, `forge`, `secrets`, `mesh`, `files`). No field becomes `pub`.

None of the (b) items is a back-reference. They are downward edges whose visibility widens. The full lists are in the
audit file (A5).

### 5.5 The crate and its one trait

`goat2-host-mcp-dispatch`, layer 7, depends on `goat2-host-bot` (6), `goat2-host-core` (5), `goat2-host-mcp` (5) and
lower crates. It holds the 10 modules of §4 under `src/mcp/`, `core/mcp_ops*` under `src/mcp_ops/`, and
`McpSurface(Host)` with the `McpHost` implementation. Ports and ratchets need no change, because the trait is not
modified.

```rust
// crates/goat2-host-core/src/core/peer_tools.rs (new). Installed through HostOptions by the facade.
pub trait PeerToolSurface: Send + Sync + 'static {
    /// A peer calls one of this host's tools. Today: part5_ops::handle_host and extra_dispatch::handle_host
    /// (same signature, mcp/part5_ops.rs:383, mcp/extra_dispatch.rs:124).
    fn handle<'a>(&'a self, host: &'a Host, caller: &'a Caller, path: &'a str, args: Value)
        -> BoxFuture<'a, Option<SurfaceResult>>;
}
```

The slot lives in the existing `Inner.mcp` sub-struct (no new top-level field, so `host-core-inner-fields` stays at 61).
When the slot is empty, `remote_surface.rs` returns an explicit refusal. Production never leaves it empty, because
`server::start*` sets it before `Host::open` returns (§6.4).

## 6. Bot coupling audit

### 6.1 The whole folder

`backrefs bot`: **404 lines in 82 files** outside `bot/`: `core` 337, `mcp` 57, `scheduled_tasks` 6, `push` 2,
`channels` 1, `cua` 1. By target: `capabilities` 58, `registry` 41, `routing` 37, `escalation` 25 (plus 9 on
`escalation::Pending` fields), `pool_brain` 21, `decisions` 20, `attention` 18, `guards` 15, `asks` 13, `commands` 13,
`watchdog` 10, `model_policy` 10, `models` 9, `waits` 7, `alerts` 6, `proposals` 5, `work_ledger` 5, and the
`bot/mod.rs` hooks. Every line is in the audit file (A2).

### 6.2 Why the policy kernel stays

The actor consults `capabilities`, `registry`, `routing` and `escalation` on every turn, at 161 of the 404 lines. A
trait for them would be a query port of more than 40 methods. The bot's own module graph also forbids moving
"everything the actor touches": taking the closure of bot's internal references from those seeds pulls in all 30
modules (`registry → pool`, `routing → decisions` 8, `work_ledger ↔ watchdog` 17 + 4). The cut keeps the 8 kernel
modules (3,685 lines) in host-core and breaks the kernel's only references into the moving set (11 lines in three
files) by moving small items down (§6.5):

- `bot/routing.rs:139-444` and `bot/asks.rs:137` → `decisions::{item_id, human_required, parse_id}`
- `bot/registry.rs:760` and `:861` → `pool::{remember_role_from_env, blocks_local_main}`

### 6.3 Every edge into the bot code that moves

`backrefs <bot move set> --above <MCP cluster>`: **157 lines in 45 files**, plus 5 lines where rustc names the item
through a re-export: three re-exports of `goat2-host-ports` (`alerts::AlertsError`, `decisions::InboxError`,
`watchdog::enabled`) and two calls of `watchdog::work_rows` through its local re-export (counted under `read` below).
Another 49 lines are inside the MCP cluster, which sits above bot and may call it directly. Accounting: 96 lines go to
hook methods (3 of them to the lane-hold guard), 47 carry host-free items, data types or their host-free methods, 11 are
the kernel lines of §6.2 and 5 are `BotState` and its `inbox_gen` field: 96 + 47 + 11 + 5 = 159 = 157 + the 2
`work_rows` lines. Each line is one row of the mapping below. The left
column names the callers by `path:line`, and the audit file (A4) prints the raw probe output.

| Callers (`path:line`) | Bot item today | Goes to |
|---|---|---|
| `core/host_lifecycle.rs:50`, `:502` | `bot::start`, `bot::shutdown` | `BotTurnHooks::start` / `shutdown` |
| `core/actor/accept.rs:834` | `bot::input_accepted` | `BotTurnHooks::input_accepted` |
| `core/actor/begin_run.rs:332`, `:759`, `:798`, `:858`; `core/actor/steer.rs:90`, `:154`, `:179`; `core/actor/started.rs:687`; `core/actor/engine_events.rs:750` | `bot::inputs_{bound,unbound,dropped}` | `BotTurnHooks::inputs(.., InputsChange)` |
| `core/actor/started.rs:606`, `push/doorbell.rs:21` | `bot::output_allowed` | `BotTurnHooks::output_allowed` |
| `core/actor/permit.rs:195` | `bot::rotation_due` | `BotTurnHooks::rotation_due` |
| `core/actor/started.rs:66` | `bot::brief_needed` | `BotTurnHooks::brief_needed` |
| `core/actor/begin_run.rs:281`, `:290` | `bot::apply_brief`, `bot::apply_restricted_brief` | `BotTurnHooks::apply_brief(.., BriefKind)` |
| `core/actor/begin_run.rs:323`; `core/actor/steer.rs:86` | `bot::frame_turn`; `bot::frame_steer` | `BotTurnHooks::frame_turn` / `frame_steer` |
| `core/actor/begin_run.rs:685`; `core/actor/finish.rs:580` | `bot::brief_taken`; `bot::run_finished` | `BotTurnHooks::brief_taken` / `run_finished` |
| `core/actor/accept.rs:375`; `:811` | `guards::nudge_is_stale`; `guards::watch_child_report` | `BotGuardHooks::nudge_is_stale` / `watch_child_report` |
| `core/actor/finish.rs:594` | `guards::check_promise` | `BotGuardHooks::check_promise` |
| `core/actor/finish.rs:602`; `mcp/remote_dispatch/remote_surface.rs:74` | `guards::schedule_finished`; `guards::schedule_created` | `BotGuardHooks::schedule_run(.., ScheduleRun)` |
| `core/actor/stop.rs:194`, `:266`; `:338` | `guards::child_reports_answered_by_thread`; `guards::child_reports_stopped` | `BotGuardHooks::child_reports_closed(.., ChildReportsClosed)` |
| `core/actor/handle.rs:383`; `core/actor/accept.rs:778`, `core/actor/handle.rs:433`, `:445` | `waits::claim_wake_fence`; `waits::wake_fence_valid` | `BotGuardHooks::claim_wake_fence` / `wake_fence_valid` |
| `core/actor/handle.rs:172`, `core/commands/execute_6_7.rs:276` | `watchdog::stall_can_stop` | `BotGuardHooks::stall_can_stop` |
| `core/actor/begin_run.rs:42`, `core/actor/permit.rs:141`; `mcp/remote_dispatch/remote_launch.rs:442` | `tools::refusal`; `tools::narrowed_reason` | `BotGuardHooks::tool_refusal(.., ToolScope)` |
| `core/host_publish.rs:507`, `:508`, `:509` (one after another) | `attention::noted`, `alerts::noted`, `guards::observed` | `BotServices::noted` |
| `core/host_threads.rs:301`; `core/host_publish.rs:380` | `attention::forget`; `attention::flush` | `BotServices::forget` / `flush` |
| `core/host_publish.rs:344`, `:351`, `:357`, `:364`, `:370` | `attention::{begin,commit,rollback}_timer_wake`, `clear_acked_expired_snooze` | `BotServices::timer_wake(.., TimerWakeStep)` |
| `core/commands.rs:2353`, `:2358`; `core/host_background.rs:717`, `:719`; `core/host_threads.rs:232`, `:239` | `attention::serve`, `serve_snapshot` | `BotServices::serve_card(.., ServeMode)` |
| `core/commands.rs:2179`, `:2182`, `:2185`, `:2706`, `:2715`, `:2744`, `:2745`; `core/commands/execute_6_7.rs:253`, `:254`, `:270`; `core/commands/execute_4_5.rs:512`; `core/inbox_feed.rs:366`, `:412` | `watchdog::{serves_rows, work_rows}`, `alerts::{watch, page_after}`, `pool_view::{for_clients, brain_for_clients}`, `commands::thread_runtime_mode`, `decisions::{inbox, watch}` | `BotServices::read(.., BotRead)` |
| `core/commands/execute_4_5.rs:482`; `core/commands/execute_6_7.rs:201`, `:219`, `:222`, `:226`, `:230`, `:233`, `:240`, `:243`, `:303`, `:320`; `core/commands/execute_8_9_14.rs:60`; `core/commands/execute_11_13.rs:670`; `core/commands.rs:2362`; `scheduled_tasks/quiet.rs:63` | `commands::*` (8), `chat_tabs::bot_chat_tab`, `proposals::{list, resolve}`, `watchdog::stall_wait`, `pool_view::set_primary`, `attention::{refresh_snapshots, mark_read}` | `BotServices::command(.., BotCommand)` |
| `mcp/remote_dispatch.rs:334`; `mcp/remote_dispatch/remote_phone.rs:61`, `peer_entry.rs:479`, `peer_dispatch.rs:901`, `decisions.rs:341`, `:374`, `:396`, `:410`, `task_create.rs:223`, `deliver_report.rs:143` | `pool_brain::{dispatch_fence, verify_peer_fence}`, `pool_sync::receive`, `decisions::{launched_items, find_launched, answer_item}`, `work_ledger::{admit_remote_start, remote_reported}` | `BotServices::peer(.., BotPeerCall)` |
| `mcp/remote_dispatch/remote_launch.rs:202`, `:343`, `:389` | `sending`, `failed`, `started` on the `RemoteLaneHold` that `admit_remote_start` returns (`bot/work_ledger.rs:613`, `:643`, `:628`) | `RemoteLaneHold` guard trait (§6.4) |
| `core/host_bot.rs:14`, `:37`, `:54`; `core/host_services.rs:349`, `push/doorbell.rs:32` (`BotState.inbox_gen`) | `bot::BotState` | replaced by the `Arc<dyn BotRuntime>` slot; `inbox_gen` moves to core's `BotState` (§6.4) |
| 48 references on 47 lines: `core/actor/begin_run.rs:298`, `:452`, `:584` (`PendingBrief::withhold_notes_in`, `bot/mod.rs:392`); `core/commands.rs:2718`, `:2720` (`AttentionPage` fields); `core/inbox_feed.rs:367`, `mcp/remote_dispatch/decisions.rs:353`, `:355` (`InboxRead` fields); `mcp/remote_dispatch/decisions.rs:402` (`Launched.launcher_title`); `mcp/remote_dispatch/peer_dispatch.rs:909` (`ReplicaRefusal::wire`, `bot/pool_sync.rs:177`); `mcp/remote_dispatch/*` 15 (`call_deadline_refusal` ×8, `decisions::Launched` ×2, `parse_id`, `wire_item`, `PeerFenceRefusal`, `PushError`, `RemoteLaneHold`); `core/mcp_terminal.rs:226`, `:227`, `:527`, `:585`; `core/actor.rs:2188`, `:2387`, `core/actor/accept.rs:507`, `core/actor/begin_run_helpers.rs:8`, `:143`, `:189`; `core/host_options.rs:146`, `:363`, `:391`, `:409`; `core/queue_policy.rs:26`; `core/commands/execute_4_5.rs:464`, `:491`, `execute_6_7.rs:25`, `:204`, `execute_11_13.rs:670` (shared with `set_primary`); `scheduled_tasks/quiet.rs:57`, `:79`; `core/host_publish.rs:474` | host-free functions and plain data types | move down (§6.5); no hook |

### 6.4 The hook traits

There are three traits with 12, 9 and 8 methods, plus a 3-method guard object that one peer call returns: 32 methods
in all (`McpHost` has 170 and `WsHost` 129). Each method forwards
to one function that exists today. Where several functions are always chosen by the caller from one decision, they
fold into one method with a small enum. They live in a new `core/bot_hooks.rs`:

```rust
pub trait BotTurnHooks: Send + Sync + 'static {          // the actor's single-call hooks (bot/mod.rs:4)
    fn start(&self, host: &Host);                                                            // bot/mod.rs:189
    fn shutdown(&self, host: &Host);                                                         // :178
    fn input_accepted(&self, host: &Host, card: &ThreadCard, input: &InputId, from: &InputSource, text: &str); // :238
    fn inputs(&self, host: &Host, run: &RunId, inputs: &[InputId], change: InputsChange);   // :272 :277 :283
    fn output_allowed<'a>(&'a self, host: &'a Host, thread: &'a ThreadId) -> BoxFuture<'a, Result<(), String>>; // :258
    fn rotation_due(&self, host: &Host, card: &ThreadCard, session: Option<&EngineRef>) -> Option<&'static str>; // :289
    fn brief_needed(&self, host: &Host, card: &ThreadCard, engine: &EngineRef) -> bool;     // :315
    fn apply_brief(&self, host: &Host, card: &ThreadCard, engine: &EngineRef, inputs: &mut [EngineInput],
                   kind: BriefKind<'_>) -> Option<PendingBrief>;                             // :435 (Full) :490 (Restricted)
    fn frame_turn(&self, host: &Host, card: &ThreadCard, run: &RunId, batch: &[QueuedInput],
                  inputs: &mut [EngineInput], briefed: bool) -> TurnTier;                    // :620
    fn frame_steer(&self, host: &Host, thread: &ThreadId, inputs: &mut [EngineInput]);      // :561
    fn brief_taken(&self, host: &Host, pending: PendingBrief);                               // :678
    fn run_finished(&self, host: &Host, kind: ThreadKind, thread: &ThreadId, run: &RunId,
                    outcome: &RunOutcome, last_answer: &str);                                // :692
}

pub trait BotGuardHooks: Send + Sync + 'static {         // receipts, wake fences, stall stop, tool switch
    fn nudge_is_stale(&self, host: &Host, thread: &ThreadId, run: &RunId) -> bool;          // guards.rs:163
    fn watch_child_report(&self, host: &Host, thread: &ThreadId, outcome: &ChildOutcome, title: &str,
                          input: &InputId, run: Option<RunId>);                              // guards.rs:534
    fn check_promise<'a>(&'a self, host: &'a Host, thread: &'a ThreadId, run: &'a RunId,
                         answer: &'a str) -> BoxFuture<'a, ()>;                              // guards.rs:250
    fn schedule_run(&self, host: &Host, run: &RunId, change: ScheduleRun);                  // guards.rs:217 :228
    fn child_reports_closed(&self, host: &Host, closed: ChildReportsClosed<'_>);            // guards.rs:512 :523
    fn claim_wake_fence(&self, host: &Host, thread: &ThreadId, request: &str)
        -> Option<tokio::sync::OwnedMutexGuard<()>>;                                         // waits.rs:124
    fn wake_fence_valid(&self, host: &Host, thread: &ThreadId) -> bool;                     // waits.rs:141
    fn stall_can_stop(&self, host: &Host, thread: &ThreadId, run: &RunId, last_activity_at: &str) -> bool; // watchdog.rs:843
    fn tool_refusal(&self, host: &Host, scope: ToolScope<'_>) -> Option<String>;            // tools.rs:73 :93
}

pub trait BotServices: Send + Sync + 'static {           // feed, reads, UI commands, peer calls
    fn noted(&self, host: &Host, thread: &ThreadId, lines: &[LogLine]);                     // attention.rs:258, alerts.rs:780, guards.rs:678
    fn forget(&self, host: &Host, thread: &ThreadId);                                       // attention.rs:221
    fn flush(&self, host: &Host) -> std::io::Result<()>;                                    // attention.rs:438
    fn timer_wake(&self, host: &Host, thread: &ThreadId, step: TimerWakeStep) -> TimerWakeOutcome; // attention.rs:153 :180 :202 :208
    fn serve_card(&self, host: &Host, card: ThreadCard, mode: ServeMode) -> (ThreadCard, bool); // attention.rs:309 :343
    fn read(&self, host: &Host, query: BotRead<'_>) -> BotReadReply;                        // 9 read functions (§6.3)
    fn command<'a>(&'a self, host: &'a Host, command: BotCommand) -> BoxFuture<'a, CommandReply>; // 15 command functions
    fn peer<'a>(&'a self, host: &'a Host, call: BotPeerCall<'a>) -> BoxFuture<'a, BotPeerReply>;  // 8 peer functions
}

pub trait BotRuntime: BotTurnHooks + BotGuardHooks + BotServices {
    fn as_any(&self) -> &dyn std::any::Any;
}

/// What BotServices::peer returns for admit_remote_start: today's RemoteLaneHold (bot/work_ledger.rs:559), which
/// remote_dispatch keeps across the peer call. Its Drop (:666-679) moves unchanged and keeps both states: dropped
/// unsettled before `sending`, it releases the lane; dropped after `sending` with no answer, it only unmarks the call
/// and the lane stays held until the peer's report or the silence bound settles it.
pub trait RemoteLaneHold: Send {
    fn sending(&mut self, correlation_id: &str) -> Result<(), String>;                     // work_ledger.rs:613
    fn started(self: Box<Self>, correlation_id: &str, thread: Option<&ThreadId>);           // :628
    fn failed(self: Box<Self>);                                                              // :643
}
```

**Ownership and install.** `goat2-host-bot` defines `BotService`, which owns today's `bot::BotState` (`bot/mod.rs:56`,
61 lines). The facade constructs it in `server::start*` with the model-policy flag that `core/host_bot.rs:37` uses today,
and passes it to `Host::open` through a new `HostOptions.bot_runtime` field. Host-core keeps it as
`Arc<dyn BotRuntime>` inside the existing `Inner.bot` sub-struct (`core/host_bot.rs:10`), so the top-level field count
stays at 61. Production `Host::open` refuses to start without it. Inside `goat2-host-bot`, one function,
`state(host) -> &BotState`, downcasts `as_any()`. Its only failure is a programming error (a different runtime
installed), and it panics with a message saying so. Under `cfg(any(test, feature = "test-support"))`, host-core has a
`NoBots` runtime whose methods give the no-bot answer, for core tests that never touch bots. The tests that do touch
bots move to `goat2-host-bot` (§8).

**State that stays with the kernel:** `routes`, `inbox_gen` and `alerts_seq` move from `bot::BotState` into
`core/host_bot.rs`'s `BotState`. `routing` (kernel) reads `routes` and `inbox_gen`; `core/inbox_feed.rs:688`,
`core/host_services.rs:349` and `push/doorbell.rs:32` read `inbox_gen`; `mcp/control_extended/channel_status.rs:23`
reads `alerts_seq`.

### 6.5 Small moves that make the cut clean

| Item | Today | Goes to |
|---|---|---|
| `decisions::{parse_id, item_id, human_required, wire_item}` (pure) | `bot/decisions.rs:84`, `:94`, `:121`, `:1023` | `goat2-host-ports::bot::decisions` (it already holds the decision argument types) |
| `pool::{remember_role_from_env, blocks_local_main}` | `bot/pool.rs:223`, `:237` (24 lines) | kernel: `bot/registry.rs` |
| `pool_brain::{call_deadline_refusal, deadline_refusal}` (task-local, pure) | `bot/pool_brain.rs:770`, `:775` | `goat2-host-ports::brain_deadline` |
| `attention::{is_news, stored_marks}` (pure) | `bot/attention.rs:71`, `:516` | `goat2-host-ports::bot` |
| `proposals::enabled`, `tools::SWITCH_ENV` | `bot/proposals.rs:16`, `bot/tools.rs:27` | `goat2-host-ports::bot` (next to `watchdog::enabled`, already there) |
| `commands::{backups_refused, check_bot_runtime_mode}` (pure) | `bot/commands.rs:529`, `:536` | kernel |
| `from_person`, `input_mode`, `engine_steers` | `bot/mod.rs:572`, `:217`, `:205` | kernel (a new `bot/turn.rs`) |
| data types `HandoffContext`, `PendingBrief` (with its host-free `withhold_notes_in`, `bot/mod.rs:392`), `GuardOptions`, `BotChange`, `Launched`, `AttentionPage`, `InboxRead`, `PeerFenceRefusal`, `PushError`, `ReplicaRefusal` (with `wire`, `bot/pool_sync.rs:177`), `PrimarySetError` | `bot/brief.rs:120`, `bot/mod.rs`, `bot/guards.rs:55`, `bot/alerts.rs:68`, `bot/decisions.rs:157`, `bot/pool_sync.rs:152`, ... | kernel or `goat2-host-ports::bot` (wherever the hook signatures need them); `RemoteLaneHold` becomes the guard trait of §6.4 |

### 6.6 What the bot crate needs from the code that stays

`needs <bot move set>` reports 44 crate-private items at 90 lines: 23 kernel items (12 named by `crate::bot::` path,
such as `registry::bot_of_thread` and `routing::parent_thread_id`, and 11 by `super::` path, such as `update_bot_if`), 6 `core` items (`actor::usage_limit`, `commands::NewThread`,
`actor::resolve_owning_bot`, ...), 1 `scheduled_tasks` item, and 14 re-exports imported directly instead. It also
reports 13 methods at 69 sites (`bot` 29, `track` 16, `fence_lock` 6, `runtime_of` 5, ...) and 8 `Inner` fields at 214
sites. 150 of those 214 sites are `inner.bot`, which one accessor covers; the rest are `store` 26, `secrets` 17,
`mesh` 7, `providers` 6, `settings` 4, `cards_tx` 3 and `forge` 1. All of these are class (b): downward edges made
`pub`. Full list: audit file (A6).

## 7. Cut plan

Two facts shape the slices:

- `host-core-src-lines` is 45 lines under its ceiling (152,045 of 152,090), and the desk lowers the ceiling after every
  train (`node scripts/check-ratchets.ts --lower`). A slice that adds lines to host-core fails `pnpm check:ratchets`,
  so each slice must net zero or less in host-core.
- The new traits and accessors add lines, so they land in the same PR as the move that pays for them.

The slices run strictly in order. Each starts after the previous one has landed, because S3's caller set depends on
S2 having taken `core/mcp_ops` out of core.

| Slice | Class | Changes | Net host-core lines | Done when |
|---|---|---|---|---|
| **S1** shared-helper and pure-item moves, in place | C3 | `core/mcp_ops/access.rs` → `core/tool_access.rs` (git mv); the 15 helpers of §5.3 → `core/peer_exec.rs`; `box_person_worktree_handoff` and `ui_command` → `core/commands/`; point every line the probes report as reaching an item only through a re-export at the defining crate; the pure bot items of §6.5 → `goat2-host-ports` / kernel; `routes`, `inbox_gen`, `alerts_seq` → `core/host_bot.rs` | ≤ 0 (moves; the items that go to ports pay for the rest) | `probe backrefs <MCP cluster>` prints exactly the 2 `remote_surface.rs` lines; `probe backrefs <bot move set> --above <MCP cluster>` prints no line from a kernel file and no pure item |
| **S2** `goat2-host-mcp-dispatch` | C3 (orphan rewrite, crate graph) | new crate (layer 7); git mv the 24 + 25 files; `McpSurface(Host)` takes `impl McpHost for Host` and the 22 `impl Host` blocks; `PeerToolSurface` + `HostOptions.peer_tools`; `Host` accessors for the 16 `Inner` fields, and the cluster's 268 `inner.<field>` reads rewritten to them (one accessor call per read, so the rewrite is line-neutral); visibility of the 144 items and 73 methods of §5.4; facade `server.rs:714` builds `McpSurface` and sets `peer_tools`; facade `mcp` module re-exports the moved modules at their old paths; layers: facade 6 → 8, parity 7 → 9; root `[workspace.dependencies]` entry | about −26.0k | the PR has two commits. On the first (prep, still in place: accessors added, the 268 reads rewritten, visibility widened, `PeerToolSurface` wired), `probe needs <MCP cluster>` prints 0 items, 0 methods and fields, 0 `Inner` reads and `probe backrefs <MCP cluster>` prints 0 lines. The second commit is the move, after which every check below passes |
| **S3** bot hook boundary, in place | C3 | `core/bot_hooks.rs` (the three traits); a `BotService` in `bot/runtime.rs` that owns `bot::BotState` and implements them by moving the bodies of today's hook functions (bodies move, so the traits are the only lines added); `HostOptions.bot_runtime`; the 157 lines of §6.3 call through `host.bot_runtime()` or move down as §6.5 says; `RemoteLaneHold` keeps its `Drop`, with a test for each drop state (unsent: lane released; sent and unanswered: lane kept) | ≤ 0: the trait lines are paid by folding the 15 command entry points into one `BotCommand` match, plus the 9 reads and 8 peer calls likewise; the PR states the measured number | `probe backrefs <bot move set>` prints 0 lines; `probe needs <bot move set>` prints 0 items and 0 methods and fields, and its `Inner`-read section lists only the 8 fields of §6.6, whose accessors land in S4 |
| **S4** `goat2-host-bot` | C3 | new crate (layer 6); git mv the 22 modules, `bot/mod.rs` hooks and `bot/runtime.rs`; `Host` accessors for the 8 `Inner` fields, and the move set's 214 `inner.<field>` reads rewritten to them (line-neutral, as in S2); facade builds `BotService`; facade `bot` module re-exports kernel and moved modules at their old paths; `goat2-host-mcp-dispatch`'s 49 lines that name moved bot items switch from `goat2_host_core::bot::` to `goat2_host_bot::`; drop `goat2-control` from host-core `[dependencies]` (only production use: `bot/pool_view.rs:12`) | about −15.2k | two commits as in S2: on the prep commit (accessors added, the 214 reads rewritten) `probe needs <bot move set>` prints 0 in all three sections; after the move commit every check below passes |

Checks for S2 and S4, run in the slice's own worktree (preflight first: `scripts/disk-preflight.sh`):

```sh
python3 scripts/check-layers.py --manifests                 # check-layers: ok, 0 layer violations
cargo metadata --format-version 1 --no-deps | python3 scripts/check-layers.py
cargo tree -p goat2-host-core -e normal,build,dev --prefix none | rg -c 'goat2-host-(bot|mcp-dispatch)'   # prints nothing
cargo check --workspace --all-targets --locked
cargo fmt --all --check
# S2
cargo test -p goat2-host-core -p goat2-host-mcp-dispatch -p goat2-host
cargo clippy -p goat2-host-core -p goat2-host-mcp-dispatch -p goat2-host --all-targets -- -D warnings
# S4
cargo test -p goat2-host-core -p goat2-host-bot -p goat2-host-mcp-dispatch -p goat2-host
cargo clippy -p goat2-host-core -p goat2-host-bot -p goat2-host-mcp-dispatch -p goat2-host --all-targets -- -D warnings
pnpm check:ratchets
node scripts/check-discipline.ts origin/goat2 HEAD
git diff -M90% --stat origin/goat2...HEAD                   # the moves show as renames
```

Ratchet effect, measured by the desk with `node scripts/check-ratchets.ts --lower` after each slice lands:

| Ratchet | Today | After S1 | After S2 | After S3 | After S4 |
|---|---|---|---|---|---|
| `host-core-src-lines` | 152,045 (ceiling 152,090) | ≤ 152,045 | about 126.0k | ≤ S2 | about 110.7k |
| `rust-file-lines-over-1000` | 136 | 136 | 135 if S2 splits the `McpSurface` impl (`core/mcp_ops.rs` is 2,216 lines and is rewritten anyway) into files ≤ 1,000 lines; otherwise 136 | unchanged | unchanged: moves keep `mcp/part5_ops.rs` (3,243) and the six bot files over 1,000 lines as they are |
| `host-core-internal-deps` | 35 | 35 | 35 | 35 | 34 (`goat2-control`) |
| `host-core-inner-fields` | 61 | 61 | 61 (slot in `Inner.mcp`) | 61 (slot in `Inner.bot`) | 61 |
| `host-core-inner-pub-fields` | 0 | 0 | 0 (accessors, never `pub` fields) | 0 | 0 |
| `crate-layer-violations`, `crates-without-layer` | 0, 0 | 0, 0 | 0, 0 | 0, 0 | 0, 0 |

`goat2-host-src-lines` (facade, ceiling 14,355) gains the install and re-export lines in S2 and S4. Those slices offset
them in the facade or report the measured number for the desk.

## 8. Tests

- 26 test files sit inside the move sets and move with them (24 of them build a whole `Host`: `Host::open` or
  `test_support::start_thread`). The new crates take `goat2-host-core = { features = ["test-support"] }` as a
  dev-dependency, the same way the facade does at `crates/goat2-host/Cargo.toml:169`.
- 16 test files that stay in host-core name a module that moves (`bot/model_policy_host_tests.rs`,
  `channels/slack_runtime/tests.rs`, `channels/slack_runtime/tests/agent.rs`, `control/tests.rs`,
  `core/actor/switch_blocker_tests.rs`, `core/bot_work_kind_tests.rs`, `core/instructions_tests.rs`,
  `core/phone_wait_auth_tests.rs`, `cua/desk/dispatched_full_access_tests.rs`, `cua/desk/request_log_tests.rs`,
  `cua/desk/wake_lifecycle_tests.rs`, `mcp/remote_dispatch_brain_tests.rs`,
  `mcp/remote_dispatch_cancel_pending_start_tests.rs`, `scheduled_tasks/cadence_tests.rs`,
  `screen/browser_helper_host_tests.rs`, `terminal/tui_tests.rs`). Each one either moves to the crate whose behaviour
  it checks or to the facade's tests, which see all three crates. Inline `#[cfg(test)]` modules in files that stay are
  not in this count; S2 and S4 find them with `cargo check -p goat2-host-core --all-targets`.
- `bot/commands.rs:1866` and `:1894` (tests) call `McpHost::thread_send` on a `Host`. After S2 the `McpHost`
  implementation is in the crate above bot, so those two tests move to `goat2-host-mcp-dispatch`.

## 9. Risks

- **Turn-path behaviour.** S3 reroutes the actor's bot calls through `dyn` calls. The bodies are moved, never
  rewritten, so `git diff -M` on `bot/mod.rs` → `bot/runtime.rs` shows moves only. The 268 bot tests that build a whole
  `Host` (PART_HOT_W4.md §4.3) run unchanged in S3, before anything changes crate.
- **A missing runtime in production.** Production `Host::open` refuses to open without `bot_runtime` and
  `peer_tools`, and every facade entry point (`server::start*`) sets both. `NoBots` exists only under `test-support`.
- **Lock order.** No guard changes scope. The fence cluster of PART_HOT_W4.md §1.3 stays in host-core, and no hook is
  called while a host-core lock is held that is not held at the same call site today.
- **Visibility growth.** About 230 items and methods become `pub` on host-core. They are reachable only through the
  `goat2_host_core::` paths the facade already re-exports, and the facade stays the only external consumer.

## 10. Non-goals

- Moving `remote_dispatch`, the attachments or the bot kernel, and adding methods to `McpHost` or `WsHost`.
- Splitting files over 1,000 lines beyond the `McpSurface` rewrite.
- Any behaviour change. Every slice is a move or a re-route, and its PR shows that with `git diff -M`.

## 11. Verification of this ADR

Run on `origin/goat2` `e5d3e47385a` (Linux; `cargo check -p goat2-host-core --lib` clean before the probes):

- `python3 docs/design/adr-host-core-upward-probe.py paths` → 5,101 paths.
- `backrefs mcp` → 231 lines in 45 files + 43 re-export-only. `backrefs bot` → 404 lines in 82 files.
  `backrefs <MCP cluster>` → 52 lines in 29 files + 13. `backrefs <bot move set> --above <MCP cluster>` → 157 lines in
  45 files + 5, with 49 above.
- `needs <MCP cluster>` → 144 items at 204 lines, 84 methods and fields at 321 lines, 16 `Inner` fields at 268 sites.
  `needs <bot move set>` → 44 items at 90 lines, 21 methods and fields at 283 lines, 8 `Inner` fields at 214 sites.
- The exact sets passed to the probe are printed at the top of each section of the audit file.
- Review round 1 (independent, high effort) found that the first probe ignored `pub(super)` and `pub(in ..)`,
  counted a failed build as zero edges, could overwrite concurrent edits, and over-counted `inner` reads. The probe
  now handles every visibility form, runs a members pass for `backrefs` too, checks that the base builds and exits 2
  on any error outside host-core, restores only the files it wrote (also on SIGINT, SIGTERM and SIGHUP) under a lock,
  and counts only `struct Inner`'s 61 field names. Rerun with it, every count stayed the same except the bot move set's
  back-references, which went from 142 to 157 (15 field and method lines that the single pass never checked, all
  mapped in §6.3).
- Review round 2 (final) confirmed those fixes, checked 65 cited `path:line` references in §§3, 5 and 6, and matched all
  157 A4 lines and 5 re-export lines to §6.2, §6.3 and §6.5. It found two more P1s and one P2, fixed here without a third
  round (owner rule: at most two). The `RemoteLaneHold` contract now keeps both drop states of today's `Drop`
  (`bot/work_ledger.rs:666-679`); S2 and S4 now state the line-neutral rewrite of the 268 and 214 `inner.<field>` reads
  in their prep commits; the probe registers each file before writing it, writes atomically, says how to recover after
  SIGKILL, and lists the 49 lines in `--above` (audit file A4).

NOT RUN: any build of the proposed crates (they do not exist yet); timing of host-core rebuilds before and after
(PART_HOT_W4.md §4.3's 0.34 s per 1k lines gives about 14 s less per host-core edit, an estimate); the probes on macOS
or Windows (the visibility edges do not depend on the target, but `cfg(windows)` and `cfg(target_os = "macos")` items
were not compiled on this Linux run); the probes on test targets.

