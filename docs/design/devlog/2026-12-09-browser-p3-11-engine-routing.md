# Browser 4.1 P3-11: engine routing for agent tabs (Aside, Ego, GOAT browser)

## Goal
Close the three gaps the Browser 4.1 audit found on `origin/goat2` d04009cf6b (#4816 included): the
`BrowserEngine` contract and `BrowserEnginePill.tsx` existed, but no host code chose an engine, every
`goat_screen_run` row wrote `engine: None`, and the web pill was hardcoded to `"builtin"` in three places.
Rules come from PRD `part3/engines.md` section 2: order Aside, Ego, GOAT browser; a named engine wins;
otherwise local development pages use GOAT browser; readiness is checked per device on first use (at most
2 s); one long-lived `aside mcp`; never a silent engine switch.

## Decisions
- **Default stays GOAT browser.** `GOAT2_BROWSER_ENGINE` (unset = default; `auto`, `aside`, `ego`,
  `builtin`) selects routing. Aside does not yet serve ref-based observe, click and type (the GOAT browser
  observe pipeline keys elements by `backendNodeId`/`frameId`, Aside's `snapshot()` gives per-snapshot
  `eN` refs), so routing every non-local page to Aside by default would break agent clicks on any Mac with
  Aside signed in. Origin agreed 2026-12-09. **Flipping the default to `auto` waits for the follow-up slice
  that wires observe, click and type through the persistent Aside repl.**
- **Pure routing** (`crates/goat2-host-screen/src/screen/engines/routing.rs`): `plan(selection, url)`;
  local pages are `localhost`, `*.localhost`, loopback and unspecified IPv4/IPv6, `*.test`, `*.local`,
  `file:`. Reason and attempt texts are a fixed vocabulary because they are persisted on the cell row:
  never a URL, title or engine error text (tested).
- **RoutingTabPort** (`engines/port.rs`) wraps the existing `FallbackTabPort` and is what the supervisor
  gets (`core/host_open.rs`). External engines are diagnosed only when a plan reaches them (zero checks
  with the default; tested). Every tab stays on the engine that opened it: calls on an Aside tab never go
  to GOAT browser, even after Aside stops (refused `disconnected`/`tab_closed`). An external open that may
  have landed (no answer, unknown) is never repeated in another engine. A refused or unavailable open
  falls through to the next engine and is recorded as an attempt. A later tab in a different engine than
  the thread used says so in the reason ("this thread used Aside before").
- **AsideEngine** (`engines/aside.rs`): one `aside mcp` child per host (stdio MCP, `engines/mcp_stdio.rs`),
  started on first use, env scrubbed with `scrub_host_runtime_env`, killed on drop. Probe
  `console.log('ASIDE_READY')` through the `repl` tool. States: CLI missing or no `repl` tool ->
  `not_installed`; CLI says "Sign in first: run 'aside login'" -> `not_signed_in`; "Aside isn't running" or
  any other failure -> `not_running`; no answer in 2 s -> `busy`. Ready is kept until a call fails;
  not-ready is rechecked after 30 s. Served ops: open, navigate, back/forward, reload, close, status,
  read_page. Everything else is refused `unsupported_op` without a call. Tabs are keyed to the session
  epoch, so a restarted `aside mcp` never runs a call on an old tab.
- **Ego** has no adapter yet: in the automatic order it is recorded as an attempt ("GOAT cannot drive this
  engine on this host yet").
- **Contract (additive):** `TurnItemBody::ScreenCell.engineChoice?: EngineChoice` beside the existing
  `engine`; `SCREEN_ENGINE_MAX_ATTEMPTS = 8` checked on write in `goat2-thread-store/src/known.rs`.
  Older rows read without it; older clients ignore it.
- **Reporting:** `core/mcp_ops/screen_run.rs` marks the router before the cell and reads the thread's latest
  choice after it; the device is this machine's name (`WsHost::this_machine`). The result gets `engine`
  and the row gets `engine` + `engineChoice`. Code-mode rows (`goat_run`, `environment.rs`) keep none.
- **Web:** `apps/web/src/v1/seam/goat2/browser/ThreadBrowserEnginePill.tsx` reads the thread's latest
  `screen_cell` row from the host snapshot and feeds `engine` + `choice` to `BrowserEnginePill`. Used by
  `V1BrowserTab.tsx`, `RemoteBrowserLiveView.tsx` and the browser card in `PreviewSessionStack.tsx`. A thread
  with no browser cell shows GOAT browser (what the panel itself draws).

## GOAT 1
GOAT 1 had no engine choice (PRD scope table row 18, "GOAT 2 new"), so nothing to lift. Aside behaviour
follows the PRD and the Aside CLI 1.26 `aside mcp` tool schema (`repl` requires `title` and `code`).
GOAT 1's preview badge is a static "in GOAT browser" label; the `TabSend` rule it carries (`NotSent` was
never written, `NoAnswer` was written and is never replayed) is kept by the router.

## Reviews (Codex xai/grok-4.7 xhigh, one round each, on 0ec0e422d3)
- A-Gate (design): PASS, no P0/P1. P2s fixed: schemeless (`localhost:3000`) and IPv4-mapped loopback
  count as local; only an engine that could not serve (`unavailable`, `disconnected`, `tab_limit`, with no
  dispatched receipt) falls through to the next engine; the local toolbar pill stays visible when the
  choice records a failed attempt; the store refuses engine reasons over 512 characters or containing
  `://` (`is_storable_engine_reason`).
- C-Gate (code): one P1, fixed. A dead `aside mcp` made the next open fail on write but reported it as
  possibly landed, so the tab never fell back. Now a failed or cut write is `McpError::NotSent` ->
  `TabSend::NotSent`, the session and the ready answer are dropped, and the router tries the next engine.
  P2s fixed: a partly read answer survives a read deadline (buffer owned by the session, framing kept);
  each repl call prints its result behind a random per-call marker; external tab bindings are never
  evicted and a full Aside table refuses new opens with `tab_limit`; `listTabs` is refused while the
  thread holds an external tab.

## Follow-ups
- Flip the default to `auto` once Aside serves observe, click and type through the persistent repl.
- Remember an in-doubt external open per thread so a later open of the same work does not start in
  another engine (A-Gate P2; today the in-doubt open itself is never repeated).
- Tabs opened through `aside mcp` outlive that session: a new session sees them as the person's tabs and
  cannot close them (`closeTab` only detaches; browser protocol methods are private to the CLI). A dead
  session therefore leaves its tabs open in Aside.
- `EngineChoice.device` is `this machine` when the mesh has no machine ref yet.

## Verification
Measured on this Mac (Aside CLI 1.26.1126.1735): `aside mcp` initialize 0.13 s, `ASIDE_READY` probe 0.18 s.

- Red first: with `plan()`, the local rule, tab affinity, the attempts record and the diagnosis classifier
  stubbed, `cargo test -p goat2-host-screen --lib screen::engines` failed 17 of 36; restored: 36 passed.
  With the web wrapper hardcoded to `"builtin"`, `ThreadBrowserEnginePill.test.tsx` failed 2 of 4; restored:
  4 passed.
- `cargo test -p goat2-host-screen -p goat2-contracts -p goat2-thread-store`: 1460 passed, 0 failed.
- `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated` regenerated 2 TS files and 7
  schemas; the drift test passes.
- Real Aside (opt-in `live_aside_round_trip`, `--include-ignored`): diagnose ready, open example.com in a
  background tab, read_page, close: passed in 0.81 s.
- After the review fixes: `cargo test -p goat2-host-screen` 359 passed, 0 failed, 1 ignored (the live
  test); `cargo test -p goat2-thread-store -p goat2-contracts` 1107 passed, 0 failed; the host-level
  `screen::engine_choice_host_tests` passed; `cargo clippy` (`-D warnings`, the five touched crates,
  all targets) and `cargo fmt --all --check` exit 0; `pnpm check:ratchets` exit 0 (`host-core-src-lines`
  170116 / 170313); `python3 scripts/v1-lift.py --check` 0 problems; `node scripts/check-discipline.ts`
  0 findings; `apps/web` typecheck exit 0; vitest unit `src/v1/seam/goat2/browser` +
  `preview-sessions` 237 passed; vitest browser (Chromium) `ThreadBrowserEnginePill.browser.test.tsx` +
  `V1BrowserTab.browser.test.tsx` 10 passed.
- NOT RUN: full workspace `cargo test` and cross-OS CI (left to fast CI and the batched full run);
  the packaged Dev app with `GOAT2_BROWSER_ENGINE=auto` (the pill evidence is the Chromium capture of the
  real panel above).

