# Bot Home showed stand-in bots after a desktop update

## Goal
After a desktop app update (or any host restart) Bot Home never draws a bot with values the person did not configure.
While the host recovers, the roster shows its loading state; the configured bots appear once their profiles arrive.

## Baseline & Audit Evidence
Baseline `origin/goat2` 0a993eb21b (2026-12-18). Owner report: bots appeared with default values, then refreshed into
the configured ones.

- Host (observed in code): the server listens before restart recovery ends (`crates/goat2-host/src/server.rs`, the
  `recovery` task runs `Host::start`). `load_bots` fills the profiles inside `Host::start`
  (`crates/goat2-host-core/src/core/host_lifecycle.rs`). A cards subscription gets every card at once, then waits
  for recovery before it sends the bots and `cards_caught_up` (`crates/goat2-host-ws/src/ws/cards_answer.rs`). Commands,
  `list_bots` and `client_settings_get` also wait (`routing.rs` `wait_operational`, `dispatch_rest.rs`). The host
  never serves a synthetic or unloaded bot: no backend race to fix.
- Web (root cause): `botRows` (`apps/web/src/host/cardSelectors.ts`) added a row for every local bot session card
  without a profile: the card title as name, `face: null` (a face made from the bot id), an empty purpose, and role
  `member` unless the id is `main`. Between the cards and the bots of the answer, every bot was such a stand-in row,
  and the selected bot's header, rail face and chat used it.
- Why updates hit it every time: the renderer's card cache (which holds bot profiles) is keyed by the host credential
  (`hostStorageScope`, `apps/web/src/host/hostIdentity.ts`), and the desktop host makes a new credential per start.
  After an update the renderer starts with no profiles, so the whole recovery window showed stand-ins.

## Wiring (4 layers)
| Layer | Where | What it does at startup | Changed |
|---|---|---|---|
| Host recovery | `goat2-host-core/src/core/host_lifecycle.rs` | settles runs, then `load_bots` reads `bots/*.json` | no |
| Host default bot | `goat2-host-core/src/bot/registry.rs` `create_initial_main` | only when no readable main profile exists | no |
| Host commands | `goat2-host-core/src/core/commands/routing.rs` | every command waits for `wait_operational` | no |
| WS cards answer | `goat2-host-ws/src/ws/cards_answer.rs` | cards now; bots, then `cards_caught_up`, after recovery | no |
| WS ordering test | `goat2-host-ws/src/ws/tests.rs` | bots arrive before `cards_caught_up` (existing test) | no |
| Client store | `packages/goat2-client/src/hostStore.ts` | `cardsCaughtUp` false until the answer ends | no |
| Client cache | `apps/web/src/host/HostProvider.tsx`, `hostIdentity.ts` | per-credential scope: empty after a host restart | no |
| Web selector | `apps/web/src/host/cardSelectors.ts` `botRows` | card-only rows only once `cardsCaughtUp` | yes |
| Web routing | `cardSelectors.ts` `botSessionThreadIdOf`, `botIdOfSessionThread` | send and open lookups keep the card fallback | yes |
| Web client platform | `apps/web/src/host/client/platform.ts` | `resolveTarget` uses the routing lookup | yes |
| Notifications | `apps/web/src/notifications/openThreadPatch.ts`, `ThreadNotifications.tsx` | open uses routing; on-screen uses rows | yes |
| Bot selection | `apps/web/src/bot-home/poolMainBot.ts` `usePoolSelection`, `Workspace.tsx` | a selected bot not arrived yet is waited for | yes |
| Bot Home UI | `apps/web/src/bot-home/BotSidebar.tsx`, `app/workspaceParts.tsx` | empty rows: roster skeleton, "Loading bots" | no |
| Desktop tray | `apps/web/src/desktop/trayMenuFeed.ts` | already waits for `cardsSettled` | no |

## Decisions
- Neutral loading over last-known profiles: the existing roster skeleton and "Loading bots" text cover the recovery
  window. Showing last-known profiles across a host restart would need a credential-independent copy of the profiles
  in localStorage, the open gap recorded in `2026-12-17-rail-settings-and-pinned-tiles.md`; left for the owner.
- A session card without a profile still makes a row once the answer is complete (`cardsCaughtUp`), as before:
  existing routing, palette and notification paths depend on it. Routing lookups use it at any time.
- Review round 1 (Codex gpt-6.3-astra, high) P1: the host sends one `bot_changed` per bot, main first, so with only
  main's profile in, a selected member fell back to main and main's chat mounted (and was marked read on leave). Until
  the local roster is complete, `usePoolSelection` waits for the selected bot instead; `threadsOnScreen` does the same,
  and client presence is told again when the local profiles or the caught-up state change.
- Not changed (review P2): a few display-row lookups that open a clicked thread as its bot (Workspace routines and
  Inbox `onOpenThread`, Usage) open it in Threads during the recovery window. After a failed recovery the cards answer
  still ends (`cards_answer.rs` ignores the error and sends `cards_caught_up` with whatever bots are loaded), so card-only
  rows can come back then; `list_bots` and every command refuse in that state. Not addressed here.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/26b60558` | bot startup flash lead | apps/web | see PR (2026-12-18) |

## Verification Proofs
- `pnpm exec vitest run --project unit src/bot-home/BotHomeRestartHydration.test.tsx` (apps/web): the whole App over
  the demo FakeHost, with bot profiles and `cards_caught_up` held back as a recovering host does. Failed before the fix
  (no loading state: stand-in rows were drawn), passes after.
- `pnpm exec vitest run --project unit src/host/cardSelectors.test.ts`: the two new no-stand-in tests failed before
  the fix and pass after.
- Round 2: the main-first test in `BotHomeRestartHydration.test.tsx` failed before the selection change (main's chat
  column mounted) and passes after; the `threadsOnScreen` waiting test in `src/notifications.test.ts` likewise.
- `cargo test -p goat2-host-ws --lib cards_created_during_wait_operational`: 1 passed (bots before
  `cards_caught_up` while recovery runs; Rust unchanged).
