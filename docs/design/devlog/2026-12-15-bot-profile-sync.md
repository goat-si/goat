# Bot identity across lists and chat

Base `8f523c400096534288e457ebaee921024cff5273`. The reported iPhone build showed the saved photo only in the editor.
On this base, `apps/mobile/src/features/workspace/BotsTabScreen.tsx:286,295,341,497`
draws a fixed main face and assigns member shapes by position. A second member gets a hexagon even with a valid image.
GOAT 1 `916b5ccc1b2:apps/mobile/src/features/goat-bot/MobileBotRosterView.tsx:218,462` already used the profile face.
Reuse the current app's photo-aware renderer and preserve pin order, press targets, status priority, dots and demo fixtures.

## Data path

1. Mobile `useMobileBotAvatarActions.ts:111,186` and Web `bot-home/botAvatarApi.ts:159` upload and preview.
   `crates/goat2-host-ws/src/bot_avatar_http.rs:385,527,550` serves a durable validated
   `/api/bots/avatars/av_…` asset. Save carries the path and crop on the face through `update_bot`.
2. The core registry broadcasts the stored profile (`crates/goat2-host-core/src/bot/registry.rs:707`).
   The cards snapshot and live stream both use `bot_changed` (`ws/cards_answer.rs:262`, `ws/cards_feed.rs:130`).
   `list_bots` handles remote reads. No new host-bot, WS, permission or schema capability.
3. `packages/client-runtime/src/goat2/shellMethod.ts:1015` updates the per-wire map. `botMethods.ts:260-295,444,541`
   projects name, purpose, face, image and crop. Local saves refresh two list keys. Mounted lists lack a trigger
   for other clients' edits. Observe existing permitted, environment-specific revisions in `state/channels.ts`
   for directly paired profiles, without polling or joining machines. Preserve pool ownership and full query keys.

   D-1 correction for a secondary-only pairing. `cards_remote.rs:542-565` forwards cards, so an owner's
   photo-only change cannot trigger a local revision. In `useMobileBotProfiles` schedule a bounded reread
   after a settled query while foreground, connected and `owner.nodeId !== environmentId` (60 s, like Web
   `poolMainBot.ts:30,94-108`). Cancel on background, route/key change, refusal, pending read or unmount.
   Reuse the same owner-keyed list (cluster, node, generation, roster revision), never cache it on disk or
   refresh it on unrelated local task events. Verify an unchanged owner with a photo-only edit by fake clock,
   then switch owners and verify the old timer cannot refresh. Derive the asset machine from the encoded
   owner session and append it only after path validation. A proxied read has bounded delay, unlike direct push.
   Diff form edits against their opening values to avoid writing back untouched fields changed elsewhere.
   Test a concurrent photo/name refresh during a purpose edit.
4. `useMobileBotRoster.ts:65-145` gates live and retained answers. Extend the SQLite display whitelist
   (`keptSummaryStore.ts:18,90`) with optional validated path and crop only. Reject non-host URLs on write and restore.
   Keep private purpose in live/in-memory profiles only. Preserve TTL, pairing scope, purge, MMKV pins and old rows.
   Resolve images via the paired Pen cache, including the owning machine when proxied. A missing asset can still fall back.

## Display and edit matrix

| Surface | Mobile | Web and Desktop |
| --- | --- | --- |
| Sidebar and Bots Home | Replace positional icons in pinned and regular rows. Pass photo, crop, preset, color and owner. Keep status before purpose. Include offline roster. | `goat2-client/src/hostStore.ts:456` replaces the map. `host/cardSelectors.ts:185` keys rows by cards and profiles. BotSidebar and Workspace pass rows to Face. |
| Chat header | GoatBotScreen passes the active profile and name. GoatBotHeaderFace versions the native title by image, crop and name. Refresh its roster. | Workspace TopTitle and BotChat use Face and the current name. |
| Profile and Settings | MobileBotProfileSheet previews through Pen. Keep edits separate from refreshes. Avoid printing preset identifiers as names in Settings. | BotFacePicker, BotPicker and editCards read and edit the face and purpose. |
| Threads | Rename flows through `rename_thread`, card title and shellProjection.ts:355. Fold equality includes title. Supply missing photos only for matched dispatchers. | `card_changed` replaces cards. Thread list and BotCodingFold consume titles and current bot rows. |
| Inbox | Resolve known bot sessions by scoped identity. Use current thread and parent titles ahead of routing snapshots. Keep generic icon for ordinary threads. | InboxSidebar and InboxDecisionDetail already prefer current shells. Request titles stay distinct. |
| Personal photo | AccountAvatarButton uses an initial. No personal photo editor found. | AccountProfileCard displays a sanitized account photo or last-known profile. No local upload editor found. |

## Acceptance

Before production edits, independently review the design. Prove mounted edit, remote revision, photo replacement/removal,
stale and unsafe summary, legacy hydration, correct machine, title-only change and stable unrelated rows with behavioral
tests. Verify Web sidebar and header against live host frames in Chromium. Capture both themes if Web changes.
Run affected suites, compiler coverage, recursive typecheck, lint, ratchets, catalogs, production Web build and entry cap,
discipline and diff checks, then independent exact-head review. Rollback restores prior readers which ignore optional keys.
NOT RUN: Release Hermes iOS Simulator (delegated to thr_9e715430)

## Implementation and evidence

- Design review of `23ae7828d5d` identified the secondary-only path. Recheck of `456522682ba` passed with zero P0/P1.
- RED on the original production tree, tests committed in `65f79aaedbb`: the real header resolved a photo while the
  same member row had no image. Mounted reads kept the old name and purpose, SQLite lost the image and crop,
  the secondary never reread, the open form resubmitted other edits and grouped Inbox kept an old title.
- `6e13f11796f` wires these paths. Additional failing cases covered proactive message photos, a concurrent
  model change, main-bot preset restoration, and a Web Hub missing profile-only updates and cardless avatar routing.
  The Web Hub invalidates its owner-filtered list on local profile changes and coalesces concurrent reads.
  Secondary machines retain the existing bounded refresh. Thread tab titles remain independent from bot names.
- Before the documentation commit, affected tests passed (252 mobile, 54 runtime, 115 Web, 3 Chromium),
  plus the additional main preset and model tests. The initial layer check rejected four increased imports.
  Grouping the public roster imports reduced the workspace allowance by two. The layer scan then passed.
  Mobile typecheck passed after admitting nullable image fields and distinguishing native symbol pairs from elements.
  The PR records the final head checks. Browser captures use deterministic host frames and a repository PNG.
- NOT RUN: Rust tests, Clippy and formatting. No Rust file changed.
- NOT RUN: Release Hermes iOS Simulator (delegated to thr_9e715430)

## Exact-head review follow-up

Review of `7580022223d` found a P1 during the secondary timer's pending interval and a P2 in the Threads fold.
Both new regressions failed on that head. The member input disappeared mid-refresh and an unmatched
thread showed the main profile's image. The roster now accepts the pending value only while the exact
previously settled answer, paired environment, owner, generation, roster revision and read gate still match.
The fold uses the generic face when the dispatcher is unknown. The existing fallback label stays the same.
The four focused mobile files passed 80 tests, including a retained input with unsent text, a same-node
generation change, a denied read and a matched versus unmatched dispatcher. Mobile typecheck passed.
