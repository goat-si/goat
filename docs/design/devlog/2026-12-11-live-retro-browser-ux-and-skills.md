# Live retro: browser click, open and control fixes; browser and phone skill contracts (2026-12-11)

Slices S1, B2 and S3 of the 20261211.1 field retro (Built-in Browser, Android 15, iOS Simulator dogfooding), on
`origin/goat2` `5d695383a0`, branch `goat2_live-retro-s1-b2-browser-skills`.

## S1 and S3: skill contracts checked against the runtime

- Browser skill (`crates/goat2-host-skills/src/skills/builtin/guides.rs`): `screen.listTabs()` returns `{ tabs }` (host
  `TabMethod::ListTabs` in `screen/tabs.rs`); `tab.observe()` hands back `text` plus `ref(n)` and strips `elements`
  (`runObserve` in `goat2-screen-cell/src/prelude.js`); `tab.waitFor({ download })` is a supported wait
  (`leapfrog_args.rs` `download_wait_request`) and only `verify({ download })` is refused (`args.rs`
  `parse_condition`); both `tab.scroll` shapes match the prelude's `scroll`. The same stale download line is fixed in
  `references/workflows.md` and `references/sites.md`.
- Phone skill (`phone_use.rs`): element shape from `goat2-phone/src/protocol.rs` (`ObservedElement`, `ElementRef`
  camelCase), retirement from the prelude's `resolvePhoneTarget`, curtain vs password masking from
  `phone_observe_image.rs` and `engine/observation.rs` (`secure_field_requires_fill_secret`), waitStable defaults from
  `phone_engine_waits.rs` (250 ms / 5 s), coordinate tap after `openApp` from `adapter/state.rs`
  (`foreground_changed` inside `policy_denied`), sidecar provisioning from `sidecar.rs` `ensure_socket` (first
  `screen.phone()`, not `device.open`).
- `device.open` quickStart (`goat2-host-device/src/device/agent.rs`) said sensitive-app blocking is opt-in. The
  `screen.phone()` path builds `Goat2PhoneAdapter` with `DenylistPolicyGuard::default_sensitive()` always, so
  `hard_denied_app` is on by default; the Settings switch (default off) only adds `blocked_bundle` on physical iPhones.
  The line now says so and `agent_tests.rs` asserts it.
- Prompt budget unchanged (15094 / 15206): no resident core changed.

## B2-1: clipped or covered click targets are refused before any mouse event

Cause: `tab.click(ref)` scrolled the node into view and dispatched at its quad center with no check that the point
lands on the node. A row clipped by its virtual-scroll container, or outside the viewport, got a click elsewhere or a
failed dispatch, reported as `unknown_outcome` / `mayHaveLanded`.
Fix: `clickTargetBlocked` (`apps/desktop/src/screen/ScreenTabClickTarget.ts`) asks the new read-only
`probeClickTarget` port call, an isolated-world hit test (`ClickTargetProbe.ts`, same pattern as `DragProbe.ts`) that
answers `not_in_viewport` (viewport edge or a clipping ancestor excludes the point) or `occluded` (something else on
top). It runs twice. Before the scroll into view, a target in view but covered is refused `occluded` with nothing
dispatched (`effectStarted: false`). After the scroll, a target still clipped or covered is refused before any mouse
event as `scrolled_not_in_viewport` / `scrolled_occluded`; the host reports the plain code with `effectStarted: true`
and `detail: { clickSent: false, scrolled: true }` (`relay_send.rs`), because the scroll did go out. A ref in the top
frame (observed refs name it) is tested at the click point; a child-frame ref at its box center inside its frame, which
can only add refusals. When the probe is unavailable or unknown, a point outside `Page.getLayoutMetrics`' layout
viewport (frame quads are top-level, `OopifRouting.ts`) is still refused; otherwise today's click goes out. The
checked-click retry is not probed (its first click already went out). Overlays of a parent document over an iframe
target are not detected, as before this change.

## B2-2: incognito and profile tabs open without the 5 s wait; open and read-only evaluate verdicts

- A profile tab attaches on `about:blank`, which `previewNavigation.ts` reports as `Idle`, so `finalizeAgentTabOpen`
  waited the full `openCommitWaitMs` (5 s) for a commit that never comes. Profile opens now skip that wait; the
  partition readback, `tabs.navigate` (which awaits the load) and the DOM readiness check still gate the answer.
  Case F of `AutomationPorts.test.ts` now cancels while the open waits for attach (the commit wait it relied on is gone).
