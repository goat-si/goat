# Native iOS MCP follow-up

- Base: `origin/goat2_nt_ios_s7_mcp_pool` at `70d2c6b556`; native iOS trunk merged at `a128c5df33`.
- P18A-13: `61ef45fbb3` renders system message attachments through the existing modifier. Before the fix, `ThreadMessageAttachmentsTests/testSystemMessageRendersImageAndFileAttachments` failed four assertions: image and file rendered at the same 190px height as text alone in both themes. Afterward it passed. RN routes attachments to `InternalSystemMessageRow` in `apps/mobile/src/features/threads/thread-feed/renderMessageEntry.tsx:249-265` and renders them in `InternalSystemMessageRow.tsx:147-151`.
- P17C-02: `e2ff3e1c3f` / `ff2f1cbdb2`, teardown test failed navigated versus closed before fix.
- P17C-03: `fb03e3451d` / `fdfd854680`, presenter test failed before fix.
- P17C-04: `a2209c2368` / `1bedfd0fbd`, extracted helper failed fallback and empty cases before fix. NOT RUN: real screen fail-before.
- P17C-05: `e1592ae45a` / `1f04c4bedd`. Pre-fix source swap fails to compile because the render test references the new `ThreadMcpAppPausedCard`; no assertion failure established.
- P17C-06: `ac9ddf9ffb` / `f594a56def`, fail-before checked trailing punctuation only; other failure paths not independently demonstrated before fix.
- P17C-07: `a0fdd339e4` / `35261d854f`, NaN height was 320 before fix.
- P17C-08: `4e2a326f4a` / `3437296e9b`, extracted helper failed on missing query before fix. NOT RUN: real frame fail-before.
- P17C-10: `a7804e9885` / `6dd88dddfe`, extracted permission helpers failed before fix. NOT RUN: real frame fail-before.
- P17C-12: `2753bc1d09` / `06a79c6dff`. Pre-fix source swap fails to compile because tests expect a three-argument share closure and the old runtime accepts two; no assertion failure established.
- P17C-01 fullscreen and deep link is not in this PR; it waits for the shell lane to carry both producing thread and current conversation in the route.
- MCP host and pool source scan found no `Date` comparisons with `<=` or `>=`.
- On code head `61ef45fbb3` with the devlog at `b119feea87`, sequential gates: `swift build --build-tests -Xswiftc -warnings-as-errors` exit 0; `swift test -j 4` exit 0 (XCTest 2631 tests, 76 skipped, 0 failures; Swift Testing 712 tests passed); requested `xcodebuild build -scheme GoatMobileiOSCore` exit 65 because the package exposes only `GoatMobileiOS`; `node scripts/check-discipline.ts origin/goat2_native_ios_trunk HEAD` exit 0, 0 findings. The alternate `GoatMobileiOS` generic iOS build exited 0. No simulator or simctl was used.
- Headless system attachments evidence is captured by `ThreadMessageAttachmentsTests/testSystemMessageRendersImageAndFileAttachments` when `THREAD_FEED_EVIDENCE_DIR` is set; Light and Dark captures were sent to the coordinator.

## P17C-03 thread alerts and #6703 dispatch

- Inherited `b08ca9caee`, merged native iOS trunk `d77ea64bdb1` into feature branch `goat2_ios_mcp_thread_alerts` at `40a2061fbf`. The previous commits include pool, attachment and feed work. New work is confined to Thread/McpApp, the thread host hook and focused tests.
- C4 consent plan. Keep the existing JSON-RPC and binding checks. Route approvals through the owning thread host, show one system alert with Cancel first and deny on unavailable presentation, overlap, teardown or dismissal. Release the continuation once, before a later document may answer. Check the four preview handlers through the relay and dispatch path, plus cancellation and stale completions. Compile the iOS target and run focused Swift tests. Central QA owns device taps and presentation.
- RN `262794c8b540` at `apps/mobile/src/features/threads/McpAppWebView.tsx:173-184,494-501,523,534,606` and GOAT 1 `916b5ccc1b2` at the same path lines 88-92,339,365,373,438 use Cancel first, dismissal as denial, and Allow/Open/Send/Save. Inherited iOS presenter chooses the first active scene and only handles button callbacks or explicit runtime stop.
- Independent Terra high review of inherited S7 MCP/pool behavior found no P0/P1. P2 reported missing viewport reentry for retained MCP rows. Device behavior unverified.
