# Core connectors domain for Connect Apps (Cycle 1C)

## Goal

iOS, Android and later Web read one Connect Apps view model from the Rust core. It joins the host's catalog, installed
connectors and channels, and says for each app which state it is in and which actions will work. It returns codes and
parameters only. Each app translates them.

Out of scope: `crates/goat2-contracts`, `crates/goat2-host-*`, `feed_projection`, `ingest/parser.rs`, `apps/web`,
`apps/mobile*`.

## Baseline & Audit Evidence

Baseline `e23388f9f145b5f16a7e276c1a00195000e74547` (`origin/goat2`, 2026-12-23). Inferred from reading code there:

| Fact | Evidence |
|---|---|
| A paired phone has no install, uninstall or restart route | `crates/goat2-host-ws/src/connectors_http.rs:160` |
| Sign-in needs an enabled HTTP server entry, so it fails for an app that is turned off | `crates/goat2-host-mcp/src/oauth/flow.rs:280` (`enabled_http_url`) |
| A failed check after the first sign-in sets `health = degraded` and leaves `onboardingState = needs_auth`. After a later sign-in the state stays `connected` | `crates/goat2-host-connectors/src/lib.rs:309` |
| `onboardingState = disabled` is written only when a person declines an install | `crates/goat2-host-connectors/src/service_approvals.rs:491` |
| `healthDetail` of a fresh install is the catalog guidance note, so it is no proof of an error | `crates/goat2-host-connectors/src/service_approvals.rs:286` |
| Signing out one of several accounts leaves the connector connected | `crates/goat2-host-connectors/src/lib.rs:328` |
| Re-consent needs the state `needs_reconsent` and the exact `surfaceHash` | `crates/goat2-host-connectors/src/registry.rs:213` |
| No code writes `auth_in_progress`, `verifying`, `draft` or `expired` today, and no snapshot says "cancelled" | plan audit, 2026-12-23 |
| Apple Apps stays `installing` with `healthy` after an install, because the check accepts HTTP servers only | `crates/goat2-host-connectors/src/service_approvals.rs:263`, `crates/goat2-host-mcp/src/oauth/gateway.rs:239` |
| An approved local program gets `needs_auth` although it has no sign-in | `crates/goat2-host-connectors/src/service_approvals.rs:478` |
| An install preview lives in memory and expires, so a pending record can outlast it | `crates/goat2-host-connectors/src/provenance.rs:417` |

## Plan

Class C3 with a public FFI contract, so the change gets an independent review. Loop shape: satisfy the specification, one
work phase. Done when every check in "Verification Proofs" passes and the review has no open P0 or P1.

### Files

| File | Content |
|---|---|
| `crates/goat2-client-core/src/domains/mod.rs` | `pub mod connectors;` |
| `.../domains/connectors/mod.rs` | Entry point `project_connect_apps`, errors, exports |
| `.../domains/connectors/wire.rs` | Tolerant snapshot reader |
| `.../domains/connectors/query.rs` | Query reader |
| `.../domains/connectors/types.rs` | Output types |
| `.../domains/connectors/google.rs` | Consent rule for Google data and AI models |
| `.../domains/connectors/state.rs` | State rules |
| `.../domains/connectors/actions.rs` | Actions and client setup |
| `.../domains/connectors/taxonomy.rs` | Topic and capability codes for known catalog IDs |
| `.../domains/connectors/project.rs` | Join, counts, filters, sections |
| `.../domains/connectors/tests.rs` | Unit tests |
| `crates/goat2-client-core/tests/connect_apps_golden.rs`, `tests/fixtures/connect_apps_projection.json` | Shared golden cases |
| `crates/goat2-client-ffi/src/domains_parity_ffi/connectors.rs`, `domains_parity_ffi.rs` | `project_connect_apps_json` |

### State, first match wins (installed connector)

1. `pending_approval` gives `pending_approval`.
2. `failed` gives `failed` (`install_failed`). `disabled` gives `not_connected` (`install_declined`). `expired` gives
   `needs_reauth` (`session_expired`).
3. State or health `needs_reconsent` gives `needs_reconsent`, unless every listed account is signed out. Then rule 5 applies.
4. An app that is on and in `auth_in_progress`, `verifying`, or with OAuth `draft` or `installing`, is `connecting`.
5. An OAuth app that asks for sign-in is `needs_reauth` (`signed_out`) if it has worked before, and `not_connected`
   (`sign_in_required`) if it has not. A signed-in account whose check failed is rule 7.
