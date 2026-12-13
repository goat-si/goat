# Mobile GOAT Bot One-Line Header & `@bot` Avatar Mention Chips

## Goal
Simplify the top area of the mobile GOAT Bot chat screen (`apps/mobile`) from 3 stacked rows into ONE clean top header line, and fix `@bot` mentions in the composer so they render with the bot's own avatar/logo instead of a generic file icon:
1. **Remove the top bot chip row (`MobileBotTagBar`) + its bottom divider**: switching bots is done by going back to the Bots list.
2. **One-line top header**: place `+` (New chat) directly next to the bot name pill in the very top header on iOS (`GoatBotHeaderFace`) and Android (`MobileBotHomeChip`).
3. **Reopen closed chat (`↺`)**: the `↺` icon in the old 3rd row is `goat-bot-chat-reopen` ("Reopen closed chat", shown only when a closed chat tab exists — feed refresh is already pull-to-refresh). Keep it compact and reachable on the same top header line (`arrow.counterclockwise` beside Search on iOS/Android) only when `tabs.canReopen` is true. Show `MobileBotChatSwitcher` only when `tabs.chats.length > 1` (tab chips only, zero duplicate `+`/`↺`).
4. **`@mention` tagging & real bot avatar chips**: ensure `@` autocomplete in the composer lists other bots first with their real avatars (`GoatBotFaceAvatar` in `GoatBotSuggestTray`) and inserts `@<handle> ` directly into the composer. In the native composer editor (`GoatComposerEditor` iOS Swift & Android Kotlin), recognize bot `@<handle>` mentions and render the bot's own avatar/logo (GOAT head, preset shapes + color, emoji/initial, or custom avatar image) + `@<handle>` in monochrome foreground ink instead of a cyan file-document icon.
5. **Verify host `@bot` routing honestly**: inspect and report exact host behavior for `@<bot>` messages sent in bot chat.

Work class: **C3** (multi-file mobile UI, native iOS/Android composer chip rendering, `@` mention logic, i18n/ratchet invariants, Release Hermes simulator verification).

## Baseline & Host Routing Verification
Baseline commit: `40f22ea4d87` (`origin/goat2`, 2026-12-13).
- `scripts/disk-preflight.sh` -> ok (`322 GB free`, `dev-machine-check: ok`).
- **Host `@bot` routing check**: Inspected `apps/mobile/src/features/goat-bot/useMobileGoatBotSession.ts:969-978`, `crates/goat2-host-core/src/core/commands/execute_2_3.rs:689-795`, `crates/goat2-host-bot/src/bot/brief.rs`, and `crates/goat2-host-ports/src/bot/prompts.rs`. Sending `@셔플 ...` submits the literal text `@셔플 ...` via `send_input` to the current chat's bot thread (`sendBot.threadId`). There is no deterministic host-side parser that intercepts `@<bot>` and re-routes it to another bot's session thread; the receiving bot reads `@셔플` in the prompt text (identical to how `MobileBotTagBar` + `composeTaggedBotMessage` worked previously).

## 4-Layer Vertical Wiring Plan

