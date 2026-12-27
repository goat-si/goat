# Bot Home and App Connections

## Goal
Bot Home and App Connections are easy to reach by default, every visible control does real work on the host, and web, desktop and the native apps read the same pins, unread state, shared conversations and connector catalog.

## Baseline & Audit Evidence
Baseline: `origin/goat2` at `e23388f9f1` (2026-12-23). Everything below was observed by reading code at that commit.

### 1. Built and working
| Piece | Evidence |
|---|---|
| Bot Home is the default view of a fresh app. No feature flag guards it | `apps/web/src/ui-state/uiState.ts:129-131` |
| Sidebar with pinned grid, roster, in-memory search, New bot, skeleton, offline and no-match states | `apps/web/src/bot-home/BotSidebar.tsx:93`, mounted at `apps/web/src/app/Workspace.tsx:546-568` |
| Bot rows built from profiles and streamed session cards: name, face, last answer, time, needs-you and working | `apps/web/src/host/cardSelectors.ts:88-111`, `:277` |
| Bot chat marks itself read on the host (this machine's bots) | `apps/web/src/app/BotChat.tsx:173-181` |
| Bot chat tabs with their own unread flag | `apps/web/src/bot-home/botChatTabs.ts:29-43` |
| Computers and Channels status block | `apps/web/src/bot-home/ConnectHub.tsx:179` |
| Connector install, update, restart, uninstall, vault secret, OAuth login and revoke, approvals | `apps/web/src/settings/connectors/connectorsStore.ts:238-463`, host routes `crates/goat2-host-ws/src/connectors_http.rs:72-197` |
| Starter catalog, ready entries only | `crates/goat2-host-connectors/src/catalog.rs:13` |
| Snapshot for this machine, a remote machine and a paired phone | `crates/goat2-host-ws/src/connectors_http.rs:372`, `:614`, `:161` |
| Host pin, unpin and reorder work on any unarchived thread, bot session threads included | `crates/goat2-host-core/src/core/commands/execute_4_5.rs:312-366` |

### 2. In the code but off or not wired
| Piece | Evidence |
|---|---|
| Nothing is switched off by a flag. The gaps here are missing wiring | search for feature flags in web, client and contracts: no Bot Home or connector match |
| `card.unread` reaches the client but a bot row never shows it | field `crates/goat2-contracts/src/card.rs:1058`, row type without it `apps/web/src/host/cardSelectors.ts:92-111` |
| Bot pins live in this window's localStorage while `pinnedAt` and `pinOrderKey` exist on the card | `apps/web/src/ui-state/uiState.ts:27`, `:191-196` against `crates/goat2-contracts/src/card.rs:945-950` |
| A remote bot's chat is never marked read from the bot view | `apps/web/src/app/BotChat.tsx:177` returns early for a card with a machine |
| The connector hub is reachable only through Settings > Skills & MCP | `apps/web/src/SkillsMcpSettingsScreen.tsx:122` |
| Boards record which threads work together, but the only list call is per thread and scans every board folder | `crates/goat2-host-ws/src/ws/board_actions.rs:263` |

### 3. Missing
| Piece | Where |
|---|---|
| A list of conversations that several bots share | host and contract |
| Topic categories a person understands. Today's enum describes the transport | `crates/goat2-contracts/src/connector.rs` `ConnectorCatalogCategory` |
| Featured and recommended entries | host and contract |
| App Connections view with a connected count, topic chips, one row grammar and search over connectors and skills | web |
| Bot Home header (owner and host status), three-bot shelf, unread marks, stacked faces, bottom dock | web |
| Password managers. GOAT has no such integration. The only matches are guards that keep agents out of those apps. No chip is shown until an entry exists | `crates/goat2-host-cua/src/cua/approvals.rs` |

### 4. Shared data contract for web, desktop, iOS and Android
All additions are optional fields or a new read action, so older clients and hosts keep working.

1. **Pinned bots.** A bot is pinned when its session card has `pinnedAt`, ordered by `pinOrderKey`. Commands: existing `pin_thread`, `unpin_thread`, `reorder_pinned_thread` with `machine` for a bot on another computer. The main bot always leads the shelf. The shelf shows three and the rest stay behind Show more. Existing local pins move to the host once.
2. **Unread.** `card.unread` on the session card or any open chat tab. The existing `mark_read` clears it. It is a yes or no value, since the host keeps no message count.
3. **Shared conversations.** New read action `board_action {action: "list_bot_rooms"}` returning `rooms[] {boardId, ownerThreadId, botIds[], lastEventAt?}` for boards with two or more different bots. Title, preview, time and unread come from the owner thread's card. A host without the action refuses it and the client shows no rooms.
4. **Connector catalog.** `StarterCatalogEntry.topic` (`productivity`, `communication`, `developer`, `design`, `device`) and `featured`. `ConnectorsSnapshot.recommendedIds` is computed on the host from what is already connected, so every client shows the same suggestions.
5. **Connected count.** Connectors that are `connected` and `healthy` plus connected channels.

## Decisions
- The desktop layout keeps the rail, a list column and the chat as the detail pane. The list column carries the new header, shelf, list and dock, so nothing is a stretched phone screen. On a narrow window it opens as a 300 px sheet.
- Computers stay reachable from the owner line, channels from App Connections. The Connect Hub block is gone.
- The main bot always leads the shelf and cannot be unpinned. Three bots show, the rest sit behind Show more. A home with one bot has no shelf.
- A row's state leads its preview in words ("Working · 3/5 checks passing"). The face already marks a bot that needs the person, so no second dot is drawn.
- App Connections opens from the top of Bot Home (beside New bot) and from the dock. Both carry a dot when an app the person had connected needs a new sign-in.
- Files owned by the 3D bot face lane are not edited. Faces are used as they are, with no plate behind them and no loading indicator beside them.

### Google sign-in and data
- GOAT has no approved Google client yet, so Google apps start with a setup page for the person's own client. `StarterCatalogEntry.managedOauthClient` switches the same page to one click. No host sets it today.
- The host's `googleAiTransfer` answer (per bot, then per provider, then for the computer) decides the question before Google opens. The policy picks the rule, the reason picks the words of a refusal. An unknown policy asks the fuller question, an unknown reason refuses without naming one.
- When the host decides, its consent route must accept the agreement before anything else is sent. A refusal, an old route or an offline host connects nothing. A host that sends no `googleAiTransfer` has no consent route: this window asks and remembers the answer itself.
- The host policy, its consent route and its paid-key route are on `goat2` since #7355. The host refuses an install, a sign-in, a switch-on and a tool call without a stored agreement, so this window's question is no longer the only guard.
- `ownClientIds` holds catalog ids such as `google-calendar`, never OAuth client ids.
- Google sign-in asks for named scopes per app plus `openid` and `email`. Neither an earlier sign-in nor a tool's request for more can widen them.

## What can connect today
Checked on 2026-12-23 against each service's own sign-in discovery. Nobody completed a real sign-in in this work.

| App | State |
|---|---|
| Notion | One click reaches the service's own sign-in page |
| Linear, Sentry, Supabase, Cloudflare | One-click flow, not opened in a browser here |
| Gmail, Calendar, Drive, Docs, Sheets, Slides | Needs the person's own Google client. Sign-in was refused before this change because the issuer in Google's two documents differs by a trailing slash |
| Figma | Unavailable: client registration answers 403 |
| Apple apps | Unavailable: the helper package is not published |
| Slack, Discord, Telegram | Set up in Settings |
| Outlook, OneNote, Microsoft Teams | Need the person's own Microsoft client, saved in Settings. After that App Connections signs in |
| GitHub | No app to connect since #7248 |

## Work cycles
1. Host and contract. Done.
2. App Connections: list, app pages, every state, both entry buttons. Done. Two capture rounds.
3. Bot Home: owner line, shelf on host pins, list with shared conversations and unread marks, search, dock. Done. Three capture rounds (shelf wrapping, doubled marks, English times under Korean, one-letter names at 390 px).
4. Merges of `goat2`, full checks and the independent review. Done.

### Found late
- The Gemini paid-key capture showed the personal-plan question. The capture data named a bot id that did not exist, so the window correctly ignored an answer about another AI. The capture script now checks each state before it saves.
- That check exposed a real gap: a computer-wide refusal that names no provider showed a question nobody could answer. It now refuses.
- `BotRoom` and `BotRooms` were registered without examples, so the round-trip inventory failed. Both have examples now.

- The secret-access check that came in with `goat2` failed on this branch: the snapshot opened the saved Google client only to say that it exists. It now looks for the sealed entry. The list of secret readers did not grow.

## Merge with `goat2` on 2026-12-25
`goat2` at `452ae38407`, 191 commits after the last merge. Where both sides had changed the same thing:

| Area | Kept |
|---|---|
| Order of the bot list | Newest activity first, whatever a bot is doing (#7278). This entry had bots that need the person first. The main bot still leads the shelf and shared conversations sort by the same time |
| GitHub | Not in the catalog, the channels or the suggestions (#7248) |
| Computers and Channels block | Gone, as here. Its lazy route and its texts went with it |
| Corners, needs-you colour, the lighter name of a working bot | The tokens and rules of #7306, on this entry's rows |
| A needs-you or unread mark that Pin never covers | Kept as a rule. Here the mark is a word at the start of the second line and Pin covers the end of the first |
| Reading an app's tool list | One reader, `oauth/tools_list.rs`: it follows every page and also does the handshake that `surface_probe.rs` did for Miro |
| Refreshing a sign-in | `oauth/refresh.rs` of #7333, which now also marks the connector as expired |
| `reviewTools` | Plain tool names, as the phone apps and the shared core already read them. The kind of each tool is in the new `reviewToolDetails`, which the web page counts |
| Topics and reasons an app is unavailable | Open lists, so a value from a newer host is read and gets no chip. The shared phone cases require it |

Found where the two sides met, and fixed:
- Consent went to the host under the server's own name. The host keeps it by catalog id, so a Google server saved under another name could never be agreed to.
- The host refuses to add or switch on a Google app without consent. App Connections said only that something went wrong. It now names the reason and asks.
- Every app that needs an own client opened Google's setup page, Outlook included.
- The sign-in card in a chat (#7356) and the catalog in Settings started a Google app without the question. Both open App Connections now.

An app that works with a saved key or its own Authorization header is switched off, because a sign-out leaves it working. When the host reports no live sign-in, Disconnect switches the app off before it signs out.

Later merges the same day: #7377 without conflicts, then #7378 (texts in nine languages) with one conflict in a German file, where both sides' texts stay.

Follow-up, approved by the owner's coordinator to stay out of this change: the web and desktop client for the Google disconnect preview and purge (#7219). It calls `POST /api/connectors/google-disconnect-preview` and `POST /api/connectors/google-disconnect-purge`, and reads `googleDisconnectPurgeSupported`. It gets its own PR right after this one lands, before any Google OAuth verification video or submission. Until then, disconnecting a Google app here is an ordinary sign-out. The host records that the data stayed, and the screen says that answers already written stay in conversations. Nothing on screen says that Google data was deleted.

## Independent review
Opus 5.6, high effort, read only.
- Before the merge of 2026-12-25: round 1 blocked on six P1, round 2 on one. Both were fixed. The final pass read `2fd42bc6f8` with no P0 or P1.
- The merge, round 1, read `7d94e00e26`: one P1. Disconnect left an app with a saved key or its own header working. Fixed in `909f4de384`.
- The merge, round 2, read `d13d246c15`: no P0, no P1, four P2 and three P3 (Open Gaps).
- No second reader: the merge `d2ae2f6eab` (three conflicts: the contract list, its generated fixtures and imports in `Workspace.tsx`), the Settings mapping moved into `AppConnectionsHost.tsx` (`e6ead4ae07`), the typed list of topic chips (`a1ee92303b`), the merge of #7378 (`c0ac1d78db`) and this entry.

## Active Branches/SHAs
| Branch | Scope | Base |
|---|---|---|
| `feat/bot-home-connectors-ux` | this entry | `goat2` at `b9df27a82f` |

## Verification Proofs
Linux. On `e6ead4ae07` (`goat2` at `b9df27a82f`):
- Exit 0: contracts regenerated (`--test generated`, 7 passed), `cargo fmt --check`, workspace Clippy with `-D warnings`, `check-layers.py`, web type check, oxlint, `check:i18n`, `check:ratchets`, `check:parity`, `check:frontend`, `check:regex-linear`, `check-discipline`, `check-perf-guards`, web build and `check:entry-bundle` (`live-voice-session` 18,622 of 21,000 bytes).
- `goat2-contracts`: 1091 passed. The seven touched host and client crates: 4565 passed, 4 failed. Three are the `goat2` failures named below. `issue_6394_sleeps_not_auto_promoted_and_voters_demote_and_repromote` passed three times alone.
- Web unit run, one commit earlier: 12,667 passed, 38 failed while other builds ran. Every failed file passed alone (80 tests), as did the one browser test that timed out. On this head: 999 unit tests of the touched folders and 147 browser tests passed.
- NOT RUN here: the whole `goat2-host` suite. Its last run is the one below.

Before that, the full set on the merge `657eaaec2f` (`goat2` at `b43a5e8874`):
- Exit 0: `cargo fmt --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `check-layers.py`, `pnpm -r typecheck`, oxlint on the changed files, `check:i18n`, `check:ratchets`, `check:parity`, `check:frontend`, `check:regex-linear`, `check-discipline`, `check-perf-guards`, web build and `check:entry-bundle` (`live-voice-session` 18,620 of 21,000 bytes).
- Contracts regenerated without a change. `goat2-contracts`: 1087 passed.
- client-core, host-connectors, host-mcp, host-core, host-ports, host-ws (with the wire budget) and host-bot: 4461 passed, 3 failed. The same 3 fail on `goat2` at `950e5fb494`: `perf_r5_stdio_server_reaches_the_engine_through_the_lazy_proxy_by_default`, `tier1_describe_output_schema_opt_in_and_screen_topics_work`, `goat_screen_run_metadata_and_screen_target_api_parity`.
- `goat2-host`: 2246 passed, 4 failed. Three need `cargo build -p goat2-sandbox` first and pass after it. `a_purge_of_a_folder_with_a_persons_files_is_refused_before_anything_stops` also names the `artifact-shares` folder of #7352. This branch does not touch that code, and #7391 changes it. NOT RUN on `goat2` alone.
- Web: 12,581 unit tests passed, 116 browser tests passed (Bot Home, App Connections, Pulls, Settings).

NOT RUN:
- A real sign-in at any service. No account was used. Connected, expired and refused states in the captures come from prepared answers in front of a real host.
- Desktop package, macOS and Windows.

## Open Gaps
From round 2 of the merge review, none blocking:
- P2: an app with its own header and an older account shows Connect after it was disconnected and switched on again, although bots can use it. The sign-out should not mark such an app as waiting for a sign-in.
- P2: after Disconnect, an app with only named accounts reads "connected but turned off".
- P2: Disconnect decides from the sign-in status this window read last. A header added from another window since then keeps working.
- P2: after a host restart, the review of an app without a sign-in points to Settings, which cannot read the tool list again.
- P3: a call that already passed the check is still sent when the app is switched off meanwhile.
- P3: the review page says "You're signed in" for an app without a sign-in.
- P3: a sign-out that failed can be repeated only after the app is on again.

Others:
- 17 web end-to-end tests fail here and fail the same way on `goat2` without this change.
- A host leaves a `dbus-daemon` and keyring pair behind over time on this Linux machine. About 200 pairs used up the folder-watch limit and made 12 host tests fail until they were stopped. The cause was not looked into. This change does not touch that code.
- `list_bot_rooms` reads every board on each call. Clients ask every two minutes.
