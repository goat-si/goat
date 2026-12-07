# Remote machine parity over Pen 2, slice 2 (lane R2-REMOTE-PARITY-2)

## Goal

Owner rule #7 (AGENTS.md "Remote machines"): Settings > Skills & MCP works for a mesh machine from the home window, over
Pen 2, under the same trust as Settings > General there (full peers with `ManageSettings`; phones, workers and voters
refused), and credentials never cross Pen 2. Builds on slice 1 (#4334, `5ec3cd587f0`,
[devlog](./2026-12-07-remote-machine-parity-s1.md)).

Baseline: origin/goat2 `12a1cdc5b5` (2026-12-08).

## Phase P: choice of slice

| Candidate (slice 1 "Wireable next") | Target handlers | Transport needed | Secrets | Verdict |
|---|---|---|---|---|
| Skills & MCP: global skills list/rescan/remove, MCP server add/edit/enable/remove | all exist (`rescan_global_skills`, `remove_global_skill`, `upsert_mcp_server`, `remove_mcp_server`) | unary `PeerRpcBody::UiSettings` only; the MCP server list already rides the remote settings feed | MCP env/header values: kept on the target (`keep` only crosses) | **chosen** |
| Storage: disk usage, manual cleanup, cleanup preview | exist | `run_storage_cleanup` progress and preview ride the local `subscribe_storage_cleanup` stream: needs a new `/mesh/panel_stream` stream kind, closed frames (`closed_frame!`) gain `machine` | none | next slice (larger) |
| Device-code sign-in + ACP registry | exist | unary + existing providers feed | paste-code answers carry credentials; needs per-method classification | later |

Today on a remote machine the page shows the settings toggles (they already work over `update_settings`) and two
rows: "External MCP servers and their secrets are configured directly on {host}" and "Global skills folder management
runs directly on {host}" (`apps/web/src/v1/seam/goat2/skillsMcpHost.ts` refuses each action, `SkillsMcpSettingsScreen.tsx`).

## Plan

As first planned; the MCP part was replaced in review by `patch_mcp_server` (Phase C), which is what ships.

1. Contracts (`crates/goat2-contracts/src/subscribe.rs`): optional closed `machine` on `UpsertMcpServer`,
   `RemoveMcpServer`, `RemoveGlobalSkill` (`RescanGlobalSkills` already has it); `host_status.remoteSkillsMcp`;
   regenerate TS and schema.
