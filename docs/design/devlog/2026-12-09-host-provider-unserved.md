# 2026-12-09 host provider UNSERVED methods (Part 2)

Branch `goat2_part2-host-provider-unserved` from `origin/goat2` 989a6c43d7.

## Audit (P)

`apps/web/src/providers/hostProviderPort.ts` refuses four v1 methods with
`ProviderLifecycleUnsupportedError`. On 989a6c43d7 none has a ClientFrame, a CommandValue field or a
host handler (`rg update_provider|uninstall_acp|provider_install_remove|provider_auth_complete crates` is empty).
All four are real gaps.

| v1 method (GOAT 1 916b5ccc1b) | GOAT 1 behaviour | GOAT 2 pieces already there |
|---|---|---|
| `server.updateProvider` | `providerMaintenanceRunner.updateProvider`: runs the provider's update command; refuses "This provider does not support one-click updates." without one | install recipes (`install_recipes.rs`) always take the latest release |
| `server.uninstallAcpRegistryManagedBinary` | `AcpRegistryCatalog.uninstallManagedBinary`: removes a registry agent's downloaded binary unless an instance still uses it or it was prepared < 30 s ago | `AcpRegistryCatalog::uninstall_managed_binary` (engine-acp, tested, unwired) |
| `providerInstall.remove` | `ProviderInstallation.remove`: removes a GOAT-managed CLI install, never a configured binary path | nothing reports `canRemove`; `npm_prefix_of` proves an npm global install of a recipe package |
| `providerAuth.complete` | Codex/Antigravity: paste the browser's redirect URL to finish a browser sign-in whose loopback callback the browser could not reach | Codex ChatGPT login runs Codex's own loopback login server; `acceptsCallback` is never set |

## Design

Contracts: four ClientFrames (`update_provider`, `uninstall_acp_registry_managed_binary`, `provider_install_remove`,
`provider_auth_complete`), each with `reqId`, `clientRequestId`, optional `machine`; CommandValue gains
`registryUninstall` (`{agentId, removed}`). `provider_auth_complete.callbackUrl` (<= 16384) holds an auth code:
never logged or stored, like `provider_auth_respond`. Fixtures for each frame and the new value.

Engine API: `EngineFactory::auth_complete(target, flow_id, callback_url)`, default Unsupported.
Codex: the ChatGPT browser interaction says `acceptsCallback: true`; `auth_complete` checks the pasted URL against the
flow's `redirect_uri` (http, loopback host, same port and path) and `state` (exactly one, equal), one `code`, no
`error`, then sends it once as an HTTP GET to Codex's login server on 127.0.0.1. Codex then finishes the login as if
the browser had reached it (login-completed notification, verifying, succeeded).

