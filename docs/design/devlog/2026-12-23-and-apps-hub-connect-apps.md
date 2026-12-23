# Android Connect apps (앱 연결) and the compact Bots header, Cycle 1A

- Lane: `AND-AppsHub-ConnectApps`, branch `goat2_android_apps_hub_connect_apps`
- Base: `841d9ee630` (`pr/android-native-beta25`)
- Class: C3 for the screen and header, C4 for the sign-in client and the Google consent

## Goal

A person opens one screen from Settings or from the Bots tab, sees what each app lets a bot do, and connects it. Every button does what
it says. An app this phone cannot install says so.

## Plan

| Part | Files | Proof |
|---|---|---|
| Parse `catalog` and the newer optional fields (N1) | `LiveSettingsSuiteParsers.kt`, `SettingsConnectorModels.kt`, `ConnectorDetails.kt` | `ConnectAppsProjectionTest` |
| One set of rules for states, actions, counts, sections and search | `connectapps/ConnectAppsProjection.kt` | `ConnectAppsProjectionTest` |
| Calls and order of steps, with the Google consent | `connectapps/ConnectAppsController.kt`, `ConnectAppsSource.kt` | `ConnectAppsControllerTest` |
| Screen, app page, client setup, consent | `connectapps/*.kt` | `ConnectAppsScreenTest` |
| Secret slot (N4) and guided Google setup (N5) | `SettingsAutomationConnectorsScreen.kt`, `connectapps/OwnClientSetup.kt` | `ConnectorsPageGoogleClientTest` |
| App drawings | `provideraccounts/ConnectorBrandMarks.kt`, `SettingsBrandIcons.kt` | `everyCatalogAppHasADrawingOfItsOwn` |
| Bots header on one row, lower entry | `BotsTabHeader.kt`, `MachinePill.kt`, `WorkspaceShell.kt`, `BotsScreen.kt` | `BotsHeaderLayoutTest` |

## State rules

| State | From the computer | Button |
|---|---|---|
| Not connected | Absent from `connectors`, or `needs_auth` with no account | Connect, Sign in, or the words "Add on computer" |
| Connecting | `installing`, `auth_in_progress`, `verifying`, or a sign-in this phone opened | none |
| Connected | `connected` and healthy | none, the row opens the app |
| Sign in again | `expired`, `accounts[].needsSignIn`, or `health = needs_auth` after a setup that was finished | Sign in again |
| Failed | `failed`, or `degraded`, `refused`, `unreachable`, `stopped` | Retry |
| Cancelled | Only on this phone, from the callback result | Retry |
| Pending approval | `pending_approval` or an `install_preview` in `pendingApprovals` | Review |
| Needs re-consent | `needs_reconsent` in state or health | Review |

The count is apps in Connected, channels included. The dot shows for Sign in again only.

## Decisions

- `ConnectAppsProjector` is the seam for the Rust core. It takes typed input and returns names, states and ids without display text.
- `needs_auth` alone cannot tell a new app from a signed-out one. An account in the record can, so that is the rule.
- Disconnect signs out and then turns the app off. Signing out alone leaves the app asking for a sign-in.
- The only secret slots that can be entered are `oauth_client_id` and `oauth_client_secret`. The free text slot is gone.
- A computer that sends no `topic`, `featured` or `recommendedIds` gets a small built-in list by app id. Sent values always win.
- `phoneCanInstallCatalog` missing means false. Mac apps stay "Add on computer" even when it is true.
- Google sign-in mode is one value, `ConnectSignInMode`. `authMode` other than `oauth_byo_client_id`, or the additive
  `managedOauthClient: true` on a catalog entry (name agreed with the host and web lanes), turns the guided setup into one tap.
