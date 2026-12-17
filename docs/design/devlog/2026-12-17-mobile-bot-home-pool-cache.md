# Mobile Bot Home: phone-local Pool roster and reconnect grace

## Goal

On GOAT 2 Mobile, Bot Home shows the person's bots from the phone on cold start before the Pen 2
socket connects, keeps them through transient drops and foreground resumes, removes a bot only after a
verified live answer, and forgets them on unpair, refusal, sign-out or account switch. Cached rows are
display data and never authorize chat, management or member actions.

## Baseline & Audit Evidence

Baseline: `origin/goat2` a0d476596e (2026-12-17). Three read-only audits (disk cache, connection and
status UX, chat session) plus the lead's reading agreed on the root cause (inferred from code, then
reproduced by tests):

- Pool (Fleet Hub) Homes had no durable roster. `mobilePoolRoute` returns `undefined` before any
  status, `null` while the owner reading waits or after `close()` on a drop
  (`apps/mobile/src/features/goat-bot/mobilePoolOwner.ts` at a0d476596e, `mobilePoolRoute` and the
  observer's `close`). A `null` route clears the selected environment in `useMobileBotRoster.ts`, which
  turns off both the per-computer and disk summaries.
- Pool reads use `"live-only"` retention (never written to disk), the disk store refuses any computer
  with a Pool reading (`keptSummaryPersistence.ts` read/write guards on `poolOwnerSnapshot`), and
  `useKeptPoolRoster.ts` was memory-only and fenced on the old session, so every reconnect blanked the
  grid until a fresh answer.
- Bot Home showed the offline status strip the moment a computer left `connecting`, with no quiet window.
- Reconnect backoff was already bounded (full jitter up to 30 s in
  `packages/client-runtime/src/connection/supervisor.ts`); unchanged.

## Decisions

- A separate `home` summary kind holds a pooled Home's last complete, settled roster under the Home
  computer the phone selected. It keeps display fields only, plus the destination, the destination's
  pairing proof and the fleet id, and is checked again on restore. It lives in the bots cache
  namespace (`goat-bot-summary:bots:home:<scope>`) so the existing purge, TTL sweep and retention cover
  it without schema changes.
- Only the Home grid (`retainForDisplay`) shows these rows, always with `displayOnlyRefresh` and
  `isRosterCurrent() === false`. Management readers, member lookup and chat keep their live-only gates.
- A bot leaves only with the next complete live answer for the current roster revision; an answer that
  still maps a bot but omits it is incomplete and keeps the cached rows.
- Quiet window: `QUIET_RESUME_MS` (5 s) from client-runtime. While a dropped Home is retried it reads
  as reconnecting; after the window a cached Home says "Could not reach the computer.", and a
  standalone Home's `connecting` stays true for the window so the offline strip waits.
- Review round 1 (Astra 6.3 high, head 0b96735d05: 0 P0 / 3 P1) tightened the fences. A Home's rows now
  hold both computers' purge leases and pairing fingerprints, captured before any wait and checked on
  every render (a different prepared route hides them; no preparation during a drop keeps them). Any
  purge of the Hub (refusal, read refusal, removal) retires every Home naming it, in memory and on disk.
  Read restarts of either computer hide them. The last fleet each computer confirmed in this process
  (or an applied standalone status) retires another fleet's rows, so a later drop cannot bring them
  back. Also: an asks-only standalone summary no longer blocks the restore, a failed disk replacement
  removes the older record, the quiet window also watches a directly paired Hub, and display
  generations of both computers are subscribed.
- Review round 2 (head 3dd0c7effa: 0 P0 / 3 P1) showed that a disk record for a Home on one computer
  naming another (a secondary with a directly paired Hub) cannot be retired durably when the Hub is
  purged, re-paired or changes fleet. Decision: only a Home whose Pool answers through the Home computer
  itself is written to disk (every purge of that computer is already durable). The two-computer Home is
  held for the process only, under both leases and pairings. A follower installed with the summary
  persistence retires another fleet's records as soon as a computer confirms its fleet or leaves the
  Pool, mounted Bot Home or not, and deletion checks the record's fleet and age inside the store's write
  queue. Each settled answer stays bound to the pairings that first accepted it, and rows proven through
  a replaced pairing are dropped, not hidden.
- Fresh final review (head 4e5268ee31: 0 P0 / 3 P1) showed one-shot disk cleanup could silently do
  nothing (a live scope lookup returning empty, a late install missing earlier confirmations) and that
  a replaced pairing was only watched while cached rows were needed. Decision: disk retirements wait in
  a queue per paired computer and drain over its stored (offline) pairing proofs, retried on the next
  status, catalog or pairing change; a restore rejects any record a queued retirement covers or that an
  accepted answer superseded. The follower reconciles at install, watches every paired computer's
  prepared fingerprint and drops rows proven through a replaced pairing; an answer keeps its pairing
  binding (timestamp, pairings and bot ids, no profile data) so it cannot be re-accepted under the new
  one. A two-computer answer and a skipped or failed write-through queue the retirement of the
  Home's older records.
- Second fresh final review (head 188bba9729: 0 P0 / 4 P1) still found disk cleanup that depended on
  resolving pairing scopes. Owner (origin thread, 2026-12-17) approved Option A, with a fallback to the
  memory-only scope (Option B) if a disk-layer P1 remained after one more final review. Option A: each
  computer keeps one Pool Home state under one key, its last verified roster or a timestamped
  tombstone, and every write is ordered by time inside the store's write queue. Retirements (another
  fleet or a standalone status, a replaced prepared pairing, a superseded answer, a write that cannot
  be proven or fails) overwrite that state with a tombstone and need no pairing lookup; only a newer
  answer replaces a tombstone. A restore requires the roster's pairing proof among the phone's stored
  proofs and the prepared one. Purges end the settlement binding, the warm in-memory Pool roster
  forgets purged computers and refuses a re-offer under another pairing, and both prepared pairing
  fingerprints join the live roster session, so a replaced pairing needs a fresh answer to act.
