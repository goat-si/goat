# Android A4: the native Android look follows the iOS trunk

## Goal

Owner decision (2026-12-19): "Android should follow the Swift app to some degree instead of keeping the
stock native default set." This replaces the earlier rule "Material 3 components, no imitation of iOS".
Lane A4 ships the shared theme and components other Android lanes consume (deliverable 1), then
replaces the remaining stock Material chrome on the trunk outside the files lanes A1/A2/A3 rewrite
(deliverable 2). Behaviour and navigation stay the shipping React Native app's; Android platform
behaviour stays (predictive back, edge to edge, insets, IME, TalkBack, system pickers and permission
dialogs, ripple). Platform font, no new dependency.

## Baseline & audit evidence

- Base: `origin/goat2_native_android_trunk` @ `67b5a7b11abc` (observed, `git log -1`).
- Visual reference: `origin/goat2_native_ios_trunk` @ `ac3704be4bfd`, `apps/mobile-ios/Sources`
  (read: `DesignSystem/GoatTokens.swift`, `DesignSystem/GoatChromeComponents.swift`,
  `Features/Workspace/WorkspaceGlassChrome.swift`, `WorkspaceMuseDock.swift`, `WorkspaceRetainedSlots.swift`,
  `WorkspaceTabHeader.swift`, `WorkspaceCardPrimitives.swift`, `WorkspaceShellView.swift`,
  `Features/Library/LibraryTabView.swift`, `Features/Thread/ThreadComposerComponents.swift`,
  `Features/Thread/ComposerPickerState.swift`).
- Baseline gate (observed): `:app:testDebugUnitTest :app:assemblePreviewDebug` exit 0 on the base.
- Inferred from reading code: the Android default palette had drifted from the iOS palette (dark card
  `#141418` vs iOS `#24262C`, ink `#0D0D0D` vs `#15171B`, sheet radius 28dp vs 20pt), the shell used
  stock `NavigationBar`/`NavigationRail`, and `ui/components` had only a search field, filter pill, badge,
  banner and state card, all on stock Material controls.

## Decisions

1. Default palette values move to the iOS `GoatColorPalette` (`GoatTokens.kt`); new derived roles
   (`icon`, `iconMuted`, `hairline`, `sheet`, `dockSelectedPill`, `cardAlt`, `glassTint`, `glassBorder`)
   are extension properties so the six curated palettes and Material You dynamic colour stay consistent
   without widening `GoatColorTokens`.
2. Radii, layout, glass, composer and type tokens live in `ui/theme/GoatChromeTokens.kt`, each citing its
   Swift `file:line`; `IosParityTokensTest` asserts every mirrored value with the same citation.
3. Floating chrome is a translucent tint of the card colour + hairline + top highlight + soft shadow drawn
   outside the shape only. No backdrop blur: Compose has no cheap backdrop blur for in-window content.
4. Touch floor stays 48dp (Android) where iOS uses 44pt; the segmented track grows from 44 to 48dp.
5. Sheets keep material3 `ModalBottomSheet` (system drag, scrim, predictive back, IME insets) restyled
   with 20dp top corners, the iOS sheet colour and a 36x5 grabber.

## Token mapping (Android <- iOS)

| Android token | Value (Light / Dark) | iOS source |
|---|---|---|
| `GoatColorTokens.screen` | `#F1F2F4` / `#0B0B0D` | `GoatTokens.swift:107` / `:144` |
| `card` | `#FDFDFE` / `#24262C` | `:108` / `:145` |
| `groupedCard`, `secondarySurface` | `#EAECF0` / `#2B2E35` | `:109` / `:146` |
| `border` | `#DCDFE5` / `#2D3038` | `:110` / `:147` |
| `navSelectedIndicator` (rowSelected) | `#E0E4EB` / `#2C3038` | `:113` / `:150` |
| `foreground`, `primary`, `icon` | `#15171B` / `#F1F2F5` | `:114,:116,:118` / `:151,:153,:155` |
| `foregroundMuted` | `#363E49` / `#BCC2CF` | `:115` / `:152` |
| `onPrimary` | `#FFFFFF` / `#15171B` | `:117` / `:154` |
| `foregroundTertiary`, `iconMuted` | `#555E6B` / `#9BA3B3` | `:119` / `:156` |
| `attention`, `statusOnline`, `danger`, `prMerged` | unchanged, already equal | `:121-129` / `:157-163` |
| `focus`, `link` | `#115EA6` (unchanged) / `#339CFF` lifted to `#3DA2FF`: on the lighter iOS dark card the diff hunk header measured 4.42:1 under its 12% focus wash, now 4.65:1 (WCAG AA) | `:121` / `:157` |
| `prDraft` | `#5D5D5D` / `#A3A3A3` | `:131` / `:165` |
| `sheet` (derived = screen) | `#F1F2F4` / `#0B0B0D` | `:111` / `:148` |
| `hairline` (derived) | border at 70% | `:183` |
| `dockSelectedPill` (derived) | `#FFFFFF` / rowSelected | `WorkspaceCardPrimitives.swift:12-16` |
| `cardAlt` (derived) | card / groupedCard | `WorkspaceCardPrimitives.swift:19-23` |
| `glassTint` (derived) | card at 0.74 / 0.72 | `WorkspaceGlassChrome.swift:20` |
| `glassBorder` (derived) | border at 0.85 | `WorkspaceGlassChrome.swift:107` |
| `GoatGlass` shadow | radius 16, y 8, alpha 0.08 / 0.36 | `WorkspaceGlassChrome.swift:12-16` |
| `GoatGlass` highlight | white 0.9→0.25 / 0.22→0.04, 0.75dp | `WorkspaceGlassChrome.swift:24-34, :112` |
| `GoatRadius.Card / ExpandedCard / PairingCard` | 16 / 22 / 24dp | `GoatTokens.swift:191-195` |
| `GoatRadius.Dock / DockWithComposer` | 30 / 28dp | `WorkspaceMuseDock.swift:56` |
| `GoatRadius.ComposerCompact / Multiline` | 27 / 31dp | `GoatTokens.swift:199-201` |
| `GoatRadius.Chip / InsetSection / InboxCard` | 16 / 24 / 20dp | `WorkspaceCardPrimitives.swift:59, :139, :157` |
| `GoatRadius.SegmentedTrack / Segment` | 12 / 8dp | `LibraryTabView.swift:130, :121` |
| `GoatRadius.SearchField` | 24dp | `WorkspaceTabHeader.swift:201` |
| `GoatRadius.Sheet` (`GoatTokens.SheetRadius`) | 20dp (was 28) | `ComposerPickerState.swift:418` |
| `GoatLayout.MinTouchTarget` | 48dp (iOS 44pt) | `GoatTokens.swift:208` (deviation) |
| `GoatLayout.HeaderHeight / ScreenHorizontalPadding` | 52 / 16dp | `GoatTokens.swift:210-212` |
| `GoatLayout.HeaderActionButtonSize / HeaderIconSize` | 38 / 18dp | `GoatTokens.swift:214-216` |
| `GoatLayout.CardPadding / SectionSpacing` | 14 / 12dp | `GoatTokens.swift:222-224` |
| `GoatLayout.BorderWidth / HairlineWidth` | 1 / 0.5dp | `GoatTokens.swift:226-228` |
| `GoatLayout.DockPadding / DockRowSpacing / DockHorizontalInset` | 7 / 6 / 14dp | `WorkspaceMuseDock.swift:53, :16`, `WorkspaceShellView.swift:173` |
| `GoatLayout.SegmentMinHeight` | 40dp (iOS 36pt) | `LibraryTabView.swift:119` (deviation) |
| `GoatLayout.ComposerActionCircle / StopSquare` | 32 / 11dp (r 2.5) | `ThreadComposerComponents.swift:156-158` |
| `GoatComposerStyle` | border 0.85 / 0.68, shadow 0.08 r12 / 0.30 r16, y 4 | `ThreadComposerComponents.swift:183-192` |
| `GoatType.HeaderTitle … Mono` | 18 SB, 15 SB, 16 M, 15, 13, 12 SB, 13 M, 13 mono | `GoatTokens.swift:232-239` |