| Layer | Files | Responsibility & Contract | Proof |
|---|---|---|---|
| **1. Pure Logic** | `apps/mobile/src/features/goat-bot/goatBotAtTag.ts`, `goatBotComposerTriggers.ts`, `apps/mobile/src/lib/composerBotMentions.ts` (new) | Keep `formatGoatBotAtHandle`, `selectActiveRosterBots`, `selectBotTriggerTargets` (other bots first). Show up to 3 bots on bare `@`; include bot avatar/color/role/avatarImageUrl/avatarCrop on `GoatBotSuggestion`. Build `buildComposerBotMentionMap` + `resolveComposerBotChip` mapping `@<handle>` to native vector face / custom avatar URI / glyph badge + neutral monochrome label. | Unit tests (`goatBotAtTag.test.ts`, `goatBotComposerTriggers.test.ts`, `composerBotMentions.test.ts`) red -> green. |
| **2. Native Composer Chip Contract** | `apps/mobile/src/native/GoatComposerEditor.types.ts`, `GoatComposerEditor.ios.tsx`, `GoatComposerEditor.native.tsx`, `GoatComposerEditor.tsx`, `apps/mobile/modules/goat-composer-editor/ios/GoatComposerEditorView.swift`, `apps/mobile/modules/goat-composer-editor/android/.../GoatContextChip.kt`, `GoatComposerEditorView.kt`, `GoatChipIcons.kt` | Pass optional `botMentions` to `ComposerEditor`. When an inline `@mention` matches a bot handle, emit `type: "bot"`, `label: "@<handle>"`, monochrome ink `accent`, `tintsIcon: false`, and `botAvatar` descriptor (vector paths/ellipses/capsules, glyph badge, or custom `iconUri` + crop). Render crisp bot faces natively on iOS (`UIGraphicsImageRenderer`) and Android (`Canvas`/`Path`). | `GoatComposerEditor.ios.test.tsx`, `GoatBotComposer.test.tsx`, Release iOS Simulator visual proof with `@셔플` / `@New-bot` / `@GOAT`. |
| **3. Client UI (One-Line Header & Tray)** | `GoatBotScreen.tsx`, `GoatBotFace.tsx`, `MobileBotHomeChip.tsx`, `MobileBotChatSwitcher.tsx`, `BotFindHeaderButton.tsx`, `GoatBotComposerPane.tsx`, `GoatBotComposer.tsx`, `GoatBotSuggestTray.tsx`, delete `MobileBotTagBar.tsx` | Remove `MobileBotTagBar` + divider. Place `+` (New chat) beside the bot name chip in iOS `GoatBotHeaderTitle` & Android `MobileBotHomeChip`. Place `↺` (Reopen closed chat, only when `canReopen`) compactly in the same header line (`BotFindHeaderButton` / Android trailing). Render `MobileBotChatSwitcher` only when `tabs.chats.length > 1` (tab chips only). Show `GoatBotFaceAvatar` in `GoatBotSuggestTray` bot rows; insert `@<handle> ` directly on pick. | `GoatBotScreen.atTag.test.tsx`, `MobileBotChatSwitcher.test.tsx`, `GoatBotFace.motion.test.tsx`, `MobileNeedsYouStrip.test.tsx`, `colorClassCoverage.test.ts`, `reactCompilerCoverage.test.ts`, `hermesRuntimeSafety.test.ts`. |
| **4. i18n, Ratchets & Simulator Evidence** | `apps/mobile/src/i18n/translations/*.json` (if needed), devlog | Keep i18n, ratchets, typecheck, discipline green; avoid `GoatBotMarkdown.tsx` and `GoatBotTimelineRow.tsx` (#5859 overlap). Boot Release Hermes on `GOAT Dev iPhone` paired via `mobile-paired-e2e.ts --platform ios --open-bot`, capture before/after (dark + light + narrow width + `@bot` chip in composer), upload via `scripts/pr-evidence-upload.sh`, open PR against `goat2` without merging. | Fresh exact-head outputs + uploaded simulator screenshots + PR URL. |

## Zero-Overlap Boundary
Do NOT edit `GoatBotMarkdown.tsx` or `GoatBotTimelineRow.tsx` (in-flight lane for #5859).

## Decisions
- **2026-12-13 (P)**: Keep `↺` (`Reopen closed chat`) reachable on the same top header line when `tabs.canReopen` is true, using SF Symbol `arrow.counterclockwise` beside Search (and pull-to-refresh continues to handle chat refresh). When no closed tabs exist, the right side stays Search-only.
- **2026-12-13 (P)**: Represent bot faces in native composer tokens via a structured `botAvatar` vector/glyph/image payload derived from the single-source `@goat2/bot-face/shapes` and `@goat2/client-runtime/goatBot` definitions so Swift and Kotlin render exact faces (GOAT head, all 16 preset shapes, custom images, emoji/initials) with zero duplicated shape tables and zero network latency.
- **2026-12-13 (A-Gate Resolution)**: Independent read-only A-Gate audit surfaced 5 P0s and 5 P1s, all adopted before Phase B:
  - **P0-1 (frontend-layer allowlist)**: Prune stale `MobileBotTagBar.tsx` entry via `python3 scripts/check-frontend-layers.py --prune`.
  - **P0-2 (unwired seams)**: Remove unused `composeTaggedBotMessage`, `hasGoatBotAtTag`, and `selectTopTagBarBots` exports from `goatBotAtTag.ts`.
  - **P0-3 (iOS trailing chip preservation)**: Update `GoatComposerEditorView.swift` `trailingInlineSource` check to include `attachment.token.type == "bot"`.
  - **P0-4 (zero raw hex literals)**: Keep `apps/mobile/src/lib/composerBotMentions.ts` strictly free of hex/rgba literals (`FE-COLOR-TOKEN-01`); derive all colors from `@goat2/bot-face/shapes`, `@goat2/client-runtime/goatBot`, and mobile theme variables.
  - **P0-5 (arc-free vector primitives)**: Emit `botAvatar` with `M/L/C/Z`-only `bodyPaths`, `bodyEllipses` (for GOAT head oval `{ cx: 12, cy: 13, rx: 6.5, ry: 7.1 }`), and capsule `eyes` `{ cx, cy, rx, ry, rotateDeg }` so Swift/Kotlin draw exact faces with zero SVG arc parsing.
  - **P1-1..P1-5**: Always render `<NativeStackScreenOptions>` in iOS `BotFindHeaderButton` (including empty `[]`); gate `showChatSwitcher` on `chatTabs.chats.length > 1` so `hasIosTopChrome` stays `false` for 1-chat bots; reserve native icon slot for `botAvatar != null` and use Kotlin `data class` + `List` for `ComposerToken` equality; support synchronous `file://` and `data:image/` custom avatar URIs with vector/glyph fallback; update all 3 `GoatComposerEditor` wrappers; normalize `@handle` with `.normalize("NFC").toLowerCase()` without `basename`; add `numberOfLines={1}` + width bounds + `optionsVersion` fields to iOS/Android headers.
- **2026-12-13 (C-Gate & Simulator E2E)**:
  - Independent read-only C-Gate diff review ran 2 rounds: Round 1 surfaced 3 P1s (residual multi-token `@` trigger keeping `GoatBotSuggestTray` open after picking a bot; `GoatBotSuggestTray` passing color names directly instead of `resolveFaceColorHex`; Android `setSelection` re-entering edit listener without `applyingNativeValue` guard) and 3 P2/P3 polish items — all fixed; Round 2 returned `APPROVE`.
  - Live iOS Simulator E2E caught a real UX bug: `dismissedTriggerKey` stayed pinned to `"@:0"` when the draft cleared externally (chat tab switch or send) without blur, preventing the next `@` at index 0 from opening the tray. Fixed in `GoatBotComposer.tsx` (keyed `dismissedTrigger` on `{ key, revision, minLength }`, cleared on external change / backspace below `minLength` / residual-empty bot pick) with a red -> green regression test in `GoatBotComposer.test.tsx`, then rebuilt Release Hermes and verified live on `GOAT Dev iPhone`.

## Verification Proofs
- **Baseline & merge**: branched from `origin/goat2` (`40f22ea4d87`), merged `origin/goat2` (`9385f919b0d`).
- **Disk preflight**: `scripts/disk-preflight.sh` -> PASS (`322 GB free`, `dev-machine-check: ok`).
- **Red -> Green regression proofs**:
  - `apps/mobile/src/lib/composerBotMentions.test.ts`: failed RED before implementation -> 6/6 GREEN after.
  - `apps/mobile/src/features/goat-bot/GoatBotComposer.test.tsx` (`reopens the @ bot tray after picking a bot and then clearing externally or backspacing to @`): failed RED before `dismissedTrigger` fix -> 18/18 GREEN after.
- **Focused mobile unit + React + invariant suites**:
  - `pnpm --dir apps/mobile exec vitest run src/lib/composerBotMentions.test.ts src/features/goat-bot/goatBotAtTag.test.ts src/features/goat-bot/goatBotComposerTriggers.test.ts src/features/goat-bot/GoatBotComposer.test.tsx src/features/goat-bot/GoatBotScreen.atTag.test.tsx src/features/goat-bot/MobileBotChatSwitcher.test.tsx src/features/goat-bot/GoatBotFace.motion.test.tsx src/native/GoatComposerEditor.ios.test.tsx src/features/goat-bot/MobileNeedsYouStrip.test.tsx src/colorClassCoverage.test.ts src/hermesRuntimeSafety.test.ts src/i18n/catalogs.test.ts` -> **12/12 files, 124/124 tests PASS**.
  - `pnpm --dir apps/mobile run typecheck` -> **PASS (0 errors)**.
  - `pnpm check:ratchets` -> **PASS (`frontend-layer-violations: 0 / 0`, 7 ratchets improved)**.
  - `pnpm check:i18n` -> **PASS (9 languages, 10,465 keys, 0 missing keys, 0 problems)**.
  - `apps/mobile/src/reactCompilerCoverage.test.ts` -> all touched files 0 bailouts (1 pre-existing bailout on untouched `MobileBotChannelsByobParts.tsx:253` from `origin/goat2`).
- **Release Hermes iOS Simulator E2E (`GOAT Dev iPhone`, paired via `scripts/mobile-paired-e2e.ts --platform ios --name bot-hdr --open-bot`)**:
  - `xcodebuild -scheme GOAT2Dev -configuration Release -sdk iphonesimulator ... build` -> **BUILD SUCCEEDED** (dev-channel `GoatPen.xcframework`, Release Hermes bundle).
  - App launched past splash screen into live UI with 0 JS errors.
  - Driven via GOAT Phone Use (`screen.phone()`) and visually verified:
    - One-line header (`<`, `[🐐 GOAT v]`, `[+]`, `[🔍]`) with zero bot chip row and zero divider.
    - `+` New chat opens a second tab; closing it exposes compact `↺` (`Reopen closed chat`) grouped beside `🔍` on the same top header line (61 pt clear gap, zero overlap).
    - `@` autocomplete tray shows real bot avatars (`@New-bot` orange cloud, `@셔플` yellow squircle, `@GOAT` white goat head).
    - Picking `@셔플` renders `[yellow squircle] @셔플` inline in neutral monochrome ink (no generic file icon); switching to `셔플` via Back and picking `@GOAT` renders `[white goat head] @GOAT` inline.
    - Light mode verified with one-line header (`<`, `[🐐 GOAT v]`, `[+]`, `[🔍 ↺]`) and inline `[yellow squircle] @셔플` chip.
  - Simulators shut down (`xcrun simctl shutdown all`) and scratch host stopped cleanly after capture.
- **Zero-overlap boundary**: `GoatBotMarkdown.tsx` and `GoatBotTimelineRow.tsx` untouched (`git diff --name-only origin/goat2`).

## NOT RUN
- `NOT RUN:` Android emulator & Gradle Kotlin compile/runtime build for `apps/mobile/modules/goat-composer-editor/android/...` (Android builds run on `lidge` via `ci:mobile` / `scripts/android-build.sh`; Swift + Kotlin share the same `botAvatar` contract, covered by TypeScript contract tests and `ci:mobile` on PR).
- `NOT RUN:` Separate narrow-width `iPhone 17e` simulator screenshot (`iPhone 17e` refused `phone.claimControl()` with `control_lock_denied` in Phone Use; `GOAT Dev iPhone` `402pt` verified with 61 pt gap between `+` and `[🔍 ↺]`, and `GoatBotHeaderFace` dynamically clamps `titleMaxWidth = Math.max(120, Math.floor(windowWidth - (trailingCount >= 2 ? 204 : 144)))` with `numberOfLines={1}`).
- `NOT RUN:` Full Rust workspace test suite (zero Rust files touched; `ci:mobile` covers mobile PR gates).
- `NOT RUN:` Live LLM multi-bot delegation turn (scratch host uses deterministic `Replay (dev)` provider; host `@bot` routing verified by source inspection of `useMobileGoatBotSession.ts` and `crates/goat2-host-core/src/core/commands/execute_2_3.rs`).