6. `enabled = false` gives `not_connected` (`turned_off`).
7. Health `degraded`, `refused` or `unreachable` gives `failed`.
8. An app without sign-in that the host has not verified is `not_connected` (`not_verified`).
9. `connected` with `healthy` gives `connected`. Anything else is `not_connected` (`stopped` or `unknown`).

An app that is not installed is `not_connected` (`not_installed`), or `pending_approval` when an install preview waits.
A channel is `connected` or `not_connected` (`channel_not_connected`).

The app passes what only it knows as `localStates` (`connecting`, `cancelled`, `failed`). It never replaces `connected`,
`pending_approval` or `needs_reconsent`.

### Actions

| Action | Emitted when | What the app calls |
|---|---|---|
| `connect` | Not installed, `phoneCanInstallCatalog`, OAuth, no own client needed | install, then `oauth/login` |
| `install` | Same, for an app without sign-in | install |
| `add_on_computer` | Not installed, and no phone install or a local program such as Apple Apps | nothing, it explains |
| `set_up_client` | Own client ID not proven, and either installed and on, or installable from the phone | `vault-secret`, install if `installFirst`, then `oauth/login` |
| `change_client` | Own client ID is saved, and the app is not connected | as `set_up_client`, with a new ID |
| `sign_in` | Installed and on, with OAuth. It comes first when the host's record asks for it, and after `sign_out` for a connected app | `oauth/login` with that account's ID |
| `paste_callback` | This app started a sign-in (`localStates`) | `oauth/complete` |
| `sign_out` | Connected, awaiting consent, or off or failed with a signed-in account | `oauth/revoke`. Without an account ID it signs out all |
| `enable`, `disable` | By `enabled`, never for a pending, failed or declined install | `update` |
| `review_approval` | A matching install preview exists | `approvals/approve` |
| `review_consent` | State `needs_reconsent` and a surface hash | `update` |
| `remove` | Catalog app that the phone may install | uninstall |
| `manage_on_computer` | No phone route fixes it | nothing, it explains |
| `open_channel` | Slack, Discord, Telegram | nothing, it navigates |

A failed or declined install can be installed again, because the host replaces the record. When the computer is offline
every list of actions is empty.

### Counts, lists and search

- `phoneCanInstallCatalog` comes from the snapshot. Anything other than `true` counts as false.
- `connectedCount` is connected and healthy connectors plus channels the host reports as connected.
  GitHub is no app since 2026-12-24 ([entry](2026-12-24-github-is-not-a-connector.md)).
- `needsReauthCount` counts each app once, from host facts. A new install that waits for its first sign-in counts. A working
  app with one signed-out account counts and stays `connected`.
- Topic comes from the host. Older hosts send none, so known catalog IDs have a default and everything else is `other`.
- A category appears only with at least one app. No password-manager code exists.
- Recommended uses `recommendedIds` without installed apps. If nothing is left it takes featured apps, then other apps that
  are not installed, six at most.
- Search ignores case. Every word has to appear in the name, ID, topic, a capability code or a tool the app has shown.

### Fields added while the work ran

The launching thread relayed these from the host and Web lanes on 2026-12-23. The host contract did not have them at the
baseline. All are optional and absent on older hosts.

| Snapshot field | Rule in the core |
|---|---|
| `googleAiTransfer` | Consent rule for the computer. Missing, unknown or `none` becomes `personal_plan_confirm`. `commercial_or_api_confirm` and `local_only` count only with `providerId` and `planTier`. `free_gemini_blocked` always stands, and so does any other policy that ends in `_blocked` |
| `googleAiTransferPerBot` | Used when the query names a `botId`. A bot without an entry follows the computer. An entry that cannot be read becomes `personal_plan_confirm`, or `free_gemini_blocked` when the computer is blocked. All of them are returned, with `googleAiTransferUnlistedBot` for every other bot |
| `googleAiTransferPerProvider` | Returned by key under the same rules. `googleAiTransferUnlistedProvider` is the rule for every other provider |
| `canAttestPaidGeminiKey`, `paidGeminiKeyAttested` | The first is true only while the policy is `free_gemini_blocked`. Neither changes the policy |
| `catalog[].managedOauthClient` | GOAT's own client signs the app in, so no setup is needed |
| `catalog[].unavailableReason` | Any value closes the app. It is never recommended and offers no connect, install, computer hint, setup or sign-in, installed or not. A value this version does not know gives the reason `unknown` |
| `ownClientIds` | Connector IDs with a saved client ID, so no setup is needed |
| `reviewTools` | Returned with `needs_reconsent` |

