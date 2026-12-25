# Web diet: first-frame JS, effect hooks and streaming renders (#7115)

## Goal
The largest of the five measured start states parses at least 300,000 B gzip less JavaScript before its first frame, the live voice session and Media
Studio chunks each get at least 1,500 B of headroom, and `react-effect-hooks` falls from 126 to 100 or lower. Nothing a
person sees in the first frame arrives later than before. TypeScript only: no Rust, no wire contract, no ceiling raised.

## Baseline & Audit Evidence
Base `origin/goat2` @ `039284051d` (2026-12-25). Observed with `node apps/web/scripts/check-entry-bundle.mjs --report`:

| Budget line | Raw B | Gzip B | Gzip ceiling |
|---|---|---|---|
| entry | 4,546,337 | 1,374,669 | 1,428,000 |
| bots | 8,138,474 | 2,561,703 | 2,593,000 |
| bots with a split thread | 8,520,523 | 2,698,802 | 2,919,000 |
| bots with a worker panel | 8,176,318 | 2,574,376 | 2,603,000 |
| threads | 9,176,150 | 2,922,062 | 2,934,000 |
| threads with a terminal drawer | 9,289,708 | 2,959,748 | 2,960,000 |
| goat.bot-inspector | | 21,901 | 26,000 |
| goat.mcp-app | | 7,655 | 8,500 |
| goat.media-studio | | 22,441 | 23,000 |
| board-handoff-detail | | 2,658 | 26,000 |
| live-voice-panel | | 22,159 | 24,000 |
| live-voice-session | | 20,917 | 21,000 |

`react-effect-hooks` is 126 / 126 and `react-effect-hooks-justified` is at its own frozen ceiling (observed,
`measureRepoRatchets`).

Weight each module alone holds in the largest first frame (dominators of the static import graph, limited to modules in
the first-frame chunks; gzip estimated by minifying each module and compressing the group, so real savings differ):

| Cut | Est. gzip B |
|---|---|
| A. full tool registry replaced by a names table (table costs about 3,600) | 102,200 |
| B. `rehype-raw` with `parse5` | 51,700 |
| C. hosted session, Pen transport, key crypto, QR sign-in | 48,500 |
| D. tool inspector, HTML render frame, media cards | 36,800 |
| E. request dock panels (the hook stays) | 13,600 |
| F. bot-only screens in the entry, for threads starts | 18,200 |
| G. leaf popovers and expanded details: branch list, hover card, organize, branch delete, memory details, inner calls | 25,000 |
| H. link extension the composer turns off | 14,100 |
| I. English domains with few first-frame keys | 23,000 |
| Total | 333,100 |

`@pierre/diffs` and `@pierre/trees` look large in the whole graph, but tree-shaking already leaves only about 80 KB and
86 KB rendered of them in the first frame.

Streaming: `packages/goat2-client/src/hostClient/snapshot.ts` stages `text_append` frames and notifies once per animation
frame. The tool output timer calls `notify()` directly (`:76-79`), so text that follows it before the next frame makes
listeners run twice in one frame (read from code by the plan audit, to be proven by a test).

## Decisions
**What counts as 300 KB.** 300,000 B of gzip, like for like, on the largest of the five existing start states: at most
2,659,748 B. The guard also gains conditional states (a restored Space with a terminal, a new thread, a cached thread with
an HTML row or raw HTML). Each is reported before and after, must not grow, and gets its own new ceiling. The smaller
saving in those states is stated in the pull request.

**Rule for every deferred part.** Only leaves move. Nothing that contains the composer, a sidebar row or the thread column
becomes deferred, so no editor remounts. Each has a pending look of the same size, a failed state with a retry and a
delayed-chunk and failed-chunk test. A start whose cached content draws a deferred part awaits its chunk first.

- **A.** `names.gen.ts` holds path, name and resource for every key (313 entries, 721 keys) in a `Map`.
  `callArguments.ts` and the two client modules read it; `goat_call` and `goat_describe` become literals. The test compares
  every lookup key with the registry. No wire change; `pnpm check:parity` covers the Rust counterparts.
- **B.** The parser is looked up when the transform runs. While it is missing, a message that needs it shows its last good
  element or a same-size placeholder, which is never cached. On failure it shows escaped source with a retry. The sanitizer
  always runs. Thread find awaits the parser.
