# Aside active-thread MCP bridge

> 2026-12-29: how a call finds its thread changed. Each call now names its turn, and decision 4 below no longer holds. See
> [Aside concurrent turns](./2026-12-29-aside-concurrent-turn-identity.md).

## Goal

An Aside turn that GOAT runs on this machine can use Aside's one registered `goat2` MCP server as the calling GOAT
thread, when the person turned that on for the Aside account. Off by default. Nothing is added to Aside's settings and
no token is written to disk.

## Baseline & Audit Evidence

Baseline `5720c5a7152` (2026-12-29). Read from code:

- `crates/goat2-host-mcp/src/mcp/http.rs:22` `auth` resolves every `/mcp` request on its own through `McpHost::grant`.
  The transport keeps no session, so a grant never outlives its request (a `subscriptions/listen` stream checks its
  caller again on a timer).
- `crates/goat2-host-mcp-dispatch/src/core/mcp_ops.rs:643` looks in the per-thread tokens first, then in the client
  token store, which gives `McpGrant::outside_client`.
- `crates/goat2-host-core/src/core/host_tokens.rs:7` `issue_token` makes the per-thread grant at engine start.
  `McpState::revoke_grants` drops it with the session.
- `crates/goat2-host-core/src/core/actor/finish.rs:134` is the only place that takes a running turn out of the actor.
  `ActiveRun` lives exactly as long as the turn, also when the actor is dropped.
- `crates/goat2-host-mcp/src/mcp/remote_mcp_policy.rs:409` builds its own outside-client grant for Remote MCP Connect and
  never calls `McpHost::grant`.
- `crates/goat2-aside-acp/src/state.rs:102` locks one session at a time (`session-<acp_session_id>.lock`), so turns of different
  sessions of one account run together. Corrected 2026-12-29: this entry said that turns are serialized per profile.

## Decisions

1. The registry is `crates/goat2-host-ports/src/mcp/aside_turns.rs`, held by the host's existing MCP state. The lease is a
   value in `ActiveRun`. Dropping it removes the entry, so completion, Stop, failure, a failed log write
   (`actor/session.rs:119`) and a dropped actor all end it.
2. The HTTP auth step asks for the thread's grant only for a request with a loopback `Host` and no proxy header. Remote MCP
   Connect builds its own grants and is refused here as well.
3. The upgrade needs a full-access client token with every standard scope, so the token never holds less than the thread it
   acts as, and the thread keeps its own runtime mode and approvals. A confined API thread is never handed out.
4. Several Aside turns at once (replaced 2026-12-29): the only turn with output was taken for the calling one. That rested on
   the wrong statement above, and gave a call of a silent turn or of an outside conversation to another thread.
5. The grant remembers the lease, the run and the client token. Every use (`mcp_caller`) checks that the turn still runs,
   the token still counts and the setting is still on, because a code cell or a subscription outlives one request.
6. `provider.update` takes `shareActiveThreadMcp` on the machine that has the account. Turning it on always opens an
   approval card for that one change, in full access too. An outside MCP client is refused. While the Vault fence is on, only
   the person's own device can change it (it is not in `OPEN_TO_ALL`).
7. The setting is a key of the existing provider config map, and `ServerProviderEntry.shareActiveThreadMcp` shows its value.
   There is no new client frame.

### Audit of the plan (2026-12-29, independent, claude-opus-5-6)

Two findings changed the plan: decision 5 (a kept grant forgot what allowed it) and the approval card in decision 6 (a
full-access agent could turn the setting on by itself). One was not taken: filing idempotency keys under the client token
instead of the thread. Different threads often use the same short key, and would then get each other's answers.

## Active Branches/SHAs

| Branch | Scope | Tip |
|---|---|---|
| `feat/aside-active-thread-mcp-bridge` | everything here | see the pull request |

## Verification Proofs

Run on macOS on `c01b342b32`, the last commit that changes code, unless a line says otherwise.

| Check | Result |
|---|---|
| `cargo test --locked --no-fail-fast -p goat2-contracts -p goat2-host-ports -p goat2-host-mcp -p goat2-host-engines` | 2976 passed, 0 failed, 1 ignored |
| `cargo test --locked -p goat2-host --test mcp_aside_thread_bridge` | 8 passed |
| `goat2-host` tests `account_health`, `artifacts_mcp`, `board_mcp`, `plan_children`, `mcp_client_tokens`, `provider_accounts_mcp` and the bridge test | 66 passed |
| `cargo test --no-fail-fast` of `goat2-host-core`, `goat2-host-mcp-dispatch`, `goat2-host-control-runtime`, `goat2-host-mcp-catalog`, `goat2-host-api` | 1820 passed, 2 failed, 4 ignored (below) |
| `cargo clippy --locked --all-targets ... -D warnings` for the nine crates above and `goat2-host` | exit 0 |
| `cargo fmt --all -- --check`, `node scripts/check-discipline.ts origin/goat2 HEAD`, `pnpm check:ratchets` | exit 0, 0 findings, no ratchet over its ceiling |
| `pnpm --filter @goat2/web typecheck`, `pnpm check:i18n`, `AsideDetailsFields.test.tsx` (10 tests), on `0fb1847348` | exit 0 |
| `crates/goat2-host-core/src` net lines, `.dSYM` bundles | -1, 0 |

