# Shared core: cross-thread targets, titles from the feed, Korean bot addressing

## Goal

One set of rules for the threads a turn reached, the titles the loaded feed gives them, and the bot a typed `@name`
means. The native apps call it through UniFFI (their adoption is the next pull request) and the web calls the TypeScript
twin. A `thread.send` card from an older host gets its title without a request, and its text without secrets.

## Baseline & Audit Evidence

Baseline `8b5d929483` (`goat2`, 2026-12-23). Read in the code at that commit, and for the native rules at `3a610d73ec`
(iOS) and `a6914dcd7a` (Android), which are not merged.

- There is no WebAssembly client. `packages/goat2-client` is a TypeScript twin of `crates/goat2-client-core`, held to it by
  `scripts/client-parity-pairs.json` and shared golden vectors.
- The collector existed five times: `turn_thread_cards.rs`, `packages/shared/src/turnThreadTargets.ts` (no importer left),
  `apps/web/src/components/chat/turnThreadTargets.ts` with `goatThreadCalls.ts`, `TurnThreadCardsLogic.kt` and
  `TurnThreadCardsView.swift`.
- `turn_thread_cards.rs` put a call's own text into `message_preview` without taking secrets out, and dropped the title a
  send's stored row carries.
- iOS and Android each had a title index over the feed. Android also matched machines and preferred a title over a
  sender's label.
- iOS and Android each had the Korean particles, and differed. iOS also read `에겐` and `한텐`. For `@GOAT에게서` iOS refused
  the message as an unknown bot, Android left it in its chat. Neither could address a bot whose name has a space.
- The web never reads a typed address. A recipient is always picked from the `@` menu, which found no bot for `@GOAT에게`.
- The web and iOS write a mentioned bot as `[Bot: Ops](thread:…)`. The core wrote `[Thread: Ops](thread:…)`.

## Decisions

Work class C3.

- The twin pattern stays. No WebAssembly toolchain (confirmed by the coordinator, 2026-12-23).
- `collect_cross_thread_targets` takes the loaded feed in order and fills titles. `collect_turn_thread_targets` keeps its
  signature and answers, so the native apps can move in their own pull request.
- The feed is a list of three kinds of row: a turn item, a message the host or an agent wrote, and a name the app already
  read. A person's message is never passed, because a person can paste a report header.
- A title belongs to a machine and a thread id (asked for by the coordinator, 2026-12-23). When the feed knows an id from
  different machines, only the asked machine's own names count, and a lookup without a machine finds nothing. While it
  knows one machine or none, the newest title wins. This is stricter than Android, where a title without a machine
  could reach any of them. A sender's label counts only without a title.
- `에게서` and `한테서` follow Android: the message talks about the bot and stays in its chat. `에겐` and `한텐` follow iOS.
- The longest name wins, so `@Ops Night에게` reaches "Ops Night" when a bot "Ops" exists too. A bot's own name goes before
  a particle, so a bot called "친구에게" stays reachable.
- A known name can also end at `!`, `?`, `;`, a full stop at the end of a sentence, and their full-width forms. A name no
  bot has is refused only where both apps refused it, in front of a space, a comma, a colon or the end.
- Names go in tiers over all bots, the name before the handle before the id, because the main bot keeps the id "goat"
  when it is renamed. When several bots have the name, the answer is `Ambiguous` and the app refuses to send. Both native
  apps took the first bot in the list.
- Redaction runs before shortening and is the core's diagnostics redactor, with more prefixes, names and link schemes. It
  is strict: in "a basic check" the word after "basic" goes too. Only a send whose host sent no preview is affected. It
  does not know a secret named in Korean ("비밀번호: …") or one with no recognisable shape.
- The TypeScript twin leaves out what only the native apps show (call kind, subagent, model, provider), and the web makes
  the missing preview when it draws the card, in its own chunk. The first screen had 764 B left under its budget.
- To stay under that budget the link pull request dialog, which opens from one palette item, became its own chunk with the
  existing `deferredDialog` and idle preload.
- The web uses the particle in its `@` menu. It does not start to route a typed address on send: that would be new
  behaviour, not shared logic.

## Active Branches/SHAs

| Branch | Scope | Tip |
|---|---|---|
| `feat/core-cross-thread-infeed-ko-parser` | This entry | See the pull request |

## Diff review

Round 1, independent reviewer (Opus 5.6, high), 2026-12-23, on `5118578277`. FAIL with one P1, seven P2 and four P3.