- Final review of Option A (head 92c1e7d2e0: 0 P0 / 5 P1) still found disk-layer races (late
  attach of a prepared replacement, an in-flight restore across a pairing change, delayed writes and
  equal timestamps). Per the owner's fallback, this PR is narrowed to Option B: the Pool Home rows are
  held in memory for the process (no disk), with every fence above, and the reconnect quiet window.
  The live-session pairing change added in round 4 is reverted (it could leave the roster waiting);
  old answers staying usable for actions after a re-pair is the base behaviour and is a follow-up. A
  purge or a replaced pairing retires the settled answer for both in-memory caches by time, so the
  same answer cannot repaint. Disk persistence of the Pool Home (one time-ordered state per computer
  with tombstones, from commit 92c1e7d2e0) moves to a follow-up PR with the open findings above.
- Option B review (head ed3fc4b9a1: 0 P0 / 2 P1): an answer settled before a replaced pairing, or a
  reply in flight across an account switch, could enter the in-memory caches. Fix: identity changes
  (purges, account switches, replaced prepared pairings) are timestamped per computer independent of
  held rows; both in-memory caches refuse answers settled at or before them; and mounted
  owner-qualified roster reads are registered so an identity change refreshes them and an earlier
  reply never lands. Same-instant answers are compared by their displayed rows.
- Option B round 2 (head 129498069d: 0 P0 / 2 P1): a Set registration let one reader's unmount
  unregister a shared read, and an idle read (no readers) could settle after an identity change and
  pass the timestamp check. Owner approved the recommended fix: reference-counted registration with the
  computers each read answers for, and identity generations per computer instead of timestamps. A
  mounted reader notes the generation each request starts under, and both in-memory caches admit an
  answer only when that matches the current generation (or, with no request ever noted, when neither
  computer's identity has changed). Identity changes restart only the affected reads and leave a
  settled refusal alone; retired settlements keep no display data.
- Option B round 3 (head 3dbb46e0f1: 0 P0 / 1 P1): a reader returning before an idle request answered
  stamped that earlier request with the new identity. Fix: a pending request noted under an earlier
  identity is restarted before it is noted again, and identity changes stamp the reads they restart, so
  mounted readers do not restart twice. The warm roster's last timestamp guard is removed (the
  identity gate covers replaced pairings).