2. Peer (`crates/goat2-host-peer`): `MESH_CAP_UI_REMOTE_SKILLS_MCP` = `ui_remote_settings.skills_mcp/1` in
   `MESH_CAPABILITIES` (length +1). The four types join the closed `UiSettings` allowlist with extra closed checks:
   `rescan_global_skills` refuses `threadId` and `cwd` (only the target's own global roots), `upsert_mcp_server`
   refuses any env/header input other than `{kind: "keep"}` (a value or a secret reference never decodes on the target).
   `settings_machine`/`clear_settings_machine` cover them (rescan only without `threadId`; with one it stays the
   thread-skills panel path of `remoteSkills`). Mutating: remove skill, upsert, remove server.
3. Home sender (`crates/goat2-host-core/src/mcp/remote_dispatch.rs` `ui_remote_settings`): a peer without the new
   capability answers `remote_outdated` before anything is sent; an upsert carrying a secret value or reference is
   refused before dialing (`reason: "secret_local_only"`, "enter secret values on {machine} itself").
4. Target (`crates/goat2-host-core/src/ws/remote_settings.rs` `execute_peer_settings_frame`): runs the four as its own
   commands (same request-id dedupe), rescan with `threadId`/`cwd` forced off; replies pass `redact_host_value` and the
   peer short-secret filter. Re-checks "keep only" for upsert (defense in depth).
5. Home UI socket (`crates/goat2-host-ws`): `remote_settings::handle_ui_frame` forwards them as unary commands; the
   remote panel interceptor lets a machine-scoped rescan without `threadId` through (as `list_refs` without a thread);
   `host_status.remoteSkillsMcp: true`; phone policy: rescan with `machine` and no `threadId` is `LocalUiOnly` (the
   other three stay `LocalUiOnly`).
6. Web: `HostClient` refuses the four for another machine unless `remoteSkillsMcp` (older home would act on itself);
   methods take `machine`. `useHostSkillsMcpSettings` on a single remote machine (environment scope) loads the target's
   inventory, rescans and removes skills, and turns MCP servers on or off, drops their stored keys and removes them
   there through `patch_mcp_server` / `remove_mcp_server` (narrowed in review, Phase C); mutating calls hold their
   `clientRequestId` until the target answers (see Phase A). The MCP dialog on a remote machine keeps existing secrets
   (`keep`), can drop a key, and cannot type a new value (note: "Secret values stay on {host}; enter them there").
   Older home host or "All environments" without a local machine: the two existing rows stay.
7. Tests, red first: peer unit tests (allowlist, secret refusal, thread/cwd refusal, capability listed); two-host
   `crates/goat2-host/tests/remote_skills_mcp.rs` (skills inventory/remove and MCP add/edit-keep/remove reach only the
   target; secret value refused before sending, target unchanged; worker/voter/phone refused; peer without the capability
   -> `remote_outdated`; host status advertises `remoteSkillsMcp`); web tests (client gate, hook remote paths, dialog
   secret note).

## Phase A: Terra xhigh plan audit

REJECT with four P1 ([thread](goat-thread://v1/thr_c8ef66cf05f25bf1b193f21f64f9fb02)); the slice choice itself was
judged sound. Each finding and what changed:

- P1 credentials beyond env/header values (free-form `command`, `args`, URL path; replies). Requests: env/header
  values and secret references are refused on both ends (home before dialing: `reason: "secret_local_only"`; target:
  the closed `UiSettings` deserializer and `execute_peer_settings_frame`). First answer: `command`, `args` and `url`
  treated as non-secret configuration; Terra rejected that in round 1 and the slice was narrowed (Phase C).
- P1 keys the peer filter hides could be deleted by a toggle or edit made from the sanitized copy (and redacted
  `command`/`args`/`url` written back as `[REDACTED]`). The target now keeps every hidden key (`keep`) and restores
  any field whose submitted text is exactly its redacted form of the stored value; replaced in round 1 by a check
  and write under the store lock (Phase C). A visible key the person drops is still removed.
- P1 one retry after `unknown_outcome` loses the key on the next try. Slice 1's per-client key store is now shared
  (`apps/web/src/host/remoteMutationKeys.ts`, also used by the provider port): skill removal, MCP upsert (keyed by name
  and payload) and MCP removal hold their key per HostClient, machine and action until the target itself answers.
- P1 the new gate would block the composer's thread skills rescan. The client gate and the peer allowlist apply only to
  a rescan without `threadId`; with one it stays the `remoteSkills` panel path (tested on a home host without
  `remoteSkillsMcp`).

## Phase C: Terra xhigh code review

Round 1 (REQUEST-CHANGES on `2d46a079c0`) and the fixes:

- P1 free-form `command`, `args` and URL path could carry a token home -> target. Remote MCP editing is narrowed so the
  home host sends no new text: on another machine a person turns an existing server on or off, drops stored keys
  and removes servers. `command`, `args` and `url` must come back exactly as the target showed them (its own
  redacted copy) and are replaced by what it stores; a new server, a changed field or a new key is refused
  (`secret_local_only`, "add MCP servers and change their command, arguments, URL or secret values on their own
  machine"). The dialog there disables name, transport, command, arguments, URL and values, and Add server is hidden.
  Reason next to the guard: those fields can hold credentials, and typing them for another machine needs the sealed,
  target-encrypted handoff that does not exist yet.
- P1 the upsert reply returned keys the peer filter hides (a key named like a short provider secret). The reply is
  now the target's sanitized copy (`PeerSecretFilter::sanitize_mcp_config`, the same code as the settings feed).
- P1 the stored config was read before the command lock: the check and the write now run inside the MCP store's
  write lock (`McpServerStore::upsert_derived`, `crates/goat2-host-gateway/src/mcp_servers/mod.rs`), so a change made
  on the target meanwhile is never dropped or undone. The remote edit is idempotent by construction (same request,
  same state), so it no longer needs the command dedupe.
- P2 positional argument restore: gone; arguments must match the shown list exactly (an inserted or reordered
  argument is refused, tested).

Round 2 (REQUEST-CHANGES on `d8bba1e4bb`, last allowed round) and the fixes, not re-reviewed by Terra:

- P1 the whole `McpServerInput` (command, arguments, URL) still crossed before the target refused it, and a direct
  client could send it. Remote MCP editing now has its own frame, `patch_mcp_server { name, enabled?, removeKeys? }`,
  which carries no command, argument, URL or secret text; it is the only MCP write on the `UiSettings` allowlist.
  `upsert_mcp_server` has no `machine` again, and the home UI socket refuses one that names a machine
  (`reason: "local_only"`) instead of running it on itself (`crates/goat2-host-ws/src/ws/mod.rs`). The answer to a
  patch is empty; the result reaches home only through the sanitized settings feed. The web hook turns a remote toggle
  or a dialog save into a patch (`mcpPatchFor`) and refuses anything else before sending.
- P1 replay after a lost answer could undo a later change: `patch_mcp_server` is an ordinary host command, so it has
  the target's request-key dedupe and command lock; the store applies it under its write lock
  (`McpServerStore::upsert_derived` + `patch_input`). Test: patch, answer lost, server re-enabled and key set again on
  the target, same request again -> replayed answer, nothing undone.

The settings feed still carries a remote machine's MCP command, arguments and URL home with the peer filter's
redaction (known provider secrets, approval values, rules). That is the pre-existing remote settings feed, unchanged
here; a token that matches none of those would show in that copy. Recorded as a follow-up with the env-values item
below.

Known deviation kept (slice 1): `set_provider_instance` forwards provider environment values over Pen 2. Fixing it
removes a working remote feature (editing env of a remote provider) and needs the sealed handoff; out of scope here.

## Verification

Red first: the new two-host (4 of 5; the worker/voter/phone denial passes either way), target unit, peer unit and web
tests fail with the wiring removed. Green on the branch, rebased onto origin/goat2 `1a31a3aaaf` (one squashed
commit):

- `cargo fmt --all --check`, `cargo check --workspace --tests`, `cargo clippy --tests --no-deps -D warnings` on the eight
  touched crates: ok.
- `cargo test -p goat2-host-peer -p goat2-contracts -p goat2-host-gateway`: ok; `goat2-host` tests `remote_settings`,
  `remote_skills_mcp` (new, 5), `remote_settings_mcp`, `mcp_control_extended`, `phone_ws`, `remote_panels`,
  `admission`: 110 passed; `goat2-host-core --lib`: 1318 passed; `goat2-host-ws`, `-cli`, `-ports`: ok.
- `apps/web` typecheck ok; vitest Skills & MCP, host, providers, settings: pass except two tests that fail the same on
  origin/goat2 (`fakeHost.pullRequest.test.ts` forge action list, `ProvidersMode.drag.browser.test.tsx`).
- `check:i18n` 0 missing (9 locales); `check:ratchets` pass (Rust files over 1000 lines 243/250); `check-layers` ok;
  `check-discipline` 0 findings.

NOT RUN: full CI lanes, Windows/Linux hosts, Playwright e2e, a live two-machine Pen 2 run.
ui-screenshot-waived (requested): the remote view needs two linked machines; on a remote machine the page lists its MCP
servers and skills instead of two notice rows, the MCP dialog there locks its text fields with one note line, and Add
server is hidden. The local page is unchanged.
