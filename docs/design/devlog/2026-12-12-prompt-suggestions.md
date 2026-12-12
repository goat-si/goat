# Next-prompt suggestions (2026-12-12)

Status: plan, pre-build audit pending. Base `origin/goat2` 79a6a9a942a.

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

## Verification

Rust: silence filter table; clear-on-events; Track B pressure/setting/abort guards and the settle replacement;
Claude fake-CLI passthrough; contracts round-trip + regenerated bindings. TS: hostStore frame; web editor
Tab/ArrowRight/Esc/typing/no-send; mobile chip fill/dismiss; SETTINGS_ACCESS parity; `pnpm check:i18n`;
reactCompilerCoverage, colorClassCoverage. Gates: cargo fmt, targeted cargo test, clippy -D warnings, web and
mobile typecheck and tests, check:ratchets, check-discipline.

NOT RUN yet: everything above (plan stage).
