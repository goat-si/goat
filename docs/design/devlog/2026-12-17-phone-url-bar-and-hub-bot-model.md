# Paired phone: live view address bar and Hub bot model change through a secondary

## Goal

Close the two owner control gaps left open by #6161 and #6162:

1. #6161 let a paired phone with `orchestration:operate` navigate a browser live view
   (`live_view_navigate`), but the mobile live view had no address field.
2. #6162 let a secondary desktop change a synced Hub bot's model, but a phone paired to a secondary still
   could not: its `update_bot` naming another machine is `LocalUiOnly`, and only `list_bots` has an
   owner-bound phone path (`phone_roster.rs`).

Done means: the browser live view on a phone has an address bar that opens http(s) pages and refuses other
schemes before anything is sent; an owner phone with `orchestration:read`, `settings:write` and
`orchestration:operate` changes a Pool-mapped Hub bot's model through the secondary it is paired to, and
every other phone, a stale Pool owner, any other field, a forged relay and an older Hub are refused with the
Hub unchanged.

## Baseline & Audit Evidence

Baseline `origin/goat2` c4cd423907 (2026-12-17).

- Inferred from code: `apps/mobile/src/features/browser/BrowserPreviewRouteScreen.tsx` (GOAT 2 live view)
  offers Back, Forward, Reload and text input once in control, no address field; the mobile hook
  `useGoat2LiveView.ts` and client-runtime `liveViewMethods.ts` have no navigate method.
- Inferred from code: the host's navigate (`crates/goat2-host-screen/src/screen/live_control/navigate.rs`)
  takes the tab's lease for the asking connection unless another viewer holds it, and validates the URL
  itself; phone admission is `live_access::admit(.., Control)` in `ws/connection/dispatch.rs`.
- Inferred from code: the phone Hub roster read (`crates/goat2-host-ws/src/ws/phone_roster.rs`) binds
  request and reply digests to the relaying device's Fleet Hub grant and the live Pool owner; the Hub's
  `ws_remote/remote_settings.rs` serves it by request-id prefix. The devlog
  `2026-12-16-remote-bot-model-switch.md` (Open Gaps 1) sketches the same shape for a write.
- Inferred from code: `update_bot` had no `expectedPoolOwner`; `send_input` has one
  (`crates/goat2-host-core/src/core/commands/send_owner.rs`).

## Decisions

- Address bar: `LiveViewAddressBar.tsx` at the top of the live view's bottom panel (thumb reach, rises with
  the keyboard), shown to a phone that may take control of a browser view and usable while it is in control,
  like Back, Forward and Reload: the host opens an address only for the viewer holding a ready lease
  (`goat2-host-screen/src/screen/live_control/navigate.rs`; review round 1 P1). It starts empty: the live view
  never shows the page's own URL or title, and it is keyed by tab so a draft never crosses tabs.
  `parseLiveViewAddress` uses `normalizePreviewUrl` (https:// for a bare host, http:// for loopback, only
  http and https) and the host's 8192-character bound. Host refusals show on the live view's error line.
- `useGoat2LiveView.navigate` runs beside the control queue like input, so a slow page never holds up Release;
  a reply after the target or the control changed (Release, Stop, another take) is dropped, and a fallback
  Open's new tab is followed by the screen without claiming a lease the host did not grant (review round 1
  and 2). The hook's wire types and commands moved to `liveViewCommands.ts` (re-exported) to stay under the
  mobile 1000-line ratchet.
- Hub model change: `update_bot` gains optional `expectedPoolOwner` (contract regenerated). Only the phone
  path consumes it; anywhere else it is refused (`phone_roster::stray_expected_owner`, on the UI socket in
  `ws/connection.rs` and on the Hub's peer settings arm in `ws_remote/remote_settings.rs`), never accepted
  and ignored.
- Secondary (`phone_roster.rs`): `PhoneSession::frame_allowed` admits an `update_bot` naming a machine only
  for an owner phone with read, settings and operate scopes whose frame changes the model alone
  (`model_change` is an exhaustive match, so a new `update_bot` field must be decided there), with the
  owner it saw. `relay_hub_bot_model` requires the applied Pool owner Ready on that machine, equal to the
  phone's, mapping the bot; it forwards a model-only frame with request id
  `phone-hub-bot-model-v1:<digest>` (grant scope, owner, bot, model) under `CallerAuthority` that re-reads
  the phone's grant and the owner, and accepts only a reply carrying the matching receipt, trimmed like the
  roster read.
- Hub (`serve_model`): checks the bound device, its own Ready owner, the roster mapping, the model-only
  shape and the digest before applying, re-checks grant and owner after, and answers with a trimmed profile
  and a receipt.
- Older Hub: new mesh capability `ui_remote_settings.phone_bot_model/1` and surface `PhoneBotModel`
  (`goat2-host-peer` `is_phone_bot_model_frame`, gated with `PeerRpcClient::supports`), so the
  secondary answers `remote_outdated` before sending (an older Hub would apply the frame as a plain write
  and reply without a receipt). Phone hello advertises `hub_bot_model` so a client can tell an older secondary.
- client-runtime `updateGoat2Bot`: with an `expectedPoolOwner` naming another machine it sends only the
  model plus `machine` and the owner, refuses anything else locally, and keeps the Hub's answer out of the
  paired host's bot map.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat/319ed6ee | launch-night Mobile + Host P0 lane | mobile browser, client-runtime, host-ws, host-core, contracts | see the PR head (2026-12-17), not landed |

## Verification Proofs

Recorded on the lane machine (Linux) on the PR head; commands and results are in the PR description.

- Mobile header model picker (`apps/mobile/src/features/goat-bot/useMobileGoatBotModel.ts`, edit approved by the
  coordinator; the goat-bot lane confirmed no edits there): through a secondary it uses `state/hubBotModel.ts`,
  which requires the `hub_bot_model` phone capability and both scopes, reads the Hub's providers with
  `get_machine_new_thread_options` naming the Hub (retried every 15 s after a failure) and saves with
  `expectedPoolOwner`. `hubServerConfig` (`state/hubBotModelRoute.ts`) puts the Hub's providers, each enabled as
  the Hub says and with the custom models it reports, in place of this host's (review rounds 2 and 3). The menu
  carries that config as `serverConfig`, and the model settings sheet (`useGoatBotSettingsSheet.ts`, one line;
  PR #6181 of the goat-bot lane does not touch it, `goatBotModelPillMenu.ts` one optional field) builds its list
  from it, so the pill opens the sheet with the Hub's models. A refusal alerts with the host's words, and
  client-runtime `refreshBots` re-reads the owner-keyed Pool roster after the change.

## Open Gaps

1. Release Hermes simulator screenshots of the live view address bar and the header picker through a secondary
   (Linux lane machine, no Xcode): batched by the coordinator on a Mac.