- `open_tab`: the desktop's `confirmed / observed:tab_opened` verdict was copied into the bound `tab` by
  `mint_tab_binding` and never read. `screen/tabs.rs` lifts it out and hands it to the verdict, so an open reads
  confirmed and the bound tab no longer carries `_verification`.
- `tab.evaluate`: `ReadOnlyEvaluate.ts` runs the expression first under V8's side-effect check (`throwOnSideEffect`,
  250 ms cap, `awaitPromise: false`). A clean result is returned once with `readOnly` and reads confirmed
  (`observed:side_effect_free`); a side effect, exception, timeout or promise runs the ordinary evaluation and stays
  unverifiable.

## B2-3: transient user_in_control right after open and click

Cause: the guest reports the agent's own pointerdown over IPC; `Input.ts` matched it against the agent echo with a
1 s TTL measured when main handled the message. On a fresh tab main is busy (first DOM snapshot and AX parse,
captures), so the message was handled after the window closed, the click counted as human, `tab.controller` went
`human` for 750 ms and `observe()` (which rechecks `live()` after `observeSources`) answered `user_in_control`.
Fix: `guestPreload.cts` stamps pointer and key reports with `sentAt` (wall time); `seenAt` in `Input.ts` converts it to
main's clock (clamped to 0 to 5 s) and judges echo and grace windows at that moment. Echo entries and grace windows
carry their start (remote live-view echoes too), so a press the guest saw before that input began still counts as
human; expired entries and grace windows stay matchable for 5 s (the largest report age) so a report queued behind
another late one still finds its echo.

## Verification

- RED first, each failing on the original file and passing after: `ScreenTabClickTarget.test.ts` (3 of 5 failed: click
  dispatched), `AutomationProfileOpenFast.test.ts` (landed in 5028 ms), `InputLateEcho.test.ts` (2 of 2 failed),
  `ReadOnlyEvaluate.test.ts` (2 of 3 failed), host `live_retro_tests.rs` (2 of 2 failed: no refusal step, no `c` on
  open).
- `node --test "src/**/*.test.ts"` in `apps/desktop`: 1537 pass, 5 skipped, 5 fail, all in
  `src/updates/applyVerifiedUpdate.test.ts` (swap helper script with real `/bin/sh`; imports nothing this change touches).
- `cargo test -p goat2-host-skills -p goat2-host-screen -p goat2-screen-cell -p goat2-host-device`: all pass except 46
  `direct_cdp` real-browser tests, which answer `Unavailable` because this Linux machine has no Chromium.
- `cargo fmt --all --check`, `cargo clippy` on the four crates with `--all-targets -D warnings`, `pnpm -r typecheck`,
  `pnpm check:ratchets` (exit 0), `pnpm check:parity` (0 findings): pass.
- NOT RUN: live Electron runs of the three B2 cases on a real page; the 46 `direct_cdp` tests (no Chromium here); iOS
  Simulator runs for the S3 recipes (text checked against code only).

## Review

- Round 1 (Codex `gpt-6.1-terra` high, on `3f568aeae8`): two P1s, fixed in `4dbf62b3a2`: a refusal after
  `DOM.scrollIntoViewIfNeeded` claimed nothing sent, and child-frame hit tests ignored the parent document. Two P2s
  fixed forward: remote echo entries carry `createdAt`, and pruning uses a 5 s watermark.
- Round 2 (same reviewer, on `4dbf62b3a2`): three P1s, fixed in the next commit with no third round (repo rule: at
  most two). (1) Observed main-frame refs carry the top frame's id, so the round-1 top-document check refused ordinary
  buttons; the probe now compares with `Page.getFrameTree`'s top frame. (2) An unmoved quad does not prove the scroll
  changed nothing (sticky targets, smooth scroll); the pre-scroll probe now decides "nothing sent", and every refusal
  after the scroll is `scrolled_*`. (3) A top-document frame check cannot see overlays in intermediate frames; it was
  removed, so child-frame clicks are never approved beyond what they were before. The P2 (closed shadow root iframe) went
  with it. Each fix has a test that fails on `4dbf62b3a2` (6 of 8 in `ScreenTabClickTarget.test.ts`) and passes now.
- GOAT 1: `packages/v1/contracts/src/agentSurface/entries/preview.ts` specifies evidence-confirmed click results; no
  v1 browser click implementation was found to compare against.