- Option B round 4 (head 92aafd3d12: 0 P0 / 1 P1): a read started before any reader noted it (the
  readability check can start the members-less roster read) crossed an identity change unrestarted.
  Fix (the reviewer's suggested line): a pending read not proven to belong to the current identity is
  restarted before it is noted. A redundant second refresh after a stale remount (automatic
  revalidation plus this restart) is a P2 follow-up.
- Release Hermes simulator QA on PR #6217 at ccd3199482 (reported by the origin thread, 2026-12-17):
  with three paired computers (two offline) and no saved bot or picked computer, cutting the Home's
  Pen showed the skeleton within 0.6-2.2 s, then only GOAT with a timeout, until reconnect. Cause
  (inferred from code, reproduced by a test): on the drop the Pool reading closes, the Home re-resolves
  through pickMobileGoatBotEnvironment, which only accepts connected computers, and the one-computer
  fallback does not apply, so the Home source became null and the held rows were never looked up.
  Fix: with no Home resolving live and none picked, Bot Home falls back to the Home that resolved live
  last this process, Pool or standalone, and shows only its held Pool rows (display-only, same fences).
  The exact-head check on the first version (2e40ae80f6: 0 P0 / 1 P1) showed that tracking the last
  cache write could show another Home's rows; the pointer now follows the live Home.
- Kept as plain SQLite in the app database (like asks and thread caches, which hold more sensitive
  content); moving it into the sealed native roster store is a follow-up.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/dd42adc4` | Track 4 lead | Mobile Bot Home cache and reconnect | see PR (2026-12-17) |

## Verification Proofs

- `pnpm exec vp test run src/features/goat-bot/useMobileBotRoster.poolHome.test.tsx` (apps/mobile):
  5 failed / 1 passed with the implementation stashed, 6 passed with it.
- `useMobileBotRoster.poolHomeFences.test.tsx` (secondary Home with a directly paired Hub): 5 failed on
  the round-1 head 0b96735d05, 5 passed after the fixes. Rewritten for round 2 (two-computer Homes are
  memory-only); with the two round-2 tests added to the single-computer suite, 7 of 14 fail on
  3dd0c7effa and 14 pass on the next head. Four more regressions for the final-review findings fail on
  4e5268ee31 and pass on the next head (18 Pool Home tests in total). Option A moved both suites to
  the single-state format and added regressions for the round-4 findings (21 tests); 12 fail with the
  188bba9729 implementation, including the purge re-offer. Option B (memory only): 13 Pool Home tests;
  11 fail with the a0d476596e implementation, 13 pass. Two in-flight identity regressions added (15);
  both fail on ed3fc4b9a1 and pass on the next head. Round 2 replaced them with three tests (shared read
  after a reader closes, an idle reply across an account switch, a same-millisecond fresh answer), all
  failing on 129498069d and passing on the next head (16 Pool Home tests). Round 3 added the remount
  orderings for both identity changes and a single-reader same-millisecond case (20 tests); the new
  failing cases fail on 3dbb46e0f1 and pass on the next head. Round 4 added the unnoted-read case for
  both identity changes (22 tests); both fail on 92aafd3d12 and pass on the next head. The simulator
  finding added a drop on a phone paired to several computers (23 tests); it fails on ccd3199482 and
  passes on the next head. A Pool Home followed by a standalone Home that drops was added (24 tests);
  it fails on 2e40ae80f6 and passes on the next head.
- `pnpm exec vp test run src/features/goat-bot src/features/workspace src/state src/persistence
  src/connection`: 3366 passed, 1 failed (`WorkspaceTabHeader.test.tsx` "44pt show-more face", which
  also fails at a0d476596e without this change).
- `pnpm --filter @goat2/client-runtime test`: 5039 passed.
- `pnpm --filter @goat/mobile typecheck`, `pnpm lint:oxlint`, `pnpm check:ratchets`,
  `node scripts/check-discipline.ts`, `git diff --check`: clean.
- NOT RUN: Release Hermes simulator cold-start, offline and reconnect pass (needs the local Mac
  simulator; marked READY_FOR_SIM_QA on the PR).

## Open Gaps

0. After a stale remount, automatic revalidation and the identity restart can issue two replacement
   reads (no loop observed).

0. During a drop with a null Pool route, Bot Home's custom pins fall back to the defaults because the
   pin key reads the live destination (`BotsTabScreen.tsx`, outside this track's files).

0. Pool Home cold start before the socket connects: disk persistence follow-up (design and open race
   findings recorded above, branch history 0b96735d05..92c1e7d2e0). Standalone Homes already restore
   their disk summary on cold start.
0. A live Pool answer stays usable for actions after only the prepared pairing changes, and a purge
   does not refresh owner-qualified reads (base behaviour at a0d476596e).

1. Pool main chat history and open chat tabs still wait for a live route
   (`useMobileGoatBotSession.ts` reads only with a connected, authorized main). Next: a display-only
   cached thread preview bound to the same Home projection.
2. Thread resume retention can re-emit a recent snapshot for an unpaired computer within its 5-minute
   window (`packages/client-runtime/src/state/threads.ts` `createThreadResumeRetention`). Next: fence
   retained resumes with an environment retirement counter bumped by `clearMobileThreadCache`.
3. The no-cache branch of Bot Home still shows the offline strip as soon as NetInfo reports offline
   (`apps/mobile/src/features/workspace/BotsTabScreen.tsx`, outside this track's files).