- Google consent (policy and host contract from GOAT2GOAT, 2026-12-23). Every way to a Google sign-in passes one gate in the controller, and the
  older service path to a Google sign-in refuses. A yes belongs to one fingerprint of provider, account and plan. It is asked again for each new
  connection and whenever the fingerprint changes. The computer's ruling wins, in the order bot, provider, general. Without one the phone reads the
  provider list, and a plan it cannot tell counts as a personal one.
  - `personal_plan_confirm`: empty box, button off until it is ticked. `commercial_or_api_confirm`: a plain yes. `local_only`: no question.
  - `free_gemini_blocked`: never connects. The words follow `reason`. Only `gemini_api_key_unverified_billing` with `canAttestPaidGeminiKey` offers
    the statement about a paid key, and the question about the transfer still follows.
  - The yes goes to `POST /api/connectors/google-ai-transfer/consent` before the browser opens. Since Beta .27 any refusal, 404, 405 and 501 included, stops the
    sign-in ([release gate](./2026-12-24-android-beta27-ship.md#google-release-gate)).
  - `accountId` is never read, so it cannot reach the screen.
- An app with `unavailableReason` shows "Not available yet" and offers nothing. For a catalog without any newer field, Figma and Apple Apps count as
  unavailable too.
- Bots header (owner, 2026-12-23): `[account] [● 20/21 ⌄] [search] [plug] [+]`. A chosen computer shows its name instead of the count. The
  search row opens from the button as on Threads.

## PABCD record

The `cxc` command is not installed on this machine, so there is no FSM ledger. This file is the record.

- P: this plan, from `AUDIT_BOT_HOME_AND_APPS_HUB.md` sections 2, 5 and 6 and the owner's later answers.
- A: checked against the host code before building. Slots `crates/goat2-host-mcp/src/oauth/flow.rs`, install record
  `crates/goat2-host-connectors/src/service_approvals.rs`, sign-out `crates/goat2-host-connectors/src/lib.rs`, phone routes
  `crates/goat2-host-ws/src/connectors_http.rs`.
- B, C, D: see Result.

## Result

- Red first: on the old page both cases of `ConnectorsPageGoogleClientTest` failed, because it offered the free text "Set secret" slot.
- Full `:app:testPreviewDebugUnitTest` with JDK 17 at `6829710667`: 4649 tests, 0 failed, 13 skipped. The isolated Compose task it runs with: 678 tests, 0 failed, 1 skipped. The skipped ones are not from this lane.
- Android ratchets 0/0. `check-discipline` against the base: 0 findings.
- Independent review (`anthropic/claude-opus-5-6`, high). Round 1 at `f054b0acb5`: 2 P0 and 5 P1, all fixed with a test each. Round 2 at `fa7b6238d0`: PASS, 0 P0/P1. Its
  three P2 and two of its P3 were fixed afterwards in `6829710667`, which no reviewer has read.

### Header, measured

Touch targets are 48 dp, nothing overlaps, and every button stays on screen at 360 and 412 dp for font scales 1.0, 1.3, 1.5 and 2.0.

| Width | Font scale | `20/21` | "Mac Studio" | Long Korean name |
|---|---|---|---|---|
| 360 dp | 1.0 | 37.5 dp, whole | 71.5 dp, whole | 74 dp, shortened |
| 360 dp | 1.5 | 58.5 dp, whole | 74 dp, shortened | 74 dp, shortened |
| 412 dp | 1.0 | 37.5 dp, whole | 71.5 dp, whole | 126 dp, shortened |
| 412 dp | 1.5 | 58.5 dp, whole | 112 dp, whole | 126 dp, shortened |

The count is whole at 2.0 too (70.5 dp). A shortened name ends in an ellipsis and is spoken in full.

### Known limits

- A blank client secret is saved as a space before the new ID. If the ID is then refused, the old ID has lost its secret.
- With several signed-out accounts and no return from the browser, "Connecting" stays until the person cancels or pastes the address.
- The question names the AI of the main bot. Another bot on the same computer can use another AI, which only the computer can check.
- A channel opens its Settings page, which chooses its own computer.
- On a real phone the sign-in still ends on an address of the computer until the hosted callback exists. The app page explains the paste step.

### NOT RUN

- NOT RUN: an emulator or a phone, a real sign-in with Google or any other provider, TalkBack, a real Korean keyboard.
- NOT RUN: the consent and paid key routes against a real host. They are not on this base, so the tests use the agreed contract with a fake computer.
- NOT RUN: a check of the eight translations by native speakers.
- NOT RUN: a check of xAI's help page, which refuses scripted requests (HTTP 403). `https://trygoat.ai/privacy` answered 404 and `/privacy-policy` 200 on 2026-12-23.