Unchanged on purpose: terminal canvases stay `#16171A` / `#101013` (the palette registry forbids the
legacy `#181818` iOS still uses), and Material You dynamic colour stays opt-in.

## Work log

- 2026-12-19: red-first `IosParityTokensTest` (4 of 8 failed on the base palette and the 28dp sheet
  radius), then the palette and radius moved to the iOS values.
- 2026-12-19: workers W1 (dock, header), W2 (card, controls, common) and W3 (sheet, composer) on
  antigravity gemini-4-neon (thought_level high) wrote the components on disjoint files; the lead wrote
  the tokens, the floating surface, the gallery and the tests.
- 2026-12-19: the first preview run had 5 failures (observed). Causes and fixes:
  - The gallery and semantics tests drove Compose without the test rule. Compose's main dispatcher binds
    to the first Robolectric Choreographer in a sandbox, so after another Compose test (or another test
    method) state changes never recomposed: the dock section measured 0px, and the search clear button
    and the Stop state never appeared. They now run in the trunk's one-JVM-per-class
    `contactSheetPreviewDebug` task (`app/build.gradle.kts` pattern list) and the semantics checks run
    as one test method, like lane A1's navigation test.
  - The header height check read the tallest semantics node (the 48dp buttons); it now reads the
    measured content height (52dp).
  - `GoatComposerFieldText` was 35dp tall, under the 48dp touch floor; it now has a 48dp minimum height.
  - `Wave7DThreadFeedQualityTest`: the diff hunk header on the iOS dark card measured 4.42:1; dark
    `focus` moved to `#3DA2FF` (4.65:1). The wash lives in lane A3's `ThreadInteractiveCards.kt`,
    which this lane does not edit, so the token carries the fix.
- 2026-12-19: renders showed the composer leading button as a filled grey circle. iOS draws a plain
  20pt plus glyph (`ThreadComposerComponents.swift:524-539`), so `GoatComposerAttachButton` was added;
  `GoatIconButton(bordered = false)` stays the filled iOS card icon button.
- 2026-12-19: merged `origin/goat2_native_android_trunk` @ `5454b173fc` (lane A1 navigator, 12F
  Settings and GOAT Bot) without conflicts.

- 2026-12-19: independent review round 1 (codex gpt-6.2-sol, xhigh, a model that wrote none of the
  code) at `3609cf1211`: FAIL with six P1 findings, all fixed:
  - `GoatComposerSendButton` sent Stop for a running thread with a sendable draft. Stop now shows only
    while a run streams with nothing to send (iOS `ThreadComposerComponents.swift:556`), label "Stop run".
  - `GoatComposerCapsule` let the compact rail take the whole width and the expanded editor the whole
    height. The rail now leaves the editor 80dp (iOS `:233`), and under a bounded height the editor
    scrolls inside what the rail leaves. Expanded top padding is 10dp, or 6dp with an accessory (iOS `:243`).
  - `GoatSearchField` lost the trunk's focus border and the leading area did not focus the editor. The
    whole pill is now the text field decoration, with a focus-ink border while focused.
  - Dark PR badges on the lighter iOS card fell to 4.4:1. Dark PR washes are now 10% (closed 4.71, merged
    4.72, draft 5.02:1), asserted by `ChromeContrastTest`.
  - The dark dock over white content left muted labels at 3.37:1 and icons at 2.38:1 through the iOS 72%
    tint. Floating chrome now draws a 50% screen-colour underlay under the tint (Android has no backdrop
    blur): worst case 5.75:1 labels and 4.05:1 icons in Dark, asserted over five backdrops.
  - Equal-width dock tabs and segments dropped under 48dp at narrow widths. Below the floor they keep
    48dp and the row scrolls sideways.
  - P2 fixed too: the dock reads "Needs attention" as the tab's state when the dot shows.