Failures seen, and why they are not from this change:

- `thread_groups::tests::force_stop_answers_when_the_engine_never_stops` fails now and then. Run alone five times it failed
  once here and once on the base `5720c5a7152`.
- `tui_tests::claude_tui_hands_off_a_private_instance_and_releases_it_on_exit` failed with `TMPDIR` under the home folder and
  passes with the default one.
- With the default macOS `TMPDIR` (`/var/folders`), 27 tests of these crates and 4 of `goat2-host` fail, because projects refuse a
  workspace root under `/var`. They pass with `TMPDIR` in the scratch folder, which the two wider runs above used.
- `stdio_pool::tests::timed_out_request_...` (an 80 ms limit) failed once on a loaded machine, then passed in the full run
  and five times alone.

NOT RUN: a real Aside turn against a packaged app. The tests use a fake Aside engine and real HTTP.
NOT RUN: the full workspace suite, Linux and Windows.
NOT RUN: the independent review of the finished code. The coordinator runs it on the pushed head.

## Open Gaps

- Closed 2026-12-29: any full-access MCP client on the computer got the thread during the turn. A call now has to name the turn.
- An SSH or raw TCP tunnel that keeps the loopback `Host` and adds no header looks local.
- A call retried with the same `clientRequestId` across the start or end of a turn comes from another caller, so it is a new
  call.
- Tools only for outside clients (`mailbox.register`, `mailbox.read`, `mailbox.wait`, `thread.replies_inbox`) are refused
  while the client acts as the thread, as they are for any thread.
- `shareActiveThreadMcp` cannot be changed on another machine through `provider.update`. Settings can.

## Addendum (2026-12-29): Default `shareActiveThreadMcp` to ON

Per direct owner instruction (JUN, 2026-12-29), `shareActiveThreadMcp` for Aside accounts is changed from off-by-default
to **ON-by-default** (explicit `"false"` to opt out):

- **Baseline:** `52ab93e2ca` (`origin/goat2`).
- **Branch:** `fix/aside-share-active-thread-default-on`.
- **Behavior change:**
  - `crates/goat2-host-engines/src/providers/settings.rs`: `shares_active_thread_mcp("aside", config)` returns `true` when
    `ASIDE_SHARE_ACTIVE_THREAD_MCP` is absent or equals `"true"` (case-insensitive trimmed), and fails closed (`false`)
    when set to `"false"` or any malformed string. Always `false` for non-Aside drivers. In `apply_config`, a `None` or
    empty/whitespace patch for `shareActiveThreadMcp` on `driver == "aside"` persists `"false"` instead of deleting the
    key, so older Web/Home clients (`v0.1.2-nightly.20261229.1`, `v0.1.2` Stable) that send `null` on toggle-off still
    turn sharing off against a new host.
  - `crates/goat2-host-engines/src/providers/entries.rs`: excludes `ASIDE_SHARE_ACTIVE_THREAD_MCP` from the raw `"true"`
    pass and inserts it into `ServerProviderEntry.config` iff `shares_active_thread_mcp(&instance.driver, &instance.config)`
    is `true` (mirroring `USE_SYSTEM_LOGIN`), keeping `entry.config.contains("shareActiveThreadMcp") == entry.share_active_thread_mcp`
    consistent before the key is ever saved.
  - `crates/goat2-host-control-runtime/src/control/provider.rs`: `patch_own_instance` writes `"false"` instead of `None`
    when `provider.update { shareActiveThreadMcp: false }` is called, so turning it off persists and does not silently
    revert to default-ON.
  - `apps/web/src/providers/AsideDetailsFields.tsx`: toggling off sends `"false"` instead of `null`.
  - Mobile apps (`apps/mobile-ios/`, `apps/mobile-android/`) require no code edits because they read
    `entry.shareActiveThreadMcp` directly from the host.
- **Unchanged security boundaries:**
  - `crates/goat2-host-ports/src/mcp/aside_turns.rs` (`is_unrestricted`: `FullAccess` + all 18 `AUTH_STANDARD_CLIENT_SCOPES`)
    is untouched.
  - The explicit human approval gate for `provider.update { shareActiveThreadMcp: true }` (even in full access) is
    untouched.
  - Zero edits in `crates/goat2-host-core/src`, `crates/goat2-aside-acp/`, `apps/mobile-ios/`, or `apps/mobile-android/`.
- **Docs & catalog sync:** Updated `docs/DECISIONS.md` and `crates/goat2-host-mcp-catalog/src/catalog/control.json`
  (`provider.update` guide and `shareActiveThreadMcp` property description) to document ON-by-default and explicit
  `"false"` / legacy `null` opt-out.
