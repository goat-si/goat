# Lane goat2_p0_secret_boundaries

GOAT 1 catchup rows checked on GOAT 2 (Rust host: `goat2-host-projects`, `goat2-secret-redaction`, `goat2-host-service`,
`goat2-host-assets`). Class C4 (secrets/redaction): full independent review. Each row is proven on GOAT 2 with a failing
test first, or recorded N/A with file:line evidence. Base: `origin/goat2` `18f046018`.

| Row | Source | Verdict | Evidence |
|---|---|---|---|
| R1 | `docs/prd/catchup/P0.md:17` P0-01.5, GOAT 1 #3262 | FIXED (READY) | see R1 |
| R2 | `docs/prd/catchup/P0.md:18` P0-01.6, GOAT 1 #3596 | N/A | see R2 |
| R3 | `docs/prd/catchup/P0.md:21` P0-01.9, GOAT 1 #3917 | N/A (invariant holds) | see R3 |
| R4 | `docs/prd/catchup/P0.md:16` P0-01.4, GOAT 1 #3236 | IN PROGRESS (with R5) | see R4 |
| R5 | `docs/backlog/P1.md:281` hosts send no repositoryIdentity | IN PROGRESS | see R4; the card/project managed worktree root is a later contract-first slice |

## R1 · remote command errors keep raw output (P0-01.5)

Defect present on GOAT 2 at `18f046018`, wider than the GOAT 1 type name (`SshPairingError` has no GOAT 2 twin):

- `crates/goat2-host-service/src/service/fleet_updater.rs` put raw stderr of remote and local commands (runtime update,
  CLI and runtime probes, server status, `ocx sync`, local server update) into `FleetApplyItemResult.error` (UI) and
  `tracing::warn!` (host log), unredacted and unbounded; probe versions and runtime names from stdout reached
  `RuntimeProbeSnapshot` raw.
- `crates/goat2-host-service/src/ssh/host_prepare.rs` `format_exec_failure` built errors from raw stdout/stderr; the failed
  result was redacted at the end (`RunState::fail`) but never bounded; exit-255 transport errors, provider paths and
  probe/health versions were kept without the join code being redacted first.
- `crates/goat2-host-service/src/service/systemd.rs` `ProcessRunner` kept raw stderr in `RunError::Failed`.

Fix: `command_output_detail` / `command_output_text` redact the whole output (join code, `--join` args, PEM keys, the
goat2-secret-redaction rules) and only then keep at most 2 KiB (start and end around a cut marker; 128 bytes for versions
and similar values), at every place such an error or value is built. Exit 255 is classified in `exec_on` inside
`prepare_host`, which knows the join code. Runtime names must be short and plain.

Red first (each failed before its fix): `failure_detail_is_redacted_and_bounded`,
`exec_failure_text_is_redacted_and_bounded_where_it_is_built`, `failed_prepare_result_error_is_redacted_and_bounded`,
`join_code_across_the_cut_leaves_no_fragment`, `provider_paths_and_versions_from_output_are_redacted_and_bounded`,
`probed_runtime_names_and_versions_are_checked`, `failed_command_error_is_redacted_and_bounded`,
`probe_and_health_versions_never_keep_the_join_code`, `exit_255_transport_error_never_keeps_the_join_code`.

Review: R1 CHANGES (3 P1, 1 P2) fixed in `11e9eb508`; R2 CHANGES (2 P1) fixed red-first in `f645b2773` without a third
round (PART1 Merge v4 item 8). GOAT 1 still keeps raw stdout in `SshPairingError` (`packages/ssh/src/errors.ts:38-44` at
`origin/dev`), so this is stricter than v1.

## R2 · capability URLs after session revocation (P0-01.6)

N/A on GOAT 2. GOAT 1 served capability URLs on a bearerless HTTP surface reachable by remote sessions, so a revoked
session kept working URLs until their TTL. On GOAT 2 no revocable principal can use a URL after revocation:

- The host's own HTTP server, which serves `/api/assets` and `/api/attachments/upload` without a bearer, listens on
  127.0.0.1 only (`crates/goat2-host/src/server.rs:1`, port tests `:2583-2640`): only local processes reach it.
- Paired phones reach the same routes only through the phone router, which checks the phone's current Pen Noise identity
  and membership on every request (`crates/goat2-host-ws/src/ws/phone.rs:240-305`). A removed phone's stream is closed
  and it cannot reconnect (`crates/goat2-host/tests/phone_ws.rs:489-503`, `:1058-1067`).
- Mesh peers: a peer's URL (`crates/goat2-host-assets/src/assets/remote.rs:79-119`) is served on the viewer's own loopback
  by reading through a peer session to the owner (`remote.rs:212-216`); the owner checks `PeerAccess::peer_may` on every
  stream (`crates/goat2-host-peer/src/access.rs:252-262`) and `revoke_member` closes open streams (`access.rs:153-160`).
- Outside MCP client tokens (revocable, `crates/goat2-host-kit/src/auth/client_token_store.rs:370`) cannot mint either
  URL: WebSocket tickets are minted only for the UI token (`crates/goat2-host-kit/src/auth/ws_ticket.rs:452-470`), and
  `attachment.prepare_upload` needs the caller's thread card (`crates/goat2-host-core/src/core/mcp_ops.rs:187-209`), which a
  `client:<id>` caller (`mcp_ops.rs:4091-4100`) never has.

If a bearerless non-loopback surface for these routes is ever added, claims must record their issuer first.

## R3 · telemetry opt-in and external auth-file reads (P0-01.9)

N/A: fixed in GOAT 1 (#3915 `1f8b22f5b5`, #3919 `7405f52808`) and the invariant holds on GOAT 2. No crate, Electron app
or web/mobile manifest has an analytics or telemetry sender or SDK (search for posthog, sentry, amplitude, mixpanel,
segment, crashReporter, telemetry endpoints; "telemetry" in Rust is mesh relay counters,
`crates/goat2-host-core/src/control/machine.rs:656`). `packages/v1/shared/src/telemetryId.ts` only hashes ids and sends
nothing. No code reads `~/.claude.json` or `~/.codex/auth.json`; the credential files GOAT 2 reads are provider runtime
files read to run or meter that provider, never for telemetry or identity: Grok usage limits
(`crates/goat2-engine-acp/src/usage_grok.rs:140`, as v1 `usageLimits.ts:141-143`), the MiniMax probe
(`crates/goat2-engine-acp/src/probe_minimax.rs:291`), Codex's per-account home layout
(`crates/goat2-engine-codex/src/home_layout.rs:246`).

## R4 · repository identity (P0-01.4 with P1:281)

GOAT 2 hosts never fill `Project.repository_identity` (`crates/goat2-host-projects/src/projects/commands.rs:211`), so the
GOAT 1 leak (identity built from the insteadOf-rewritten `git remote -v` URL, carrying a credential to every client)
cannot happen yet, and the phone picker falls back to folder names. The fix ports v1's resolver
(`apps/server/src/project/RepositoryIdentityResolver.ts` at `origin/dev`) with the #3236 rule: the identity is built from the
configured `remote.<name>.url`, and every URL in it loses userinfo, query and fragment. In progress.

