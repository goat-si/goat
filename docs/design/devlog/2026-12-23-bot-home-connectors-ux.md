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
- The desktop layout keeps the rail, a list column and the chat as the detail pane. The list column carries the new header, shelf, list and dock, so nothing is a stretched phone screen.
- Computers and Channels stay reachable: host status in the header opens Machines, channels are entries in App Connections.
- An entry that needs the person's own OAuth client opens its setup form. A one-click Authorize would fail there.
- Files owned by the 3D bot face lane are not edited. Faces are used as they are, with no plate behind them and no loading indicator beside them. The working pulse next to roster faces becomes text.

## Work cycles
1. Host and contract: `list_bot_rooms`, `topic`, `featured`, `recommendedIds`, tests.
2. Bot Home: host pins with one-time move, unread, rooms, header, shelf, dock.
3. App Connections view: categories, sections, real actions, search, every state.
4. Real browser captures in Light and Dark, Korean and English, wide and narrow, large text. Fix what they show, capture again.
5. Full checks, independent review, final evidence.

## Active Branches/SHAs
| Branch | Scope | Tip |
|---|---|---|
| `feat/bot-home-connectors-ux` | this entry | not pushed yet |

## Verification Proofs
Audit only so far.

NOT RUN: every build, test and capture. No product code has changed yet.

## Open Gaps
See Work cycles.