- P1, fixed. A name several bots share went to the first of them, and an id could win over another bot's name.
- P2, fixed. Secrets that survived both redactors, inputs only one of them caught, titles from another machine, tool names
  only one side knew, `goat_call` arguments as JSON text, a lost first line and repeated redaction on the web.
- P3, fixed. A lost dot, one bot id on two machines, a case named `None` (now `StayInChat`) and a comment that promised more
  than the code.

Round 2, same reviewer, on `362959fb03`. PASS with no P0 or P1, three P2 and four P3.

- P2, fixed after the review with vectors. Rust did not say that a placed local card is on this machine, so the first
  title fix worked in TypeScript only. A stray quote in front of a quoted name leaked its value in Rust. A preview chunk
  that fails to load now leaves the generic line instead of failing the page.
- P3, fixed. Users in links of any scheme, more variable names and prefixes, a hyphen in a private key's label, counts and
  scopes that were redacted, and JSON text inside a call read by one side only. Left open: `password=<value>` with angle
  brackets.

## Verification Proofs

On `453d5c4501` (the branch with `goat2` at `3c7479401e` merged in), 2026-12-23, Linux. Only this entry changed after that commit.

| Command | Result |
|---|---|
| `cargo test -p goat2-client-core -p goat2-client-ffi --no-fail-fast` | 1460 passed, 1 failed (see below). On `c6ccb3d44d`, before the merge, 1423 passed, 0 failed |
| `cargo clippy -p goat2-client-core -p goat2-client-ffi --all-targets -- -D warnings` | clean |
| `pnpm --filter @goat2/client test` | 3826 passed |
| `pnpm -r typecheck` | passed |
| web unit tests of `bot-home`, `components/chat`, `timeline`, `composer`, `state`, `palette`, `forge` | 2496 passed, 1 failed (see below) |
| web browser tests of the cross-thread rows, card preview and row overlap | 25 passed |
| `node apps/web/scripts/check-entry-bundle.mjs` | passed. Bots first screen 2,588,033 B gzip of 2,590,000 B |
| `pnpm check:parity`, `node scripts/check-discipline.ts origin/goat2 HEAD` | 0 findings |
| `pnpm check:ratchets` | `host-core-src-lines` is 88367 of 88000 in `goat2` itself. This branch changes no line there. All others passed |

Failures that the base `8b5d929483` has too, run there the same day:

- `pen_pairing_ffi` (`room_events_carry_their_room_id_…`) failed 2 of 40 runs at the base, and `pen_go_l2e` (`a_4429_on_one_relay_…`)
  4 of 40. `shutdown_ends_a_held_call_…` of the same file failed once on this branch and not at the base.
- `apps/web/src/timeline/ProofTimelineCard.test.tsx` fails every time at the base.

NOT RUN: the `@goat2/shared` tests (their runner needs Node.js 26.12.1, which this machine does not have; the change there
only deletes a module nothing imports), Swift and Kotlin bindings and builds, a live host, and the opt-in CI lanes.

### 2026-12-24: merged with a newer goat2, and the first screen over its budget

goat2 at 1af3058766 is over two first-frame ceilings by itself, and this branch adds 1 to 2 KB on top. Gzip bytes from
`node apps/web/scripts/check-entry-bundle.mjs`, observed on macOS:

| First frame | Ceiling | goat2 1af3058766 | With this branch | With the effort popover deferred |
|---|---|---|---|---|
| bots | 2,593,000 | 2,593,115 | 2,594,129 | 2,589,491 |
| bots with a worker panel | 2,603,000 | 2,603,670 | 2,604,653 | 2,600,014 |
| threads with a terminal drawer | 2,960,000 | 2,958,886 | 2,960,889 | 2,956,083 |

- No ceiling was raised. The composer's effort popover mounts only after a click on the model chip, and nothing else in
  the first frame needs its 26 KB of source. It now loads with the model picker, by the same `deferredSurface` and idle
  preload (`apps/web/src/providers/deferredModelPicker.ts`).
- This branch's share is the shared thread rules, which the first render of a thread needs, and three small modules that
  the deferred link pull request dialog shares with the first screen and that became chunks of their own.

## Open Gaps

- iOS and Android still run their own copies until the native pull request.
- The web ignores the `targetMachine` a `thread_created` item can name, because its GOAT 1 schema drops the field. It
  takes the machine from the launch call, as before.
- An opened bot card on the web shows the call's own text as the work log does, with nothing taken out.
