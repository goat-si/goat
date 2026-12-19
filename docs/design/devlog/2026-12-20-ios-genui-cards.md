# iOS GenUI cards, part 2: the card views and the thread hookup (S7)

Part 1 (#6770, merged at f9fe54c9c8d) added the pure module under `apps/mobile-ios/Sources/Features/GenUi/`. This part draws
the cards. Pure SwiftUI: no web view and no web view pool slot, so live-html, Mermaid, html.render, artifacts and MCP apps
keep the two pool slots.

## What draws where (RN e9e35007f28)

| Surface | Cards | Host actions | RN |
|---|---|---|---|
| Assistant reply (settled and streaming) | yes | open_file to ThreadFile | AssistantMarkdownBlocks.tsx:260, useThreadFeedMarkdown.tsx:301-306 |
| Sent-message feed entry | yes | open_file | renderFeedEntry.tsx:132 |
| Markdown artifact | yes | none (card-local intents only) | ArtifactsBrowser.tsx:726-732 |
| User bubble, system and tool rows | no (code block) | | UserMessageContent.tsx:167,198 |
| Workspace Markdown file | no | | FileMarkdownPreview.tsx:248 |
| Response reader | no | | not routed through GenUI here; RN unchecked |
| GOAT Bot chat | hook only (`\.genUiHost` with follow-up, prefill, open file) | | S2 lane, R16-05 and R16-06 |

The host is an environment value, `EnvironmentValues.genUiHost: GenUiHostActions?`. Unset means the fences stay code
blocks. A host intent without its action renders its button disabled (RN GenUiCardHost.tsx:73-86). open_file checks the
path again before it navigates (GenUiCardHost.tsx:20-26). run_command_proposal only fills the composer.

## Budget (P18G-02)

`GenUiBlockPlan` spends one budget of 8 cards and 256 KiB per message in document order over the blocks the renderer draws.
A streaming reply renders its committed prefix and live tail as one block list, so no budget passes between views. The
native feed draws no `<details>` folds (the tags stay text), so folded cards are counted where they stand. RN's depth
bound is kept: once a fold nested deeper than 8 closes, nothing more is counted. Both RN assistantMarkdownGenUi.test.ts
cases have Swift counterparts (8 + 8 in a fold gives 8; 3,200 nested folds then a card gives 0). A message with no
genui fence skips the plan, so ordinary streaming pays nothing.

## Numbers the views draw

A contract-valid slider can say min -1e308 and max 1e308, whose span overflows. `GenUiSliderMath` halves both sides
before subtracting, maps any non-finite result to 0 or nil, and clamps committed values to min...max. Progress is clamped
to 0...100 and a non-finite ratio draws 0. The grid clamps to 2 columns under a 380-point window (RN genUiGridColumns).

## Tests

- `GenUiCardSurfaceTests` (14): fences and titles, the two RN budget cases plus depth 8, bytes, the streaming
  last fence, replies versus user bubbles, the streaming preview (last valid kept, settled invalid clears it and never
  returns), the label, intent gating, open_file refusals, command prefill, slider, progress, grid and control state.
  Written with the code; red is the compile failure. A mutation run removed four guards (the fold cutoff, clearing the
  preview, host gating, the halved subtraction): 10 failures across the 4 tests that cover them.
- `GenUiCardRenderTests` (6): both fixtures validate; Light and Dark of all 22 node types in two cards, the streaming
  skeleton ("Plan - Preparing"), the dismissed bar, and the settled-invalid fallback beside a fence with no host.

## Part 1 follow-ups named for the next audit pass

- P18G-01: f9f0958a315 (linear fence scan). P18G-03 and P18G-04 (JavaScript whitespace in title meta and template keys):
  the same commit. P18G-05 to P18G-10: 2c4f4111833 (red) and 7dfd8b4927c. P19L-01 to P19L-04: on #6770 before it merged.

## Native look deviations

- RN's bg-danger and border-danger-border have no native token; danger cards use the danger hue at 12 and 45 percent.
- The unselected radio ring and the empty slider track use RN's border and subtle-strong tokens and are faint in Dark.

NOT RUN: simulator or device (headless renders only), the GOAT Bot hookup (S2).