- **C.** `hostedAuth.ts` keeps scrub, marker, snapshot and sign-out; the exchange and key generation move to a lazy module
  whose import starts in the same task as the scrub. The code stays in memory for a retry and `authGeneration` is checked
  after the import and after the exchange. A static controller returns an offline client at once and registers a hosted
  source whose fetchers return null, so `isHostedWeb()` stays true. The first swap waits
  for an authenticated target; after it, every host change and sign-out retires the old client as today. The transport
  import starts with the crypto import and is awaited before `authenticated` is published, on the QR path too.
- **D.** `fileChangeDiffTarget` and `FetchedToolOutput`'s decisions stay static. The HTML placeholder uses
  `htmlRenderFrameHeight` with the cached height.
- **E.** The hook, `active`, `inputDisabled` and `submit` stay static. Panels load when a request first appears and by idle
  preload. A failed panel shows a retry in the drawer, so an approval is never invisible.
- **F.** The bot sidebar and bot-only layout become static imports of `app/BotChat.tsx`, so the guard counts them and a bots
  start already awaits them. The layout's pending view draws a skeleton and never the chat it receives.
- **G.** Triggers and labels stay static. The hover card replays the hover or focus that asked for it.
- **H.** The composer builds its extension list from the individual packages at the versions already in the lockfile. The
  memory editor keeps the full kit. Extension order, `UndoRedo` and `ListKeymap` stay, and a test compares schema and keys
  with the current configuration in both modes.
- **I.** First-frame keys of `hosted`, `onboardingDiag`, `usage`, `pulls`, `changes`, `fleetUpdates`, `secret`, `welcome` and
  `fleet` (about 84) move to small core domains in all nine languages with their text unchanged; the rest become lazy
  groups. A key's file follows from its prefix, so these keys are renamed through an explicit map, and a check compares old
  and new values in every language. `onboardingDiag` title and guidance keys keep their names because code builds them.
  `catalogGroups.test.ts` proves no key loads late. This cut comes last, because a Korean wording change to the same files
  is about to land; moved strings follow its rules.
- Withdrawn after the audit: deferring the new-thread canvas and the mux stage, which wrap the live composer.

**Guards.** A forbidden list per start state is checked on the real first-frame chunks, and a browser check records scripts
requested before the first settled frame of each start.

**Feature chunks.** The voice key channel loads through `import()` in parallel with the microphone and is awaited before
negotiation, then the call generation is checked again. Media Studio's option popovers load through `import()` after their
shared exports move out. The guard also reports each feature's static closure, so a static split cannot pass as a saving.

**Effects.** 28 targets. Mechanical: `tanstack-react-router` 83 (unused component), `ExpandedImageDialog` 188,
`ComposerStashControls` 64, `RailMorePopover` 107 and 118, `AssistantSelectionToolbar` 47, `OnboardingIdentity` 79,
`V1FilesSurface` 441, `BotChat` 356, `DevicesSection` 203. With a behaviour test each: `ThreadColumn` 212, `ThemeImportRow`
44, `useThreadSelectionModes` 104, `steerHandoff` 106, `ThreadFind` 182, `ThreadNotifications` 170, `assetUrls` 271 and
361, `previewWebviewConfigState` 98, `PreviewSessionStack` 389, `threadTerminals` 395, `useComputerUseSessions` 531,
`BotLibrary` 213, `ModelChip` 262, `useNarrowViewport` 68, `ThreadSidebarProjectsView` 577, `HostProvider` 505,
`NewThreadCanvas` 41. No new suppression, no `useRenderPhase`, no wrapper that hides an effect, no merge of effects with
different dependencies, and no external store with a constant snapshot.

**Streaming.** Route the tool output timer through the frame scheduler while the window is visible, with a deterministic
test, and notify directly when the window hides. Measure commits per frame with text and tool output together; change more only where that shows a second commit.

**Ceilings** stay unchanged here because the lane brief asks for headroom for open pull requests. Exact numbers go in the
pull request, and lowering them is a named follow-up. The lane may not add `ci:*` labels, so it runs the web checks locally
and lists what a maintainer still has to run.

**Plan audit round 1** (independent, Opus 5.6 high): FAIL with four P1. All four are folded above: the arithmetic, the
composer wrappers, the dock hook and the hosted boot path. Round 2: PASS, zero P0 and P1; its P2 findings are folded in.
`NewThreadCanvas` 41 must keep its reset on mount, client change and leaving, and `ThreadSidebarProjectsView` 577 must still
save the default it sets during render; either is dropped if a test cannot show that.