- 2026-12-19: the coordinator's look table (61 rows) needed pieces PR 1 lacked. Added `GoatTextField`,
  `GoatSwitch`, `GoatSwitchRow` (`GoatInputs.kt`), `GoatHairline`, `GoatLoadingSkeleton`, `GoatErrorState`,
  `GoatEmptyState` (`GoatStates.kt`) and `GoatFloatingDockLayout` (`GoatDockLayout.kt`), with gallery
  sections and `ComponentBehaviorTest`.
- 2026-12-19: the skeleton first carried the iOS spinner. Its endless animation ran the headless render
  JVM out of memory (observed, probe test), and any lane rendering a screen with it headless would hit
  the same, so the skeleton has no spinner (deviation). `GoatStateCard(isLoading = true)` still has one.

- 2026-12-19: renders showed two more defects, fixed: the floating dock layout hid its dock because
  `WindowInsets.isImeVisible` reads true before a window receives insets (it now checks the keyboard's
  height), and the off switch track vanished on grouped sections in Dark (the off track is now the
  `screen` well instead of iOS `groupedCard`, deviation).

- 2026-12-19: review round 2 (same reviewer, last round) at `df499938df`: the six round-1 P1s were
  confirmed closed except the composer, plus new findings. Fixed after the round, each with a test:
  - Composer: Send or Stop is now its own `action` slot, measured first, and the model phrase is the
    `rail` slot that gets what is left; staged attachments (`accessory`) are measured inside the same
    layout after the rail, so they cannot push the rail out under a bounded height.
  - `GoatTextField(secure = true)` asks for a password keyboard with autocorrect off (checked on the
    `EditorInfo` the field opens), and `errorMessage` shows as text under the well.
  - `GoatFloatingDockLayout` counts only insets no ancestor consumed, pads for the keyboard or the
    navigation bar when the dock hides, and marks that padding consumed for its content.
  - The interactive `GoatSwitch` requires a TalkBack label; the decorative track is private.
  - `GoatErrorState` wraps its actions instead of squeezing the secondary one.
  - P2: overflowing dock tabs are 64dp so the label and attention dot fit.
  No third review round (the lane limit is two); the fixes are proven by the gate below.

- 2026-12-19: bounded fix-check of the round-2 fixes (same reviewer) at `a19a298378`: 4 of 5 FIXED;
  `GoatFloatingDockLayout` still subtracted ancestor-consumed navigation insets twice (the dock got
  0dp of a 24dp remainder) and hid only on the remaining IME inset, so an ancestor's `imePadding()`
  left it showing. Fixed: the dock pads with raw navigation insets (`windowInsetsPadding` subtracts
  consumption itself), visibility reads the raw IME height, content padding keeps the remainder.
  Red first: the new ancestor-consumption test failed on the old layout ("dock sits 13.0dp above the
  bottom, expected 37dp") and passes with the fix.

## Verification (PR 1)

- PR: goat-si/goat#6577, base `goat2_native_android_trunk`, code head `a0f989af3e` (trunk `77e359b447`
  merged in). This devlog section is the only change after it.
- Observed at `a0f989af3e`: `./gradlew --max-workers=2 :app:testDebugUnitTest :app:assemblePreviewDebug
  :app:contactSheetPreviewDebug` exit 0 (JDK 17; `-Dorg.gradle.jvmargs=-Xmx4g` and
  `-Pkotlin.daemon.jvmargs=-Xmx4g` on the command line, because the merged trunk ran the Kotlin compiler
  out of memory in the 2 GB default). 668 tests each in the dev, preview and production debug unit-test
  tasks (1 skipped, from the trunk), 7 classes in `contactSheetPreviewDebug`, 0 failures.
- Observed: `node scripts/check-discipline.ts origin/goat2_native_android_trunk HEAD` 0 findings.
- Review: codex `gpt-6.2-sol` xhigh, two rounds, both FAIL; every finding fixed and covered by a test in
  the run above (see the work log).
- NOT RUN: emulator or device check (no emulator on this host); evidence is headless Robolectric renders.
- NOT RUN: release build variants.
- NOT RUN: TalkBack on a device.

## PR 2: Memory restyle and Live View removal

