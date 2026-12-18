# Windows computer use: observe on a closed window (#5973) and readiness (#4090)

Base `79c6a83ed4` (`origin/goat2`). Scope is `crates/goat2-host-cua/src/cua/`. Native Windows 11 x64, pinned
driver `0.73.1-goat.15` (`cua-driver --version`), isolated Electron 45.8.2 windows from a scratch folder.

## Plan and audit

- #5973 reported `app.observe()` on an admitted Electron window answering `unsupported` ("This is not supported
  here.") after about 520 ms, with `bind_app` confirmed. #5977, #5980 and #6175 already gave typed guidance for
  `unsupported`, `background_unavailable` and manifest tree refusals, tested only with scripted drivers.
- #4090 reported GOAT 1 Nightly helper verification failing at `restart`. Its cause (SDK contract 0.8.0 against
  driver contract 0.9.0) was fixed on the GOAT 1 line by #4831. GOAT 2 checks readiness over MCP stdio, and
  `apps/desktop` on `goat2` has no helper restart verification path (no `failedStep` or "could not restart").
- Reproduce both live on Windows before changing code. Fix only what reproduces, red first.

## Findings

- Open Electron windows work: the host engine (`CuaAppEngine`, real driver, scripted allow-once approval) bound and
  observed a background, a minimized and a foreground Electron window, three reads each, 330-1030 ms, full trees.
  The raw driver over stdio MCP read them too. A fresh Electron window's first read takes about 510 ms (Chromium
  accessibility starts lazily) and returns its page content. The host's own parent Electron window is refused at
  bind with `app_excluded`.
- Reproduced: a bound window that closes. The pinned Windows driver never sends `window_id_not_found` here.
  - Process exited: `bounded_resource_outside_manifest` ("desktop pid N window W is outside the capability
    manifest"). Observe answered `unsupported`, "Outside computer use manifest", next step "Request admission via
    computer_use.request", recovery `ask_user`, after 557-744 ms: the reported code and timing, and wrong advice
    for an app that was already admitted.
  - Window closed, process alive (Electron destroys the window and opens another): `tool_invocation_failed`,
    "No window with window_id W exists". Observe answered `downstream_failure` ("The desktop driver reported a
    failure.").
  - Neither dropped the dead binding.
- #4090 on GOAT 2: the host readiness probe (`status::read` with the real driver,
  `the_real_driver_answers_the_probe`) answered `ready` in 5 of 5 runs, about 140 ms each, with no driver left
  behind. Not reproducible on `goat2`.
- Stale Windows-only test: `windows_restart_failed_probe_is_not_reused_by_the_next_full_check`
  (`engine/tests/readiness_snapshot_tests.rs`, #5980) failed on native Windows at the base with
  `computer_use_driver_missing`. #6201 made the first Windows preflight blocker win, so a launch with no driver
  files now stops at the missing UI Automation helper and never reaches the probe the test protects. Its checks ran
  on macOS and Linux, where this `cfg(windows)` test does not compile. The test now places
  `cua-driver-uia.exe` beside the missing driver, so the probe runs, fails with `computer_use_unavailable` and
  is not cached. Failed at the base, passes now.

## Change

- `ObserveDriver::window_gone(window_id)` (`desktop/observe.rs`), default `None`. The engine adapter
  (`engine/driver_adapters.rs`) answers it on Windows from the window handle through
  `uipi::window_owner_pid` (`GetWindowThreadProcessId`): a driver `window_id` is the HWND.
- `verify` (`desktop/observe.rs`): a failed read of the bound window (`unsupported`, `driver_refused`,
  `downstream_failure` or `target_missing`, nothing started, no possible commit) that the OS proves closed
  becomes `target_missing` / `window_gone` ("That window is closed", "Call screen.discover() and bind an open
  window.") and evicts the target. A lock or a person's stop keeps its own answer. An open window, or a host that
  cannot tell (macOS, Linux), keeps the driver's answer, so a real manifest denial still asks for admission.

## Proof

- Red first: `cargo test -p goat2-host-cua --lib -- closed_window open_window_read` failed
  `closed_window_read_reports_the_window_gone` with `left: "unsupported"`, `right: "target_missing"` before
  `verify` used the new check. Green after.
- `cua::uipi::tests::a_destroyed_window_has_no_owner` (Windows only) creates a message-only window, sees its owner,
  destroys it and sees none.
- Live, through the engine with the real driver (a temporary ignored test, removed before commit):
  - Process killed after bind: before, `unsupported` / "Outside computer use manifest"; after, `target_missing`
    / `window_gone` in 3 of 3 reads.
  - Window replaced while the process lives: before, `downstream_failure`; after, `target_missing` /
    `window_gone` in 3 of 3 reads.
  - Open window: 3 of 3 full reads after the change, clean engine shutdown.
- Gates: see the pull request.
- NOT RUN: GOAT 2 packaged app flow with a person's approval prompt (nobody at the machine), the original GOAT 1
  Nightly, macOS and Linux (the change returns `None` there and their tests run in CI).
