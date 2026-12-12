# Linux Computer Use window capture

## Goal

Return a window screenshot from bound Computer Use on Linux with the packaged driver.

## Baseline & audit evidence

- Observed on Nightly `41e5670357fa` in two fresh Ubuntu 24.04 Xorg profiles. Claude listed and attached to the GTK window, then received `downstream_failure` for the bound screenshot.
- Observed with the pinned Linux driver `0.73.1-goat.12`. A read-only `get_window_state` request returned an image from both the GTK fixture and stock GTK3 Demo. Adding only `screenshot_format: "jpeg"` made the driver refuse both calls.
- At `41e5670357fa`, `crates/goat2-host-cua/src/cua/engine/observe.rs:204` requests JPEG. `crates/goat2-host-cua/src/cua/desktop/bound.rs:367-368` adds that option to the driver arguments. The original request builder at GOAT 1 `916b5ccc1b2`, `apps/server/src/screenCode/DesktopObserveLatency.ts:141-152`, documents JPEG as a macOS size optimization.

## Decision

Use the driver's default window image format on Linux. Keep the existing format selection on the other platforms.

## Active branch

- Issue #5767. Fix branch `devin/1797109098-linux-cua-capture` from `dda50f1b054158d6045c61f559c3b6ac07c5fecd`.

## Verification

- The wire-request assertion failed on Linux before the fix because the request contained `screenshot_format: "jpeg"`. The CUA suite passed after the fix with 856 passed and 10 ignored, including the existing screenshot redaction assertions.
- The pinned driver returned an image and the bound window IDs for the revised request fields on both Xorg test windows. Adding back `screenshot_format: "jpeg"` reproduced the refusal in both apps.
- NOT RUN: a rebuilt desktop Claude session. Host-bound accessibility remains a separate unresolved failure.
