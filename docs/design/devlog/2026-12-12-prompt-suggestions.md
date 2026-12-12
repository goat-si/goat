# Next-prompt suggestions (2026-12-12)

Status: built, reviewed (two rounds), ready. Base `origin/goat2` 79a6a9a942a.

## Goal

After a turn completes, the composer offers one short predicted next prompt. Web and desktop show it as
ghost text inside the empty composer (Tab or ArrowRight inserts it, Esc or typing dismisses it). Mobile
shows a neutral one-row chip above the composer (tap fills the composer, x dismisses it). Nothing is ever
sent on the person's behalf.

Class C4: a new wire frame and a new host setting (public contracts), a new engine event, a new
background provider job. Full plan, independent audit before build, C-gate review after build.

## Contracts

1. `goat2_contracts::PromptSuggestion { text, sourceRunId, generatedAt }` (Rust, ts-rs, JSON Schema).
   The source is the run id (GOAT 2 has runs, not turns); the clients key dismissal on it.
2. New non-stored `HostFrame::PromptSuggestion { machine?, subId, threadId, suggestion: PromptSuggestion | null }`
   in `subscribe/host_frame_cards_threads.rs`, modeled on `ThreadUsage` (live only, never in goat.jsonl, never on
   the card). `null` clears. Older clients ignore an unknown frame type (wire.ts frame table gains it).
3. `ThreadLive::PromptSuggestion(Option<PromptSuggestion>)` in `goat2-host-api`; `host-ws/thread_feed.rs`
   forwards it, and after `thread_caught_up` sends the thread's current suggestion (as `agent_cursor` does), so
   a reconnect or a second device sees it.
4. Host setting `promptSuggestions: bool` (default true) on `HostSettings` and the `update_settings` frame
   (flat key, the settings file convention; it is the "composer prompt suggestions" switch), TS
   `packages/contracts/src/settings.ts` + `ServerSettingsPatch`, `SETTINGS_ACCESS.promptSuggestions = agent`,
   `packages/goat2-client/src/settings.ts` default, host control/CLI settings parsing where every bool is listed.
5. `EngineEvent::PromptSuggestion { turn_id, text }` in `goat2-engine-api` (every exhaustive match updated);
   `SessionSkills` gains `prompt_suggestions: bool` (the per-session engine switch; SessionSkills is Default, so
   no literal churn across ~70 SessionSpec sites).

## Host (crates/goat2-host-core, new module `prompt_suggestions`)

- State: `Mutex<HashMap<ThreadId, PromptSuggestion>>` on the host; `set`/`clear` publish
  `ThreadLive::PromptSuggestion`; `current(thread)` for the subscribe replay.
- Clearing, from `publish_inner` (one observer over appended lines): `input.accepted`, `run.started`,
  `request.opened`, a `thread.changed` that sets plan interaction mode, archive, a `run.finished` that is not
  `completed`. Dismissal is client-local (keyed by sourceRunId); the host keeps no per-person state.
- Track A (Claude native): `EngineEvent::PromptSuggestion` from the actor -> silence filter -> set, only when the
  setting is on, the run it names is the thread's last finished run, it completed, no ask is open and plan mode is off.
