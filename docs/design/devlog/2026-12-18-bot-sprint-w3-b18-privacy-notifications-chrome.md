# Bot sprint W3-B18: lock-screen privacy, "Only my agents", Chrome bridge authorization

## Goal
Backlog B-18, three parts that ship together:

1. Local notifications on a phone show no thread, bot or message text on the lock screen unless the person turns
   message previews on for that device. Remote pushes stay content-free (unchanged).
2. A host setting "Only my agents" limits every notification surface (push, phone socket alert, badge, desktop
   banner) to the owner's own threads and own bots, failing closed.
3. The existing Chrome MV3 extension bridge only acts for runs the owner drives, re-checked on every call, and the
   extension itself refuses payment, sign-in consent and secret-field actions.

## Baseline & Audit Evidence
- Base: `origin/goat2` 5ff904673ea (2026-12-18).
- Observed (read): `phoneAlerts.ts` filled an empty preview with the phone's cached answer and headed alerts with the
  thread title; the legacy bot attention alert put the bot name in the title and the whole request object in data.
- Observed (read): `HostOutputGate::allowed` and the relay retry and phone fallback had no ownership check; the
  screen surface policy closure ignored its thread argument and the Chrome engine had no per-run authorization.
- Observed (read): the legacy request object (`ChannelAttentionRequest`) holds ids and a host name, no prompt text.
- Inferred: the full-lineage walk `bot/capabilities.rs` `walk_capabilities` accepts verified Slack lineage, so the
  scope and Chrome checks add an explicit channel-id check on top of it.

## Decisions
- Lead: `agent_scope` is `Option<AgentNotificationScope>` with an accessor (None = all agents), because ts-rs 12 only
  allows `#[ts(optional)]` on `Option` fields. TS shape stays `agentScope?: "all_agents" | "owned_agents_only"`.
- Lead: the mobile "Alerts from agents" control lives in `GoatBotLocalNotificationsSettings.tsx` (lane file
  boundary) and re-reads the computer's settings before each save so it writes only `agentScope`.
- Lead: the device preference is persisted in `persistence/mobile-preferences.ts` (the type and sanitizer live
  there); `state/preferences.ts` exposes `lockScreenPreviewOf`, which is "full" only on an explicit opt-in.
- Lead: the native Android legacy path has a title only, so it gets "GOAT · <category>".
- Lead: a paired peer UI send counts as owner input for Chrome (the owner's own mesh machines, same trust as starting
  a thread there). Remote-launched lineage is still refused.
- Lead: owner-scheduled routines, webhooks and other system inputs are refused Chrome access (fail closed) until their
  origin can be verified; a LocalOwner bot gets Chrome only on direct owner input (no per-bot grant exists).
- Worker C: the extension refuses mutating actions on payment and authorization pages and targeted input into
  password, one-time-code, credential and card fields; script fills are refused while secret inputs are present.
- The owned-lineage predicate lives once in `goat2-host-ports` (`push::doorbell::owned_lineage`) and is shared by
  the notification gate and the Chrome authorizer.

- Fleet Hub (2026-12-19): the B-18 features already apply to every thread (phone alerts for all kinds, a
  content-free relay push, Chrome authorization in the shared `screen.tab()` routing port). The "Only my agents"
  list filter across Inbox, Threads and Bots is follow-up **B-18b**, started after #6386 and #6410 land so the thread
  list files are not edited twice.

## Independent review (gpt-6.3-astra, high, default tier)
- R1 on 0bfde26a7b2: FAIL, 3 P1. (1) An older computer's update echo was taken as saved; (2) the sibling host
  settings section could write back an old `agentScope`; (3) focused fields inside frames were not inspected.
  Fixed in 5e658a71952 with read-back, a fresh read before the sibling's save, and frame-aware focus.
- R2: FAIL, 1 P1. Page kind and secret inputs inside same-origin frames were not counted. Fixed in a652f2e6346.
- R3: FAIL, 1 P1. A press or release on a cross-site frame was not classified. Fixed by refusing activation when
  the element hit at the point is a frame the page cannot read (moves and wheel scrolls still pass).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/03fe1862` | W3-B18 | B-18 parts 1-3 | see PR |

## Verification Proofs
Observed on the lane head, macOS:
- Red first: mobile tests against base sources: 11 failed (phoneAlerts, goatBotLocalAlerts, settings tests).
- Red first: removing the admission guard and the retry/fallback re-checks failed
  `owned_agents_only_refuses_a_foreign_bot_thread_at_admission` and `changed_scope_stops_retry_and_phone_fallback`.
- Red first: forcing `authorize_chrome_access` open and bypassing `lineage_owned` failed 3 Chrome tests; the router
  test `chrome_is_skipped_without_an_authorizer` failed before the router guard (worker B).
- Red first: extension sensitive-surface unit tests 4 failed before the guard (worker C).
- `cargo test -p goat2-contracts` all ok; `-p goat2-host-ports` 396 passed; `-p goat2-host-screen` 752 passed,
  1 failed (`upload_guard ... resolve_thread_upload_roots...`, fails the same on base 5ff904673ea on this Mac);
  `-p goat2-host-mcp-dispatch chrome_authorizer` 1 passed; `-p goat2-host-core` scope/admission/settings tests ok;
  `-p goat2-host-kit settings` 10 passed; `-p goat2-host-scheduler` 69 passed, 1 failed
  (`ticker_loop_backs_off...`, fails the same on base 5ff904673ea).
- `cargo clippy -p goat2-contracts -p goat2-host-ports -p goat2-host-screen -p goat2-host-core
  -p goat2-host-mcp-dispatch --all-targets -- -D warnings` clean.
- Mobile: full `vp test run` 12147 passed, 4 failed in `ThreadMediaRemount.test.tsx` under concurrent cargo load,
  10/10 when run alone; agent-awareness, settings and i18n 790 passed; mobile `tsc` clean.
- Web: notification Vitest 100 passed; `pnpm check:i18n` 0 problems; `pnpm -r typecheck` exit 0.
- Chrome extension: unit 86 passed, typecheck clean; `test:e2e` 6/6 suites, Suite 6 with 16 refusals (framed
  password same-origin and cross-site, framed checkout and consent clicks, cross-site frame press and release, framed
  script fill); each new frame case was red against the previous probe.
- `pnpm check:ratchets` pass, `python3 scripts/check-layers.py --manifests` 0 violations,
  `python3 scripts/check-frontend-layers.py` 0 new, `node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings.

## Open Gaps
- B-18b: "Only my agents" as a shared list filter (Inbox, Threads, Bots) on web and mobile, after #6386/#6410.
- P2 (review R1, fix forward): the desktop and iOS app badges re-apply the full Inbox count
  (`apps/web/src/notifications/needsYouBadge.ts`, `mobileNotificationDismissRuntime.ts`); a scope change while
  the doorbell waits on presence is not re-checked before the socket alert, and a retry reuses the first badge
  count; the Chrome tab id's profile prefix is dropped (`engines/chrome.rs`); `Runtime.callFunctionOn` reads are
  refused on pages with secret fields; `readOnly` evaluate calls are trusted by the extension.
- P3: a tap on a legacy handoff-kind attention alert now resolves through the request id instead of the dropped
  request object, so it opens the bot task rather than the handoff decision directly.
- P3: owner-scheduled routines cannot drive Chrome until run origin can be verified.