## Results
**After merging goat2** (14b6531ca4, which includes #7347), measured the same way on goat2 and on this branch at f6101112e6:

| Budget line | goat2 gzip B | This branch gzip B | Change | Ceiling | Spare |
|---|---|---|---|---|---|
| entry | 1,366,477 | 1,170,954 | -195,523 | 1,428,000 | 257,046 |
| bots | 2,569,720 | 2,271,688 | -298,032 | 2,593,000 | 321,312 |
| bots with a split thread | 2,706,680 | 2,406,507 | -300,173 | 2,919,000 | 512,493 |
| bots with a worker panel | 2,583,019 | 2,285,133 | -297,886 | 2,603,000 | 317,867 |
| threads | 2,912,241 | 2,593,347 | -318,894 | 2,934,000 | 340,653 |
| threads with a terminal drawer | 2,950,273 | 2,631,459 | -318,814 | 2,960,000 | 328,541 |
| goat.bot-inspector | 22,724 | 22,611 | -113 | 26,000 | 3,389 |
| goat.mcp-app | 7,660 | 7,664 | +4 | 8,500 | 836 |
| goat.media-studio | 22,500 | 20,868 | -1,632 | 23,000 | 2,132 |
| board-handoff-detail | 2,658 | 2,659 | +1 | 26,000 | 23,341 |
| live-voice-panel | 22,010 | 22,013 | +3 | 24,000 | 1,987 |
| live-voice-session | 20,913 | 18,369 | -2,544 | 21,000 | 2,631 |

The lane's own base gives the same picture. Measured on `d8119a3eb9` with `node apps/web/scripts/check-entry-bundle.mjs --report`. Every ceiling is unchanged.

| Budget line | Before gzip B | After gzip B | Change | Ceiling |
|---|---|---|---|---|
| entry | 1,374,669 | 1,179,146 | -195,523 | 1,428,000 |
| bots | 2,561,703 | 2,263,933 | -297,770 | 2,593,000 |
| bots with a split thread | 2,698,802 | 2,398,580 | -300,222 | 2,919,000 |
| bots with a worker panel | 2,574,376 | 2,276,804 | -297,572 | 2,603,000 |
| threads | 2,922,062 | 2,602,774 | -319,288 | 2,934,000 |
| **threads with a terminal drawer** | **2,959,748** | **2,640,454** | **-319,294** | 2,960,000 |
| goat.bot-inspector | 21,901 | 21,814 | -87 | 26,000 |
| goat.mcp-app | 7,655 | 7,666 | +11 | 8,500 |
| goat.media-studio | 22,441 | 21,492 | -949 (1,508 spare) | 23,000 |
| board-handoff-detail | 2,658 | 2,660 | +2 | 26,000 |
| live-voice-panel | 22,159 | 22,015 | -144 | 24,000 |
| live-voice-session | 20,917 | 18,367 | -2,550 (2,633 spare) | 21,000 |

Some starts save less, because `app/startContent.ts` or `main.tsx` loads what their first frame draws before it renders.
Largest state plus the static closure of those chunks, measured before the merge:

| Start | After gzip B | Change |
|---|---|---|
| cached thread with raw HTML | 2,688,758 | -270,990 |
| cached thread with a saved visual, generated media or a handoff | 2,665,641 | -294,107 |
| cached thread with both | 2,713,945 | -245,803 |
| hosted origin | 2,676,105 | -283,643 |

**What was cut, against the plan.** A, B, C, D, E and H landed. F was dropped, because #7347 moves the same bot surfaces. G
(popovers) and I (moving English keys) were not needed. Two cuts replaced them:
- `vite-plugin-pure-contracts.ts` marks the contracts package's top-level initializers as pure in the web build, so a kept
  module no longer ships every schema in it. About 50,000 B in every state. Contract sources are unchanged. A test fails when
  a contracts module gains a top-level statement other than the four loops that fill lookup maps.
- The thread's version control actions load on demand. Their loading row is the one the first frame already drew while the
  host read the repository's status.

**Effects.** 126 to 99, justified 395 to 394, no new suppression. 27 were replaced: 7 by the shared window and document listener
hooks, 6 by ref callbacks with a cleanup, 12 by store subscriptions that hold what they read, 1 by watching the store from the
handler that asks, and 1 was unused. Dropped from the audited list: `BotChat` 356 (three open pull requests change the file),
`useThreadSelectionModes` 104 (it writes storage), `ThreadColumn` 212 (its flag decides behaviour), `useNarrowViewport` 68 (its
query changes without a media event), `PreviewSessionStack` 389, `NewThreadCanvas` 41 and `ThreadSidebarProjectsView` 577.

**A trap worth knowing.** `useSyncExternalStore` with a value that returns to its old one in the render it causes does not
update: React drops a render in which no hook changed. The first version of the steer hand-off did that and a queued steer never
reached the banner. `steerFlash.test.tsx` caught it, and `useNowAfter` is the hook for that case.

**Streaming.** Confirmed by a test that fails without the change: a due tool output batch and a text delta woke every listener
twice in one frame. The batch now joins the next frame, and a second timer tells the listeners when the window hides first. Text
was already batched per frame. Read, not measured: Live transcripts publish on a fixed interval (`voice/liveVoiceTimeline.ts`),
terminal output is paced by its own frame scheduler (`terminal/ghostty/outputPacer.ts`), and agent cursors publish per event to
their own few subscribers. None was changed.

**Code review** (independent, Opus 5.6 high). Round 1: FAIL with two P1, both in recovery after a chunk failed once. A retry brought back
an approval without its buttons, and a message that needed the HTML parser kept its failure notice. Both are fixed with tests that
fail without the fix, and so are its two P2 and three P3. Round 2: PASS, zero P0 and P1. Its one P2, a retry test that timed out on a
busy machine, is fixed.

**Media Studio, second pass.** The goal asks each chunk to gain 1,500 B, and Media Studio had gained about 1,000 B. A tile's hover actions and
the mask button now load with the page's other on-demand parts, the provider actions with their panel, and `onDemand.ts` replaces
three copies of one loader. Spare room went from 559 B at the start to 2,132 B. A separate review of that change found one P1: the shared
loader tells its readers about a failure, and the gallery then fetched the running job's card again without end. Fixed with a test that
counts 21 fetches without the fix and 1 with it. Round 2: PASS.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/10be33ec` | ROADMAP-7115-WEB-DIET | this entry | code at `f6101112e6`, from `039284051d`, with goat2 merged at `14b6531ca4` (2026-12-25) |

## Verification Proofs
- `pnpm check:ratchets`, `check:frontend`, `check:i18n`, `check:parity`, `lint:oxlint` and
  `node scripts/check-discipline.ts origin/goat2 HEAD`: pass.
- Web unit projects, whole suite in four shards at 605e8216fc: 12,302 passed, 3 skipped, 0 failed, with the system git first in PATH. (This
  machine's git wrapper does not run in the environment of cloudHandoff.git.test.ts, which is untouched here.) Only the needs-you retry test
  changed after that run.
- Client package, whole suite after the merge: 4,225 pass. Contracts agent surface 54 and shared markdown 339 passed before it.
- After the Media Studio pass: 74 unit tests of its folders, the smoke test and the repository checks pass. Of its 15 browser tests 14 pass:
  the German label test in `MediaStudioSilhouette.browser.test.tsx` fails on the development machine, and on plain goat2 there too. It passed there earlier the same day, and what changed is not known.
- Browser project after the fixes and the merge, with the pinned test browser: the 60 files that name the changed surfaces, 447 tests, pass.
- Browser project, before the review fixes and the merge: the 62 files that use changed surfaces. 34 passed with the desktop browser and the other 28 (212 tests) with the
  pinned test browser. With the desktop browser those 28 fail on the base commit too.
- `e2e/deferred-surfaces.spec.ts` against the production build, Light and Dark: 8 passed.
- `e2e/lazy-routes-smoke.spec.ts`: fails here and on the base commit alike (it looks for a Settings button named About).
- Web types: the native TypeScript check shows no new error after the merge. The official command did not finish after it, because this
  machine ran out of memory. Before the merge it reported six errors, all in untouched files.
- NOT RUN: the rest of the browser and end-to-end suites, a desktop build, and a real hosted sign-in or Live call.

## Open Gaps
- Ceilings stay as they were, on request, so open pull requests keep the room. Until they are lowered nothing holds these gains.
- The guard still measures five start states. The conditional starts above were measured by hand and have no ceiling.
- Media Studio has no end-to-end check, because the demo has no media host. Its unit tests cover the late model list.
