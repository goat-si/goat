# Native iOS: remove invented Live View

## Decision and scope

The coordinator directed removal of the native M4B Live View screen and its public route; the separate browser and device previews remain. Base: `5d51fe932d21b964160c25415d933538b24dde7c`. The route registry, factory, client, localization and Live View-only tests are removed; mixed-domain tests keep their Notes and Media Studio assertions. Git Write retains its safety gate.

## Verification

- Baseline test total reported by coordinator: 632 executed, 7 skipped.
- NOT RUN: Simulator, per lane instruction.
- `swift build -Xswiftc -warnings-as-errors`: passed, no warnings.
- `swift test -Xswiftc -warnings-as-errors`: 621 executed, 7 skipped, 0 failures. An unrelated `Wave10BRNExactFeedTests` FocusState runtime warning appeared; an initial fresh test compilation also reported actor-isolation warnings in `S13aDevicePreviewParityTests`.
- Inventory: browser preview protocol and upstream-source comments remain, as do the explicitly enumerated Android-only localization keys needed for cross-platform parity. No retired screen, client, or route references remain. `project.yml` and Swift files outside Sources/Tests had no matches.