- **Release note (upgrade behavior):** Users who previously turned off `shareActiveThreadMcp` on an older build may see
  it ON after updating, because the previous implementation deleted the config key on toggle-off and cannot be
  distinguished from an unset default. Toggling it off again persists `"false"` (including from older Web/Home clients
  sending `null`).

### Verification Proofs (default-ON addendum)

Red -> green verified before implementation:
- `aside_shares_active_thread_by_default_and_fails_closed_on_false_or_invalid` failed on baseline (`0 passed; 1 failed`), then passed after edits; also failed on legacy `null` assertion before updating `apply_config` (`left: None, right: Some("false")`), then passed after.
- `AsideDetailsFields.test.tsx` toggle-off assertion failed on baseline (expected `"false"`, received `null`), then passed after edits.

Fresh post-edit checks (macOS):

| Check | Result |
|---|---|
| `cargo fmt --all -- --check` | exit 0 |
| `cargo clippy --locked --all-targets -p goat2-host-engines -p goat2-host-control-runtime -p goat2-host-mcp-catalog -p goat2-host -- -D warnings` | exit 0 |
| `RUST_TEST_THREADS=4 cargo test --locked -p goat2-host-engines` | 533 passed (525 unit + 8 integration), 0 failed |
| `RUST_TEST_THREADS=4 cargo test --locked -p goat2-host-control-runtime` | 17 passed, 0 failed |
| `RUST_TEST_THREADS=4 cargo test --locked -p goat2-host-mcp-catalog` | 45 passed (39 unit + 6 integration), 0 failed |
| `RUST_TEST_THREADS=4 cargo test --locked -p goat2-host --test mcp_aside_thread_bridge --test provider_accounts_mcp` | 18 passed (9 + 9), 0 failed |
| `pnpm --filter @goat2/web typecheck` | exit 0 |
| `pnpm --filter @goat2/web exec vitest run src/providers/AsideDetailsFields.test.tsx` | 15 passed, 0 failed |
| `pnpm check:ratchets` | exit 0 (0 regressions) |
| `python3 scripts/check-layers.py --manifests` | ok, 80 crates, 0 without a layer, 0 layer violations |
| `.dSYM` bundles (`target/debug/deps/*.dSYM`) | 0 |

NOT RUN: full workspace `cargo test`, Linux/Windows CI (covered by GitHub PR checks), live packaged Aside turn.

### Cross-Model Pre-PR Review (Round 1, 2026-12-29, `anthropic/claude-opus-5-6`)

- **Reviewed code HEAD:** `8810e2b1ef` (base `52ab93e2ca`)
- **Verdict:** `APPROVE` (0 P0, 0 P1, 3 P2, 3 P3)
- **Confirmed:** `aside_turns.rs` (`is_unrestricted`) untouched; `provider.update { shareActiveThreadMcp: true }` approval gate intact even in full access; fail-closed on malformed strings and non-Aside drivers; `entries.rs` config/bool parity; explicit `"false"` persistence in `provider.rs` and `AsideDetailsFields.tsx`; zero edits in excluded paths.
- **Fix-forward notes (P2/P3):**
  - P2-1: `provider.add` for a new Aside instance leaves `shareActiveThreadMcp` unset (default-ON); owner/parity review to confirm whether agent-added Aside accounts should default ON or save `"false"`.
  - P2-2 (**resolved in parity round**): `apply_config` now persists `"false"` on `None`/empty for Aside's `shareActiveThreadMcp`, so older Nightly/Stable Home clients sending `null` on toggle-off still turn sharing off on a new host.
  - P2-3 (**resolved in parity round**): Updated `docs/DECISIONS.md` and `crates/goat2-host-mcp-catalog/src/catalog/control.json` to match ON-by-default.
  - P3-1..3: Corrupt non-string JSON resets accounts file to defaults; disk reopen / fence / `entries.rs` malformed-string tests; `mcp/docs.rs` default wording.

### Parity Sync with PR #7863 (`feat/aside-concurrent-turn-mcp-identity` @ `686b920f04`)

- Forward-merged `origin/feat/aside-concurrent-turn-mcp-identity` (`686b920f046d61fdafea39ae9cb67b6f04d6ed5b`) cleanly onto `fix/aside-share-active-thread-default-on`.
- Aligned `crates/goat2-host/tests/mcp_aside_thread_bridge.rs` (default-ON, explicit `"false"`, legacy `null`, and `only_a_person_turns_it_on`) and `crates/goat2-host/tests/mcp_aside_thread_bridge/listing.rs` with `goatTurn` dispatch, and added `default_on_without_goat_turn_stays_outside_client` proving that even with `shareActiveThreadMcp` ON by default, omitting `goatTurn` never grants thread permissions.
- Updated `docs/DECISIONS.md` and `crates/goat2-host-mcp-catalog/src/catalog/control.json` to specify that only local full-access MCP calls carrying a valid `goatTurn` for a running turn act as that thread (while preserving `#7863`'s 9-language `shareThreadHint` updates and `#7826`'s default-ON + explicit `"false"` / legacy `null` opt-out semantics).
