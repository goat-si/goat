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
  `managedOauthClient: true` on a catalog entry, turns the guided setup into one tap. **The field name `managedOauthClient` is this lane's
  proposal** and needs the host lane's agreement.
- Google consent (policy text shared by GOAT2GOAT, 2026-12-23): asked before every new Google connection, never stored, box empty, button off until
  it is ticked, every other way out means no. It covers apps with category `google_workspace`, the six known ids and any server on
  `googleapis.com`. The old service path to a Google sign-in now refuses. No plan is blocked. The sentence on AI provider settings is one string,
  `connect_apps_consent_training`, and stays neutral until the legal wording is final.
- Bots header (owner, 2026-12-23): `[account] [● 20/21 ⌄] [search] [plug] [+]`. A chosen computer shows its name instead of the count. The
  search row opens from the button as on Threads.

## PABCD record

The `cxc` command is not installed on this machine, so there is no FSM ledger. This file is the record.

- P: this plan, from `AUDIT_BOT_HOME_AND_APPS_HUB.md` sections 2, 5 and 6 and the owner's later answers.
- A: checked against the host code before building. Slots `crates/goat2-host-mcp/src/oauth/flow.rs`, install record
  `crates/goat2-host-connectors/src/service_approvals.rs`, sign-out `crates/goat2-host-connectors/src/lib.rs`, phone routes
  `crates/goat2-host-ws/src/connectors_http.rs`.
- B, C, D: below.