Branch `goat2_nt_android_a4_restyle`, stacked on PR 1 (#6577).

- Memory (look table rows 49-50, no other owner): the private Memory button wrappers now call
  `GoatPrimaryButton` and `GoatSecondaryButton`, the edit sheet's three `OutlinedTextField`s are
  `GoatTextField`s (iOS `MemoryEditorSheetView` plain inputs, `MemoryComponents.swift:413-468`), and
  the two full-width dividers are `GoatHairline`. Behaviour, state and copy are unchanged.
- Live View (rows 45-47): removed instead of restyled, on the coordinator's call. The screen was
  invented (session strip, privacy curtain, in-screen controls); RN has the full-screen Browser and
  Desktop preview that lane 11F built (`ThreadBrowserPreview`, `ThreadDevicePreview`, on the trunk
  since #6563). Removed: `features/liveview`, the `LIVE_VIEW` route, client and screen-factory
  lines in `features/gitwrite/M4BRouteRegistry.kt` and `M4BScreenFactory.kt`, and the tests that
  only served it (the Live View half of `M4BMediaStudioAndLiveViewTests`, now `M4BMediaStudioTests`;
  four Live View tests and the Live View source scan in `Wave7GM4BDomainSurfacesQualityTest`; the
  Live View route and constant checks in `M4BParityRegistryAndTokensTests`). Consumers checked with
  `git grep`: nothing else on the trunk used a Live View type; `features/remotebrowser` only cites RN
  `liveView*.ts` files in comments.
- Kept on purpose: the ten `live_view_*` strings in every locale. `Wave8FLocalizationCompletenessTest`
  requires Android `values/strings.xml` to match the iOS catalog key for key, and the iOS trunk still
  has Live View. They go when iOS drops them.
- Test host fix: `ComponentHost.show` keys each call, because `onGloballyPositioned` does not fire when
  the next content measures the same (the same screen in the other theme rendered 1px).
- Evidence: `MemoryRestyleRenderTest` renders the entry card, pending queue strip and edit sheet in Light
  and Dark, and asserts every action is labelled, at least 48dp high, and that the sheet has three
  editable fields.
- Observed at `15a8684ecd` (trunk `c711dea5a4` merged in): `:app:testDebugUnitTest
  :app:assemblePreviewDebug :app:contactSheetPreviewDebug` exit 0, 699 tests per flavor (1 skipped, from
  the trunk), 12 classes in `contactSheetPreviewDebug`, 0 failures. The run used a private daemon
  registry (`-Dorg.gradle.daemon.registry.base`) after another lane's `./gradlew --stop` killed two runs.
- Dark dividers (coordinator, emulator walk on the trunk): `divider` was opaque `#23262D` on the iOS dark
  card `#24262C` (1.00:1), so row dividers vanished on cards. It is now the iOS `hairlineColor`, the
  border at 70% (`GoatTokens.swift:181-184`), in the default and the six curated palettes.
  `DividerContrastTest` asserts it is at least 1.08:1 on the card and on the page in every palette and
  theme (weakest case 1.084:1, a curated dark card).
- Lane A6 asks: `GoatHeaderCircleButton(..., selected, destructive)` (RN `AppBarAction.selected` /
  `destructive`), and a shared header menu, `GoatMenu` / `GoatHeaderMenuButton` with `GoatMenuAction`
  and `GoatMenuGroup` (RN `AppBarMenuItem`; iOS toolbar `Menu`, `ThreadHeaderToolbar.swift:73-175`).
  Robolectric neither updates nor draws a popup window after it opens, so `GoatMenuTest` checks the
  popup opens and tests the rows (`GoatMenuPanel`) in the activity window; the evidence PNG is the
  panel inside the popup's chrome.
- Parity pass 5 look rows, each covered in `ComponentBehaviorTest.parityPassFiveRows` or noted:
  N6-108 state card actions wrap (`FlowRow`); N6-109 `GoatListRow` titles wrap; N6-110 a disabled
  `GoatSwitchRow` dims its label and symbol, multiline `GoatTextField` placeholders use `maxLines`;
  N6-111 `GoatFilterPill(enabled)` with the iOS disabled look, `GoatSearchField` has no autocorrect and
  an `autoFocus` flag; N6-112 `GoatModalSheet(properties)`, `GoatComposerSendButton(sendIcon)` for the
  offline outbox glyph, `GoatComposerFieldText` keyboard options, actions and `onTextLayout`; N6-113
  static chips announce no selection, the chip ripple is clipped, header circles sit 16dp from the edge
  like iOS. Kept: no spinner in `GoatLoadingSkeleton` (headless render OOM, see above). N6-114 waits
  for the owner (Material You primary mapping).
- U5-26 and U2-29 (parity pass 5) are behaviour rows and stay open with their owners: the Memory screen
  is the M4B editor where RN shows the host memory browser in the Library segment
  (`features/library/HostMemoryBrowser.tsx`, `LibraryTabScreen.tsx:451-478`), and Library has no
  Memory segment (`ui/features/library/LibraryScreen.kt`, lane A2). This lane's brief changes look
  only; #6605 restyles the existing Memory pieces and claims neither row.
- NOT RUN: drawing the open popup (Robolectric does not draw popup windows); emulator or device check; independent review of PR 2 (Memory is a look-only change and the
  Live View change is a deletion; the lane review limit was spent on PR 1).

## Look table: what each stock Material surface calls

Coordinator parity pass 3, table "A4 look table", trunk `5454b173fc`. Paths are under
`apps/mobile-android/app/src/main/java/si/goat/mobile/`; signatures are in `si.goat.mobile.ui.components`.

| # | Trunk surface | Call | Lane |
|---|---|---|---|
| 1 | `WorkspaceShell.kt:411` Scaffold bottom bar and FAB | `GoatFloatingDockLayout(dock: @Composable () -> Unit, modifier, showDock = true, content: @Composable (contentPadding: PaddingValues) -> Unit)` | A1 |
| 2 | `WorkspaceNavChrome.kt:50,57` NavigationBar | `GoatCapsuleDock(items: List<GoatDockItem>, selectedKey: String?, onSelect: (GoatDockItem) -> Unit, modifier, composer: GoatDockComposer? = null)`, `GoatDockItem(key, label, icon: @Composable (tint: Color) -> Unit, showsAttentionDot, accessibilityLabel, attentionLabel)` | A1 |
| 3 | `WorkspaceNavChrome.kt:96,110` NavigationRail | primary column ending in `GoatCapsuleDock(...)` inside `GoatFloatingDockLayout(...)` | A10 |
| 4 | `WorkspaceRailLayout.kt:67,109` VerticalDivider | `GoatHairline(modifier, vertical = true, startInset = 0.dp)` | A10 |
| 5 | `WorkspaceNavChrome.kt:141` FAB | phone: `GoatDockComposer(placeholder: String, onClick: () -> Unit)` on the dock (A1); collapsed tablet: `GoatHeaderCircleButton(iconRes: Int, contentDescription, onClick, modifier, enabled)` (A10) | A1, A10 |
| 6 | `WorkspaceNavChrome.kt:215` empty detail CTA | `GoatPrimaryButton(text, onClick, modifier, icon: ImageVector? = null, enabled = true, fullWidth = false)` | A10 |
| 7 | `WorkspaceTabHeader.kt:124` divider | `GoatTabHeader(leading, modifier, trailing, windowInsets = WindowInsets.statusBars, center)` with `GoatAccountAvatarButton(initials, contentDescription, onClick, modifier)`, `GoatHeaderCircleButton(icon or iconRes, contentDescription, onClick, modifier, enabled)`, `GoatHeaderTitle(text, modifier)`; no divider | A1 |
| 8 | `GoatCommonComponents.kt:54,76` search field | done in this PR: `GoatSearchField(query, placeholder, onQueryChange, modifier)` (same signature) | A4 |
| 9 | `GoatCommonComponents.kt:239-326` state card and banner | done in this PR: banner restyled; new `GoatLoadingSkeleton(label, modifier, rowCount = 3)`, `GoatErrorState(title, message, onRetry, modifier, retryLabel = "Retry", icon, secondaryLabel, onSecondary)`, `GoatEmptyState(icon, title, subtitle, modifier, actionLabel, onAction)`. The 57 `GoatStateCard` callers move in their owners' files | A4, then each owner |
| 10 | `BotsComponents.kt:272` Quick prompt | `GoatPillButton(text, onClick, modifier, icon, enabled, destructive, fullWidth)` (iOS card action button) | A2 |
| 11 | `ThreadsComponents.kt:337` Load older | `GoatSecondaryButton(text, onClick, modifier, icon, enabled, destructive = false, fullWidth = false)` | A2 |
| 12 | `InboxComponents.kt:265-459` card actions | Approve, Answer, Unsnooze: `GoatPrimaryButton(...)`; Deny, Mark read, Snooze, quick answers: `GoatPillButton(...)`; send pill: `GoatPrimaryButton(text, onClick, icon = Icons.Rounded.ArrowUpward)` | A2 |
| 13 | `InboxComponents.kt:339,471` Snooze icon | `GoatIconButton(icon, contentDescription, onClick, modifier, enabled, destructive, bordered = false)` | A2 |
| 14 | `InboxComponents.kt:443` custom answer | `GoatTextField(value, onValueChange, placeholder, modifier, enabled, singleLine = false, minLines, maxLines, monospace, secure, errorMessage, keyboardOptions, keyboardActions, contentDescription)` | A2 |
| 15 | `LibraryComponents.kt:167` hosts divider | `GoatInsetSection(modifier, title, footer, trailing) { GoatListRow(title, modifier, subtitle, leading, trailing, selected, showDivider = true, enabled, onClick) }` | A2 |
| 16 | `LibraryComponents.kt:178-289` host and pair actions | Pair machine: `GoatPrimaryButton(...)`; host actions: `GoatPillButton(...)` | A2 |
| 17 | `ThreadComposerComponents.kt:102` outbox retry | `GoatSecondaryButton(text = "Retry", onClick)` | A3 |
| 18 | `ThreadComposerComponents.kt:243,256` composer bar | `GoatComposerCapsule(leading, field, action, modifier, expanded = false, rail = null, accessory = null)` with `leading = { GoatComposerAttachButton(onClick, modifier, contentDescription = "Add attachment", enabled) }`, `field = { GoatComposerFieldText(value, onValueChange, placeholder, modifier, maxLines = 6, enabled) }`, `rail = { GoatChip(label, onClick = ...) }` for the model phrase, `action = { GoatComposerSendButton(canSend, isRunning, onSend, onStop, modifier, sendContentDescription, stopContentDescription = "Stop run", stopPending) }`, staged attachments in `accessory` | A3 |
| 19 | `ThreadFeedComponents.kt:500` loading | `GoatLoadingSkeleton(label, modifier, rowCount)` | A3 |
| 20 | `ThreadFeedComponents.kt:532` load error | `GoatErrorState(title, message, onRetry, ...)` | A3 |
| 21 | `ThreadFeedComponents.kt:672` code copy | `GoatChip(label = "Copy" / "Copied", leading = { Icon(...) }, onClick)` | A3 (A12 if code blocks move to the renderers) |
| 22 | `ThreadInteractiveCards.kt:512,531` Approve, Deny | `GoatPrimaryButton(...)`, `GoatPillButton(...)` | A3 |
| 23 | `ThreadInteractiveCards.kt:726,748` ask answer, Submit | `GoatTextField(..., singleLine = false)`, `GoatPrimaryButton(text = "Send", onClick, icon = Icons.Rounded.ArrowUpward)` | A3 |
| 24 | `GoatDetentSheet.kt:128,177` scrim, handle | drag handle `GoatSheetGrabber(modifier)`, top shape `RoundedCornerShape(topStart = GoatRadius.Sheet, topEnd = GoatRadius.Sheet)`, container `GoatTheme.colors.sheet`; or host content in `GoatSheetSurface(modifier, showGrabber, title, onClose) { }` | A1 |
| 25 | `BotsComponents.kt:356-418` quick prompt sheet | `GoatModalSheet(onDismissRequest, modifier, sheetState, title, onClose) { }` with `GoatTextField(..., singleLine = false)` and `GoatPrimaryButton(..., fullWidth = true)` | A2 |
| 26 | `PairingComponents.kt:212` host switcher sheet | `GoatModalSheet(...)`, header `GoatSheetHeader(title, modifier, onClose, closeContentDescription, trailing = { GoatPrimaryButton(...) })`, rows with `GoatPillButton(...)` and `GoatSemanticBadge(label, containerColor, contentColor, modifier, dotColor)` | A5 |
| 27 | `ThreadComposerSheets.kt:463` model picker sheet | `GoatModalSheet(...)` with `GoatListRow(..., selected = ...)` rows | A3 |
| 28 | `PhotoAttachmentPickerView.kt:826` photo picker sheet | `GoatModalSheet(title, onClose, ...)` with `GoatInsetSection { GoatListRow(...) }` source rows | A3 |
| 29 | `GitWriteComponents.kt:261` branch picker sheet | `GoatModalSheet(...)`, `GoatFilterPill(label, selected, onClick, modifier, count)` tabs, `GoatSwitchRow(title, checked, onCheckedChange, modifier, subtitle, leading, enabled)`, `GoatPrimaryButton(...)` | A8 |
| 30 | `MediaStudioComponents.kt:268-494` preview and create sheets | `GoatModalSheet(...)`, `GoatPrimaryButton(...)`, `GoatSecondaryButton(...)`, `GoatTextField(...)` | A8 |
| 31 | `SettingsHubScreen.kt:94` checklist Show/Hide | `GoatInsetSection(title, trailing = { GoatPillButton(text = "Hide", onClick) }) { }` | 12F |
| 32 | `SettingsHubScreen.kt:104` hub sections | `GoatInsetSection(...) { GoatListRow(..., showDivider = true, onClick) }` | 12F |
| 33 | `SettingsPageRenderer.kt:35` sub-page sections | `GoatInsetSection(...) { GoatListRow(..., showDivider = true) }` | 12F |
| 34 | `SettingsPageRenderer.kt:51` toggle rows | `GoatSwitchRow(title, checked, onCheckedChange, modifier, subtitle, leading = { Icon(...) }, enabled)` | 12F |
| 35 | `SettingsPageRenderer.kt:56` choice rows | `GoatListRow(title, subtitle = ..., selected = isChosen, onClick = ...)` (trailing checkmark, no radio) | 12F |
| 36 | `PairingScreen.kt:267` payload, link, code input | `GoatTextField(..., monospace = true)` | A5 |
| 37 | `PairingScreen.kt:283,377` Continue, preview CTAs | `GoatPrimaryButton(..., fullWidth = true)` | A5 |
| 38 | `PairingComponents.kt:162,185` Switch host, Reconnect | `GoatPillButton(...)` | A5 |
| 39 | `LiveQRScannerView.kt:842-997` permission, fallback | `GoatPrimaryButton(...)`, `GoatSecondaryButton(...)` | A5 |
| 40 | `DiffViewerScreen.kt:343,355` Expand, Copy | `GoatSecondaryButton(...)` | A6 |
| 41 | `FilesBrowserComponents.kt:317,333` Prev, Next | `GoatSecondaryButton(...)` | A6 |
| 42 | `GitWriteComponents.kt:586` commit, branch, stash inputs | `GoatTextField(...)` | A8 |
| 43 | `GitWriteComponents.kt:622` Amend, Checkout, Stash, Force | `GoatSwitchRow(...)`, or `GoatSwitch(checked, onCheckedChange, modifier, enabled, contentDescription)` beside custom labels | A8 |
| 44 | `GitWriteScreen.kt:461,493` action wrappers | `GoatPrimaryButton(...)`, `GoatSecondaryButton(...)` | A8 |
| 45 | `LiveViewComponents.kt:198-231` Take Control, Release, Emergency Stop | `GoatPrimaryButton(...)`, `GoatSecondaryButton(...)`, `GoatSecondaryButton(..., destructive = true)` | owner to confirm (11F remote?) |
| 46 | `LiveViewComponents.kt:330,343` Back, Forward | `GoatIconButton(Icons.Rounded.ChevronLeft / ChevronRight, contentDescription, onClick, bordered = false)` | owner to confirm |
| 47 | `LiveViewComponents.kt:572-620` keystroke dock | `GoatTextField(..., secure = true)`, `GoatPrimaryButton(...)`, `GoatSecondaryButton(...)` | owner to confirm |
| 48 | `ImageLightboxView.kt:510,558` Close, Share | `GoatHeaderCircleButton(icon, contentDescription, onClick, modifier, enabled)` | A12 (media viewer) |
| 49 | `MemoryComponents.kt:84,117` button wrappers | `GoatPrimaryButton(...)`, `GoatSecondaryButton(...)` | A4 (PR 2, no other owner) |
| 50 | `MemoryComponents.kt:603-624` editor inputs | `GoatTextField(...)` | A4 (PR 2) |
| 51 | `NotesComponents.kt:85,106` button wrappers | `GoatPrimaryButton(...)`, `GoatSecondaryButton(...)` | A8 |
| 52 | `NotesComponents.kt:437-492` editor inputs | `GoatTextField(..., singleLine = false for the body)` | A8 |
| 53 | `PullRequestsComponents.kt:257` merge method | `GoatSegmentedControl(options: List<String>, selectedIndex: Int, onSelect: (Int) -> Unit, modifier)` | A7 |
| 54 | `PullRequestsComponents.kt:427-642` detail actions, review note | `GoatPrimaryButton(...)`, `GoatSecondaryButton(...)`, `GoatTextField(..., singleLine = false)` | A7 |
| 55 | `TerminalScreen.kt:307-431` reconnect, queue, command bar | `GoatPrimaryButton(...)`, `GoatTextField(..., monospace = true)` | A6 |
| 56 | `GoatBotChatScreen.kt:61,120` chat header | `GoatTabHeader(leading, trailing = { GoatHeaderCircleButton(Icons.Rounded.Add, "New chat", onClick) }, center = { GoatFloatingSurface(modifier, shape, elevated) { bot pill } })`, no divider | 12F |
| 57 | `GoatBotChatChrome.kt:148,192` chat composer | `GoatComposerCapsule(leading, field = { GoatComposerFieldText(...) }, action = { GoatComposerSendButton(...) })` | 12F |
| 58 | `GoatBotChatCards.kt:51-230` card actions | `GoatPrimaryButton(...)`, `GoatPillButton(...)` | 12F |
| 59 | `GoatBotRoutineRows.kt:77` routine switch | `GoatSwitch(checked, onCheckedChange, modifier, enabled, contentDescription)` | 12F |
| 60 | `GoatBotRoutineRows.kt:94` Run now | `GoatChip(label = "Run now", onClick)` | 12F |
| 61 | `GoatBotRoutinesScreen.kt:110,260` dividers | `GoatCard(modifier, radius, contentPadding, containerColor, onClick, onClickLabel) { GoatListRow(..., showDivider = true) }`, no header divider | 12F |

## Stock Material inventory on the trunk

Merged trunk `5454b173fc` plus this branch, outside `ui/components`: 354 call sites in 48 files
(A1 9, A2 35, A3 48, 12F 44, unowned 218). Owner A4 means no lane is rewriting the file, so deliverable 2
restyles it.

| Owner | File under `apps/mobile-android/app/src/main/java/si/goat/mobile/` | Stock Material call sites (component:line) |
|---|---|---|
| 12F | `features/goatbotfull/GoatBotChatCards.kt` | TextButton:51, TextButton:142, TextButton:217, TextButton:230, Surface:260 |
| 12F | `features/goatbotfull/GoatBotChatChrome.kt` | TextButton:83, TextButton:111, OutlinedTextField:148, IconButton:192, IconButton:222 |
| 12F | `features/goatbotfull/GoatBotChatScreen.kt` | HorizontalDivider:61, TextButton:120 |
| 12F | `features/goatbotfull/GoatBotRoutineRows.kt` | Switch:77, TextButton:94 |
| 12F | `features/goatbotfull/GoatBotRoutinesScreen.kt` | AlertDialog:64, TextButton:76, TextButton:88, HorizontalDivider:110, IconButton:150, TextButton:208, Surface:241, HorizontalDivider:260, TextButton:268 |
| 12F | `features/settingssuite/SettingsAccountDeleteForm.kt` | Surface:60, Switch:80, OutlinedTextField:83, OutlinedTextField:97, Button:109, Surface:125 |
| 12F | `features/settingssuite/SettingsHubScreen.kt` | IconButton:41, DropdownMenu:43, Surface:83, TextButton:94, Surface:102 |
| 12F | `features/settingssuite/SettingsPageRenderer.kt` | Surface:33, RadioButton:56, IconButton:73, IconButton:75 |
| 12F | `features/settingssuite/SettingsSubScreens.kt` | IconButton:23, Surface:27, IconButton:29, Surface:33, IconButton:35, AlertDialog:47 |
| A1 | `navigation/GoatDetentSheet.kt` | Surface:135 |
| A1 | `ui/workspace/WorkspaceNavChrome.kt` | NavigationBar:50, NavigationBarItem:57, NavigationRail:96, NavigationRailItem:110, FloatingActionButton:141, Button:215 |
| A1 | `ui/workspace/WorkspaceShell.kt` | Scaffold:411 |
| A1 | `ui/workspace/WorkspaceTabHeader.kt` | HorizontalDivider:124 |
| A2 | `ui/features/bots/BotsComponents.kt` | Surface:147, HorizontalDivider:249, HorizontalDivider:252, Button:272, ModalBottomSheet:356, OutlinedTextField:378, Button:404, Button:418 |
| A2 | `ui/features/inbox/InboxComponents.kt` | Surface:178, Surface:230, Button:265, Button:304, Button:326, Button:339, Button:367, Button:380, Button:418, OutlinedTextField:443, Button:459, Button:471 |
| A2 | `ui/features/library/LibraryComponents.kt` | Surface:116, Surface:127, Surface:148, HorizontalDivider:167, Button:178, Button:262, Button:276, Button:289 |
| A2 | `ui/features/library/LibraryScreen.kt` | Surface:88 |
| A2 | `ui/features/threads/ThreadsComponents.kt` | Surface:172, IconButton:223, DropdownMenu:234, Surface:311, Button:337, Surface:367 |
| A3 | `ui/features/thread/PhotoAttachmentPickerView.kt` | ModalBottomSheet:826, Surface:936, Surface:1054, IconButton:1121 |
| A3 | `ui/features/thread/ThreadComposerComponents.kt` | Surface:74, IconButton:102, IconButton:113, Surface:136, Surface:151, IconButton:243, OutlinedTextField:256, Surface:283, Surface:301, Surface:327, IconButton:344, Surface:483 |
| A3 | `ui/features/thread/ThreadComposerSheets.kt` | ModalBottomSheet:463, Surface:541, Surface:759, DropdownMenu:814, IconButton:896, IconButton:1094, ModalBottomSheet:1117, Surface:1172 |
| A3 | `ui/features/thread/ThreadDetailScreen.kt` | HorizontalDivider:211, HorizontalDivider:223, Surface:233, HorizontalDivider:327, IconButton:358, Surface:422, Surface:447 |
| A3 | `ui/features/thread/ThreadFeedComponents.kt` | Surface:389, Button:532, IconButton:672, HorizontalDivider:684, Surface:707 |
| A3 | `ui/features/thread/ThreadInteractiveCards.kt` | Surface:227, HorizontalDivider:287, Surface:318, HorizontalDivider:363, Surface:422, HorizontalDivider:464, Button:512, OutlinedButton:531, Surface:607, HorizontalDivider:633, OutlinedTextField:726, Button:748 |
| A4 | `features/diffviewer/DiffViewerComponents.kt` | Surface:124, DropdownMenu:156, IconButton:284, HorizontalDivider:301, IconButton:352, HorizontalDivider:461 |
| A4 | `features/diffviewer/DiffViewerScreen.kt` | IconButton:138, IconButton:147, HorizontalDivider:151, HorizontalDivider:186, OutlinedButton:343, OutlinedButton:355 |
| A4 | `features/filesbrowser/FilesBrowserComponents.kt` | IconButton:186, HorizontalDivider:200, Surface:218, IconButton:246, HorizontalDivider:250, HorizontalDivider:279, HorizontalDivider:308, OutlinedButton:317, OutlinedButton:333 |
| A4 | `features/filesbrowser/FilesBrowserScreen.kt` | IconButton:126, IconButton:135, HorizontalDivider:139, HorizontalDivider:162, Surface:190 |
| A4 | `features/gitwrite/GitWriteComponents.kt` | IconButton:87, Surface:103, IconButton:129, IconButton:164, ModalBottomSheet:261, IconButton:278, HorizontalDivider:331, HorizontalDivider:366, Surface:394, Surface:464, OutlinedTextField:586, Switch:622 |
| A4 | `features/gitwrite/GitWriteScreen.kt` | HorizontalDivider:121, Surface:442, Button:461, OutlinedButton:493 |
| A4 | `features/liveview/LiveViewComponents.kt` | OutlinedButton:198, Button:213, Button:231, OutlinedButton:330, OutlinedButton:343, Surface:371, OutlinedTextField:572, Button:598, OutlinedButton:620 |
| A4 | `features/liveview/LiveViewScreen.kt` | HorizontalDivider:107, HorizontalDivider:238, IconButton:287, IconButton:314 |
| A4 | `features/mediastudio/MediaStudioComponents.kt` | Surface:102, IconButton:153, Surface:182, Surface:199, ModalBottomSheet:268, TextButton:287, Surface:292, Surface:310, Surface:323, Button:341, OutlinedButton:353, ModalBottomSheet:404, TextButton:423, OutlinedTextField:471, Button:494 |
| A4 | `features/mediastudio/MediaStudioScreen.kt` | HorizontalDivider:123, AlertDialog:295, TextButton:314, TextButton:323, IconButton:362, IconButton:387 |
| A4 | `features/mediaviewer/ImageLightboxView.kt` | Surface:462, IconButton:510, IconButton:558, Surface:584 |
| A4 | `features/memory/MemoryComponents.kt` | Button:84, OutlinedButton:117, IconButton:161, IconButton:172, Surface:205, Surface:304, DropdownMenu:333, Surface:378, Surface:409, Surface:503, HorizontalDivider:591, OutlinedTextField:603, OutlinedTextField:614, OutlinedTextField:624, Surface:648, IconButton:674 |
| A4 | `features/memory/MemoryScreen.kt` | HorizontalDivider:113, Surface:287, AlertDialog:305, TextButton:324, TextButton:333, AlertDialog:351, TextButton:370, TextButton:381 |
| A4 | `features/notes/NotesComponents.kt` | Button:85, OutlinedButton:106, IconButton:144, IconButton:155, Surface:174, Surface:251, IconButton:393, HorizontalDivider:404, OutlinedTextField:437, OutlinedTextField:453, Surface:471, OutlinedTextField:492, Surface:512, Surface:624, Surface:646, HorizontalDivider:675 |
| A4 | `features/notes/NotesScreen.kt` | HorizontalDivider:114, Surface:271, AlertDialog:297, TextButton:316, TextButton:325, AlertDialog:338, TextButton:357, TextButton:366 |
| A4 | `features/pullrequests/PullRequestsComponents.kt` | Surface:102, IconButton:195, HorizontalDivider:211, Surface:227, DropdownMenu:257, AlertDialog:293, TextButton:304, TextButton:312, IconButton:334, HorizontalDivider:344, Surface:389, Button:427, OutlinedButton:438, Surface:452, HorizontalDivider:471, Surface:514, HorizontalDivider:534, Surface:544, Button:567, OutlinedButton:583, HorizontalDivider:595, OutlinedTextField:602, OutlinedButton:624, OutlinedButton:642 |
| A4 | `features/pullrequests/PullRequestsScreen.kt` | IconButton:140, IconButton:149, HorizontalDivider:153, HorizontalDivider:194 |
| A4 | `features/terminal/TerminalComponents.kt` | Surface:142, IconButton:177, Surface:237, HorizontalDivider:265, Surface:310, Surface:407, Surface:437 |
| A4 | `features/terminal/TerminalScreen.kt` | AlertDialog:126, TextButton:137, TextButton:142, IconButton:167, IconButton:176, IconButton:199, IconButton:214, IconButton:225, HorizontalDivider:237, HorizontalDivider:275, Surface:283, Button:307, Surface:325, Button:341, OutlinedButton:352, OutlinedTextField:396, Button:431 |
| A4 | `features/usage/UsageComponents.kt` | TextButton:284, Surface:311, TextButton:330, Surface:365, HorizontalDivider:386, Surface:485, IconButton:537, HorizontalDivider:652, HorizontalDivider:653, HorizontalDivider:654, Surface:757, HorizontalDivider:766, Surface:873, HorizontalDivider:882 |
| A4 | `features/usage/UsageScreen.kt` | IconButton:109, IconButton:132, HorizontalDivider:146 |
| A4 | `ui/features/pairing/LiveQRScannerView.kt` | IconButton:688, OutlinedButton:842, OutlinedButton:868, Surface:902, Surface:947, Button:980, OutlinedButton:997 |
| A4 | `ui/features/pairing/PairingComponents.kt` | Surface:110, Button:162, Button:185, ModalBottomSheet:212, Surface:254 |
| A4 | `ui/features/pairing/PairingScreen.kt` | IconButton:118, HorizontalDivider:135, Surface:196, OutlinedTextField:267, Button:283, Surface:313, IconButton:330, Surface:356, Button:377 |
