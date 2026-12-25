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

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/10be33ec` | ROADMAP-7115-WEB-DIET | this entry | from `039284051d` (2026-12-25) |

## Verification Proofs
Baseline only so far. NOT RUN: typecheck, lint, unit, browser and Playwright suites, Light and Dark captures.

## Open Gaps
- The estimates above must be replaced with measured results per cut.