`requiresGoogleAiTransferConsent` is true for the six Google Workspace apps in every state, and for a custom server that points
at one of their hosts. `googleAiTransferPolicy` says which consent it is, and is `none` for every other app.

Later changes to these rules are in [2026-12-23-core-b28-connectors-tabs-pen-fixes.md](./2026-12-23-core-b28-connectors-tabs-pen-fixes.md).

## Decisions

- The `cxc` command is not installed on this machine, so phase state and transition records could not be written. The
  phases ran by hand and this entry is their record.
- The separate architect consultation was left out. The plan has one independent audit and the change has a final review.
- The plan audit returned GO-WITH-FIXES with six blockers. All six are in the rules above and in the golden cases
  (`hostEdgeCases`), with one limit. An app the host calls connected and that lists no account stays connected, because a
  server that needs no sign-in looks the same.
- An app without a sign-in is left out of `needsReauthCount` even when the host sends `needs_auth`. It would light the dot with no
  way to clear it.

- Review round 1 (independent, read-only, at `d304d7d096`) returned one P1 and five P2 findings. The P1 was that a connected app
  offered no new sign-in, although the host keeps an expired session only in its token store
  (`crates/goat2-host-mcp/src/oauth/flow.rs:836`). All were fixed test first, except one part. Apps that register themselves
  (Notion, Linear and others) still offer no own client ID, because they do not need one.
- Review round 2 (at `c39b67a98a`) returned PASS with no P0 or P1. Its two P2 findings and four smaller ones were fixed test first
  afterwards. The rule for installed apps that are closed came from the launching thread after that. No reviewer has read
  these later changes, because two rounds are the limit.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_core_apps_hub_connectors` | Core-AppsHub-ConnectorsDomain | this entry | code `b45856159676cd14e3d858a8c926236ae8e7c5be` (2026-12-23), then this entry only |

## Verification Proofs

Observed on 2026-12-23 at `b458561596`, on Linux:

| Command | Result |
|---|---|
| `cargo fmt --check` | exit 0 |
| `cargo clippy -j 1 -p goat2-client-core -p goat2-client-ffi --all-targets -- -D warnings` | exit 0 |
| `cargo test -j 1 -p goat2-client-core -p goat2-client-ffi --no-fail-fast` | exit 0, 1,440 passed, 0 failed, 0 ignored |
| `node scripts/check-discipline.ts` | 0 findings |

- Observed earlier on this branch: `scripts/check-layers.py` and `scripts/check-client-parity-pairs.ts` had no findings, and the
  built library exports `project_connect_apps_json`.
- Tests came first. The golden test did not compile before the module existed. The consent cases, the review fixes and the
  closed app rule each failed before their code was written.
- Six deliberate faults were put in at `671bff8dc8`: install flag, connected count, plan proof, empty categories, sign-in dot
  and an action for an app that is off. The tests failed with them in, and the faults were removed.
- NOT RUN: `pnpm check:ratchets`, because Node packages are not installed in this worktree.
- NOT RUN: Swift or Kotlin calling the new function, a live host, a device, and CI.
- `scripts/disk-preflight.sh` exits 1 on this machine because kache and the OpenSSL headers are missing. Free space was 233 GB.
  These two crates build without both, so the builds went ahead.

## Open Gaps

1. The host keeps an expired session only in its token store (`crates/goat2-host-mcp/src/oauth/flow.rs:836`). Until it copies that
   into the snapshot, such an app shows as connected, counts as connected and lights no dot. Owner: host lane (H3).
2. The fields in "Fields added while the work ran" are not in `crates/goat2-contracts` at this base. The contract test ignores
   unknown fields, so a different spelling on the host would not fail here. Compare the names when the host change lands.
3. The changes after review round 2 have no second reader.
4. An app that is off and waits for a sign-in keeps the dot on.
5. An install preview for an app that already works is not returned. Clients read `pendingApprovals` for that.
6. An app that registers itself offers no own client ID if the provider refuses the registration.
7. Swift, Kotlin and Web still use their own state rules until their lanes adopt this function.
