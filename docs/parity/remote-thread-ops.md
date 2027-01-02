# Threads on another machine: operation matrix

**Status 2027-01-02:** the matrix is a record of 2026-12-04. Many operations it shows as refused are now forwarded, each behind a
host status flag (queue edits, model changes, settle, snooze, rename, fork, side chat, checkpoints, workspace, computer use).
`REMOTE_THREAD_OPS` in `packages/contracts-rs/src/remoteThreadOps.ts` is the current list. The React Native phone app was removed.

Status 2026-12-04, goat2 26f675b8b8b plus lane goat2_remote_composer_fix (8a356e69, 450448d9, 65f518ab). Owner report
2026-12-04: a GOAT 2 client looking at a thread that runs on machine X often had the operation served by the host the
client is connected to. Sources: five read-only terra xhigh audits (composer, timeline, right panel, sidebar and
navigation, settings and providers; lane thread, 2026-12-04) and the hub research in [P1 backlog](../backlog/P1.md#threads-on-another-machine).

## The rule now in code

A client talks to one host. That host forwards a thread-scoped frame to the thread's machine only when `REMOTE_THREAD_OPS` marks it
`owner`, among others:

- control: `send_input`, `stop_thread`, `resolve_request`, `mark_read`, `archive_thread`, `delete_thread` (`crates/goat2-host-core/src/core/commands.rs` `is_remote_control` →
  `crates/goat2-host-core/src/mcp/remote_dispatch.rs` `ui_thread_control`; peer allowlist `crates/goat2-host-peer/src/rpc.rs` `deserialize_ui_thread_control`);
- the thread view: `subscribe_thread`, `read_page` (ui_thread_view/1);
- panels: workspace, terminal, git/VCS, pull requests (`crates/goat2-host-peer/src/remote_panel.rs` `panel_thread_id` → `ui_thread_panel`;
  streams in `crates/goat2-host-ws/src/ws/remote_panel/stream.rs`).

Every other thread-scoped frame reaches the client's own host, which refuses it (`thread_not_found`) or, when a local
thread has the same id, acts on the wrong thread. `packages/contracts-rs/src/remoteThreadOps.ts` (`REMOTE_THREAD_OPS`)
declares this for every thread-scoped `ClientFrame` type; the typecheck fails for a new one without an entry, and
`apps/web/src/host/remoteThreadOps.test.ts` ties it to `ClientFrame.schema.json`. The web client (`remoteThreadOpBlock`
in `packages/goat2-client/src/commandDispatch.ts`) refuses unsupported ones with the reason
and sends forwarded ones with the thread's machine.

GOAT 1 had no such gap by construction: one RPC connection per environment (v1 `packages/client-runtime/src/connection/catalogHost.ts:36`), so every
operation on a thread went to the thread's own server, directly or through the hub proxy (v1 `docs/internals/hub-proxy.md:3`).

## Matrix

L = local thread. D = remote thread on the desktop/web client (`card.machine`). P = remote thread on the phone
(`goat2-remote:<node>:<thread>` id). "Before" is origin/goat2 f04ec6137a8; "now" is after this lane.

| Surface | Operation | D before | D now | P before | P now | Fix class |
|---|---|---|---|---|---|---|
| composer | attach image/file (`create_attachment_upload_url` + `send_input` attachments) | upload refused `thread_not_found` (`commands.rs:651-663`) | attach button, paste, drop say why | upload as draft, send forwarded ids the owner lacks | send refused before sending, files stay in the draft | host: byte forwarding (H2) |
| composer | model / effort / speed chip | read this machine's catalog: wrong model, a Fast bolt from this Mac | reads the owner's catalog (`get_machine_new_thread_options`), read-only with reason | dispatch refused | unchanged | host: `change_thread` with machine (H1) |
| composer | runtime mode, plan mode (`change_thread`) | sent to this host | read-only (plan toggle already hidden) | refused | refused | host (H1) |
| composer | queue edit/cancel/reorder/promote/resume | sent to this host | say why | refused | refused | host (H1) |
| composer | `/compact` | sent to this host without machine | routed send to the owner | routed send | routed send | done |
| composer | `$` skills, skills in `@` and `/` | this machine's catalog | the owner's catalog for the thread (host status `remoteSkills`, peer cap `ui_remote_panels.skills/1`); without it none, `$` says why | not traced | unchanged (phone has no thread-scoped skill menu) | H4 (skills) |
| composer | provider slash commands | this host's commands for a remote folder | not listed | not traced | unchanged | host (H4) |
| composer | context window fallback | local catalog | owner catalog | not traced | unchanged | done (web) |
| composer | usage chip (`useProviderUsage`) | this host's usage | unchanged (P2) | paired host | unchanged | host: peer usage (H4) |
| composer | voice | this host's speech service | unchanged (by design: dictation runs where you are) | on-device or paired | unchanged | none |
| composer | `@` files | panel route with machine | unchanged (works) | not traced | unchanged | done |
| timeline | transcript (`subscribe_thread`, `read_page`) | owner | owner | owner | owner | done |
| timeline | approvals, questions (`resolve_request`) | owner | owner | owner (dispatch) / encoded id (handoff respond) | owner (wire scopes it) | done |
| timeline | secret answer (`answer_secret_request`) | this host | sent to the owner with `machine` when host status `remoteSecretAnswers`; refused with reason otherwise | paired host with encoded id | same, through the paired host | H5: forwarded before any cache or log (`commands.rs` `remote_secret_answer`), owner cap `ui_thread_control.secret_answers/1`, ControlThreads |
| timeline | images/files (`create_asset_url`) | this host | owner mints, this host serves its bytes over the peer link (host status `remoteAssets`); refused with reason otherwise | paired host with encoded id | same, through the paired host | H3: `ui_assets/1` (`ui_asset_open` / `ui_asset_read`, 1 MiB chunks, 64 MiB cap, 4 reads at once) |
| timeline | workspace media (`workspace_asset_url`) | router refused | owner mints after its thread/workspace check, this host serves the bytes (`remoteAssets`) | encoded id, no machine | same, through the paired host | H3 |
| timeline | tool detail (`get_turn_item`) | this host | refused with reason (inherited history may lose machine: P2) | paired host | refused | host (H1) |
| timeline | checkpoint revert | this host | refused with reason | refused | refused | host (H1) |
| timeline | fork / merge back / side chat | this host | refused | fork helper sent encoded id | refused at the wire | host (H1) |
| right panel | files, search, write, git status, diff, PR, terminal | owner when the caller passes the thread | unchanged (works; per-caller scope not all audited) | cwd-only on the paired host: wrong repo; branch checkout/pull could change it | Files, Git status/actions/inspector and Terminal routed to the owner (thread id + machine on every frame, host status `remotePanels`; goat2 e8269c5c9d9); branch create/checkout/delete stay phone-refused as for local threads | done |
| right panel | live computer-use preview frames | this host's desktop | the owner captures and gates, this host relays latest-only (host status `remotePreview`, peer cap `ui_remote_panels.preview/1`); the owner's Pause/Private/Stop drop or cancel any queued or in-flight picture on both hosts | phone: LocalUiOnly | unchanged | H6 |
| right panel | computer use apps, worktree status/restore/handoff | this host | refused with reason | refused | refused | host (H1) |
| sidebar | open, mark read | owner | owner | owner (gated on remoteMarkRead) | owner | done |
| sidebar | rename (menu) | menu disabled with reason | unchanged | alert after refusal | refused at the wire | host (H1) |
| sidebar, thread view | archive, unarchive, delete | menu disabled with reason | owner (lane goat2_p0_remote_stop_delete): `archive_thread` / `delete_thread` with `machine`, forwarded by a host with `host_status.remoteDeleteArchive` to a machine with `ui_thread_control.delete_archive/1` from a full (owner-trusted) peer only (`PeerCapability::ManageThreads`, D-2026-12-03-B); older host or machine: update message; the answer carries no `deleteReceipt` (only the owner can restore it) | refused at the wire | owner, gated on `remoteDeleteArchive` | done |
| sidebar | row shortcuts: settle, reopen, snooze, unpin | bare id: a same-id local thread was changed | say why | refused | refused | host (H1) |
| sidebar | search (`search_threads`) | federated, keeps host | unchanged | dropped the host: opened the wrong or no thread | keeps the machine | done |
| navigation | machine list (`subscribe_fleet`) | this host + its own bound Pen members | unchanged | paired host's list | unchanged | host: directory via hub (H7) |
| navigation | projects, worktrees of another machine | this host only (new-thread picker reads the owner) | unchanged | not traced | unchanged | host (H8) |
| settings | providers, sign-in, install, settings, MCP, skills | this host, no machine named | unchanged | phone settings hidden or LocalUiOnly | unchanged | host (H4) + UI should name the machine (v1 SettingsScopeSentence) |

## Not covered or not verified

- Per-caller scope of every web panel call (audit (c) did not trace each caller); the web guard only refuses unsupported ones.
- Inherited-history `get_turn_item` may resolve to the source thread id without its machine (`apps/web/src/timeline/hostItems.ts:161-167`).
- Live behaviour against two real hosts: all results above are from code and unit/screen tests, not a two-machine run.

