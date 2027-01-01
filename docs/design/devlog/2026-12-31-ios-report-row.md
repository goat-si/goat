# Compact iOS reports and cross-thread messages

## Goal and audit

On `goat2_report-row-ios`, keep a report or delivery near 58pt at standard size.
At `fdf5020d277546f37dc11bd88f3a2c9fbf56e843`,
`apps/mobile-ios/Sources/Features/Threads/Detail/ThreadInternalDeliveryViews.swift:95-186,526-612`
placed a preview button below a 44pt header. The disclosure was only 32pt wide.
The handoff reported 88pt and 74pt in macOS SwiftUI at 360pt. The draft reassigned title taps
to expansion and grew the file, so it required revision.

GOAT 1 at `916b5ccc1b2b6d4ecd991ab1573172bab8fb1cc4`,
`apps/server/src/remoteReports/reportFrame.ts:23-30,80-87`, preserves the machine,
status, GOAT observation and quoted body. The iOS parser and thread index already handle
those fields. This change keeps their behavior and uses native SwiftUI geometry.

## Decisions

- Keep one quiet surface, a status dot with text, or the message glyph and time.
  The first line leads with the title. A second line pairs the machine with the preview.
  Both actions have separate 44pt targets. Title taps open the source and preview taps expand.
- Preserve localized open and disclosure actions, the complete expanded body, attachments,
  observed status and folded state. Stack content for accessibility and respect Reduce Motion.
- Exercise the parser with an isolated Replay seed using actual seeded thread IDs.
  At the baseline, `scripts/lib/mobile-e2e/fixtures.ts:76-86` puts instructions first,
  while `crates/goat2-client-core/src/internal_delivery/remote_reports.rs:418-423`
  expects the opening tag first. Keep this fixture adjustment out of the product.

At the baseline, `ThreadInternalDeliveryParser.swift:160-165,283-288` keeps a failed
workspace preparation reason in the body and sets the status independently.
`ThreadInternalDeliveryViews.swift:385-425,450-471,526-528,613-615` keeps the status
in the header and VoiceOver while expansion adds the report. This path stays separate.

## Verification

The baseline DevCutover Debug simulator build succeeded. Both Debug client libraries
passed the prelink check with 3,006 exported UniFFI functions and local SQLite symbols.
The simulator and macOS slices matched after syncing. No device or release build was needed.

At `4e91cd202a5cf62f04057319f3438a81bcb055d5` the Debug simulator build passed.
Ten existing filtered Swift tests and one temporary ImageRenderer probe passed with no failures.
The macOS render measured both rows at 58pt at 290pt and 360pt width. Empty source data
did not introduce an empty second line. The shared summary lives in
`apps/mobile-ios/Sources/Features/Threads/Detail/ThreadDeliverySummary.swift`.
Both Swift files passed `cxc lint --files`.

Phone Use on the paired simulator showed three reports and a real local Replay delivery in
Light and Dark. Report spacing between corresponding controls fell from 104pt to 64pt,
including the unchanged 6pt gap. Both titles opened the source. Both previews expanded
and the chevrons collapsed them. The expanded report retained its observation and source link.
With VoiceOver enabled, the accessibility tree exposed eight distinct 44pt square buttons.
The delivery symbol crowded the text at the 82% accessibility slider setting. Cap the three
symbols at the largest standard size and leave all content free to grow. Verify the final
render and checks against the PR head.

Independent review at `e15eacd5a7e5293608c43d6cdaf07258650d30c0` found no P0/P1.
The P3 finding was a duplicate delivery symbol. Pass the existing kind’s icon into the
summary so both paths use the same mapping.

NOT RUN: Physical device and release builds. The change targets the Debug simulator workflow.