- Track B (fallback): on `run.finished { completed }` for a non-bot-or-bot thread whose engine did not deliver a
  native suggestion: one tracked task per thread (a newer run's finish replaces it), 400 ms settle, then 4 s more for a
  Claude session that asked for native suggestions; skip if anything cleared or replaced it meanwhile, if the
  setting is off, an ask is open, plan mode is on, or host pressure is critical; one host-wide slot
  (`Semaphore(1)`, its own, never a run or title slot); compact context = the run's last person message and the
  final assistant text, each capped; `factory.generate_text` on the background model route
  (`git_text::text_generation_route`), output schema `{suggestion: string}`, 5 s deadline; any error = silent
  no-op. A new input or run start aborts the task (AbortOnDrop, as title.rs).
- Silence filter (pure fn, unit tested): empty; "done"; meta text (nothing/no suggestion, bracketed or
  parenthesised whole text); error prefixes; assistant voice (Let me / I'll / I will / Here's / Here is / Sure /
  제가 ... 할게요 / 하겠습니다); praise and thanks (looks good, thanks, thank you, great, 좋아요, 감사합니다,
  고마워요); a question (ends with ? or ？); newlines; markdown (backticks, leading # - * >, **, links); more than
  12 words or 80 chars for non-CJK, more than 40 chars for CJK. Trims quotes and whitespace first.
  Language: the prompt tells the model to write in the person's language (last message's script).

## Claude (crates/goat2-engine-claude)

- `initialize` control request gains `promptSuggestions: true` when `SessionSkills.prompt_suggestions` is on (the
  SDK field; the CLI flag `--prompt-suggestions` is its print-mode twin, and GOAT runs the SDK protocol).
- `inner_turns` maps a `{type: "prompt_suggestion", suggestion}` line to `EngineEvent::PromptSuggestion` for the
  last finished turn; any other shape is ignored. Fake-CLI test.

## Web (apps/web)

- goat2-client `hostStore`: `ThreadView.promptSuggestion` from the frame (cleared on reset).
- `ComposerPromptEditor`: optional `suggestion` prop renders in place of the placeholder (same box, no layout
  shift, `text-muted-foreground`, 120 ms ease-out opacity), with a hairline `Tab` keycap button; Tab or
  ArrowRight on an empty editor inserts the text (no send), Esc dismisses, any typing hides it; `aria-live="off"`,
  `aria-description` "Press Tab to accept suggestion". No icon, gradient, colour or spinner.
- `V1ThreadComposer`: shows it only when the thread is idle (no active run), no open ask, plan mode off, composer
  empty, the setting on, and this sourceRunId was not dismissed here.
- Settings > General > Composer: "Prompt suggestions" switch (host setting), 9 locales.

## Mobile (apps/mobile)

- client-runtime goat2 projection: `promptSuggestion` from the frame.
- `ThreadComposer`: a neutral one-row chip above the composer (`numberOfLines={1}`, hairline border, no icons
  beyond the x), same gating; tap fills the composer draft (no send), x dismisses for that run.
- Settings > Keyboard ("Composer" settings live there on mobile): "Prompt suggestions" host switch, gt strings.

## Pre-build audit (A) and how the build answered it

Independent audit of the plan: 1 P0, 4 P1, 3 P2. Decisions:

- P0, mesh relay: a viewing host's relay of a remote thread ends the subscription on any frame type it does not
  know (`crates/goat2-host-ws/src/ws/remote_thread.rs`, the live-frame allowlist). The suggestion frame is sent only
  on client sockets (the person's UI and phones, `thread_feed.rs` `local_ui`), never on a `/mesh/thread` peer
  stream (`peer/thread.rs` subscribes with `local_ui = false`). An older viewer host therefore never sees it.
  Limitation: a thread opened on another machine through the mesh shows no suggestion; that needs a
  capability-gated opt-in on the peer thread stream (like the zstd opt-in) and is a follow-up.
- P1, run identity and late events: the host keeps one entry per thread with the run a suggestion may follow
  (`eligible`). Every input, run start, ask, plan-mode switch, archive or a run that did not complete clears it under
  the same lock that `offer_prompt_suggestion` checks, so a late native event or fallback answer for an older run
  is dropped. Claude's `turn_id` maps to the run through the actor (`last_finished_turn`), set before the run's
  `run.finished` is published; the actor handles events in order. Offers also check the fold (no active run, no
  open request, no queued input) and the card (not archived, not plan mode).
- P1, fallback cost and exposure: the owner asked for default on, so the setting defaults to true. The fallback runs
  only for a run a person started (`run_context` needs a `user` input; schedules, system input and child reports
  get no call), has its own one-call host-wide slot, re-checks critical pressure and eligibility after taking the
  slot, skips when a native suggestion was stored, and sends only the person's message and the final answer, both
  secret-redacted; the answer is redacted and filtered again. A host that is shutting down starts no fallback.
- P1, phone policy: a phone may write `promptSuggestions` on this machine only (alone or with its notification
  fields, scope `settings:write`); a remote machine target or any other field keeps the frame local-UI only.
- Owner decision, agent access: the owner's spec makes `promptSuggestions` agent writable (`SETTINGS_ACCESS`,
  host `AGENT_WRITABLE_KEYS`, the MCP settings schema). The audit preferred person-only; turning it on only
  restores the default, and the background route is the one thread titles already use.
- P2, session switch: `SessionSpec.prompt_suggestions` (set from the host setting at session start) instead of
  `SessionSkills`, so Claude asks for native suggestions by default.
- P2, exhaustive surfaces: the new engine event is handled in the Codex retargeting, SDK secret redaction, the
  actor's wait accounting and the thread feed.

Scope: the thread composers (web `ComposerPromptEditor` in the thread column, mobile `ThreadComposer`). The GOAT
Bot chat composers are separate components and show no suggestion yet.

## Post-build review (C) and verification

The C-gate ran on Codex `gpt-6.1-terra` at xhigh: the requested reviewer (Grok 4.7) answered HTTP 402, its usage
balance exhausted. Round 1 found 0 P0, 2 P1, 2 P2; round 2 found 1 P1. All were fixed with tests:

- P1, a late Claude suggestion (the line names no turn) could land on a newer turn:
  `crates/goat2-engine-claude/src/engine/prompt_suggestion.rs` counts every older suggestion still owed when a
  turn starts and drops those first, and any that arrives while a turn runs. When an older one never comes, a newer
  turn's suggestion is dropped instead and the host's fallback runs for that run.
- P1, a store and a clear could reach clients out of order: the book calls its publish and clear callbacks under
  its own lock (`crates/goat2-host-kit/src/background_text.rs`) and reads the setting there too. Lock order is
  book, then the thread's live channel.
- P2, the fallback read only the last 200 lines: `read_run_context` reads back up to 16 pages of 512 until the
  run's start and its inputs are in reach.
- P2, a fallback answer could replace a native suggestion that came during the call: the book refuses it.

Ratchets: the feature keeps `host-core-src-lines` (119,808 of 119,810) and `host-core-inner-fields` (60 of 61)
by moving the suggestion book and the title message reader (pure) into goat2-host-kit and grouping the title slot,
title job set and suggestion book as one `Inner.text_jobs`.

Verified on the branch head (commands in the pull request): `cargo fmt --all --check`, `cargo check --workspace
--all-targets`, clippy `-D warnings` on the 11 changed crates, the changed crates' tests (goat2-contracts with
regenerated bindings, host-kit, host-ports, host-mcp-dispatch, host-ws, engine-claude, engine-api, engine-sdk,
engine-codex, host-core) and the goat2-host settings, title and worktree tests; `pnpm -r typecheck`, web unit
suites, mobile suites (including React Compiler, colour class, legend list and startup graph coverage),
client-runtime and goat2-client suites, `pnpm check:i18n`, `pnpm check:ratchets`, `node scripts/check-discipline.ts`.

Failing before and after this change (same failures on `origin/goat2` da5f0d84b23): engine-claude
`skill_discovery` (2) and engine-codex `engine` session-allowance tests (3).

NOT RUN: a live Claude CLI (its sign-in on this machine has expired; the fake CLI wire test covers the passthrough);
web light/dark screenshots (the browser test project has no Tailwind, so a capture there does not show the real
styling); the mobile Hermes simulator screenshot (taken on the local Mac for the PR head).