Host providers (goat2-host-engines): `update_provider` = the recipe install of an installed CLI (refused as
not_available with GOAT 1's sentence when there is no recipe, invalid when not installed); `install_remove` =
`npm uninstall -g --prefix <prefix> <package>` only for a CLI provably in an npm global install of its recipe
package, refused otherwise and while an install runs; idle entries of such CLIs report `install.canRemove: true`;
`auth_complete` = same running-flow checks as `auth_respond`. ACP: `RegistrySource::uninstall_managed_binary`
passes every synced instance's settings.

host-core (net <= 0): the provider setup arms move into one `Providers::run_setup_command` in goat2-host-engines;
core keeps one delegating arm, logout and the ACP arm. Routing: the four frames join part 7, the command-lock names,
the peer `UiProviderFlow` allowlist (remote machines) and the phone LocalUiOnly list.

Web: `hostProviderPort.ts` drops the UNSERVED capability table, error class and branches and maps the four methods
to commands (v1 results: update -> `{providers}`, uninstall -> `{agentId, removed}`, remove -> installState,
complete -> authState). ProviderDetail: "Update CLI" calls `server.updateProvider`; no recipe -> a plain note, no
dead button; "Remove CLI" enabled when `install.canRemove`; deleting a registry agent instance also asks the host to
uninstall its downloaded binary (GOAT 1); a browser sign-in with `acceptsCallback` shows a paste field and Finish.

## Verification plan (C)

Red first: contracts roundtrip fixtures, host-engines tests for the three provider methods, codex auth_complete
validation test, Web hostProviderPort tests. Gates: cargo test -p goat2-contracts and touched crates, clippy
--no-deps -D warnings, fmt, check --workspace --all-targets, pnpm -r typecheck, targeted vitest, check:i18n,
check:ratchets, v1-lift --check, check-discipline, host-core net line count.

## A-Gate (round 1)

`codex / xai/grok-4.7 / xhigh` (as the brief asks) failed at once: the provider answered HTTP 402 "Grok Build usage
balance exhausted". Re-run on `codex / gpt-6.1-terra / xhigh` (AGENTS.md default reviewer): FAIL, three P1s, all taken:

1. The pasted address holds the sign-in code: `provider_auth_complete` is a secret in the dedupe cache
   (`core/commands/dedupe.rs`, digest only), and its contract field is `SignInCallbackUrl`, whose `Debug` is redacted.
2. npm layout alone does not prove GOAT made an install. Changed: an npm recipe install this host runs reports
   `source: managed` with its executable on success, and the host records that npm prefix per driver
   (`provider-managed-installs.json`, `providers/lifecycle.rs`). Remove runs only while the check finds the CLI in that
   recorded prefix, never with a configured `binaryPath`, never during an install; vendor-script installs are never removed.
3. Remote routing: the four frames are provider steps on every peer helper (`ALLOWED_PROVIDER_FLOW_TYPES`,
   `is_provider_flow_frame`, machine get/clear, request-id scoping), the host-ws forwarding list and the client's
   `REMOTE_PROVIDER_FLOW_COMMAND_TYPES` gate. An older peer refuses them in its closed deserializer.

The reviewer could not read Codex's login server; checked here against `codex-rs/login/src/server.rs` (openai/codex main,
2026-12-09): it binds 127.0.0.1, its `redirect_uri` is `http://127.0.0.1:<port>/auth/callback`, a good callback redirects to
its local `/success` (which ends the server) or to a hosted page, and ChatGPT may append a suffix to `state` that Codex
strips. GOAT sends the checked address once to 127.0.0.1 on that port, follows one same-server redirect, and accepts a
`state` that starts with the sign-in's (Codex checks the rest).

Fix-forward found on the way: `screen_tab_favicon` and `surface_icon_url` (#4915) had no contract fixtures, so
`roundtrip inventory_covers_all_tags` was red on 989a6c43d7; ProviderDetail's errored-Antigravity test expected the
behaviour #4898 removed.

## C-Gate (round 2, the last allowed)

`xai/grok-4.7` again answered HTTP 402 (usage balance exhausted); `gpt-6.1-terra / xhigh` reviewed 475f39d21b: FAIL, four
P1s, all fixed:

1. Ownership by update: an install is marked GOAT's only when it is fresh (no repair prefix, and the search found no copy
   of the CLI before it ran, `install_recipes.rs` `Run::go`); a later non-managed install keeps an existing record instead
   of dropping it.
2. Other instances' programs: removal refuses when any instance's `binaryPath` (its path or what it resolves to) is in
   the package folder or is one of its `prefix/bin` links (`lifecycle.rs` `uses_package`, GOAT 1
   `providerInstallation.ts:234-252`).
3. Install/remove race: one admission gate per driver; removal checks, marks the driver as being removed and holds that
   until it ends; `install_start` (and so `update_provider`) takes the same gate and is refused while a removal runs.
4. v1 update input: without `instanceId` the Web updates the driver's default instance (`provider`); a `targetVersion`
   is refused with a sentence before anything is sent (the vendor installer only installs the latest release).

GOAT 1 also completes Antigravity sign-ins with a pasted address; GOAT 2's Antigravity flow already takes the pasted
callback page itself (`goat2-engine-acp` `antigravity_auth.rs` `login_code_or_callback_page`), so only Codex needed it.

NOT RUN: a test of the fresh-install rule through a real recipe run (it reads the host's PATH and HOME, which tests
cannot change safely in parallel); covered by review and the lifecycle unit tests. NOT RUN: a real Codex ChatGPT
sign-in with a pasted address (needs an account); the callback delivery runs against a stand-in login server in
`goat2-engine-codex/tests/auth.rs`.
