# Desktop stage, last view of a computer-use run, calm update notices (lane W3-L7, P1-19)

## Goal

A person who lets an agent use a desktop app sees GOAT and that app side by side without arranging windows, sees how the
app looked when the agent finished, learns quietly that an update is ready, reads in one plain line what an MCP approval is
about, and keeps a prepared update when the app folder moves while it waits.

Work class C3. Branch `goat/cf6d6cdd` into `goat2`. `crates/goat2-host-core/src` is unchanged and no ratchet cap is raised.

## Baseline & Audit Evidence

Planned against `f87a5d84591`, rebased onto `bd6059e164`. Read in the code at the first commit:

- `stageModeTiling.ts` had four manual presets. Nothing told the desktop which window an agent held in front.
- The automation driver's manifest refuses to move windows on purpose. It still does.
- `capture_ephemeral_final_screenshot` had no caller outside tests, and the engine's `on_turn_ended` has none in production.
  `finish_cursor_run` is the hook every run end reaches.
- `stop_for_disabled` ends every helper service, whoever still holds one.
- The swap script compares the old bundle's identity only when it looks for leftover processes. A different bundle put at the
  installed path was replaced by the update.

The code review of the first version found 5 blocking points (a hostile approval text that froze the window, a server that
could name another app, a failed picture that restarted the shared driver, a helper call longer than the host's limit, and two
ways to lose the record of a moved window), 5 lesser and 4 minor ones. Round 2 (GO, no
blocking point) confirmed 11 as closed and 3 as partly closed, and added one lesser point. Of those four, two were fixed after
round 2 with a test each (old positions used by calls outside the shared input path, a late ready report from a helper that is
gone). That last change was not reviewed again. The other two are listed under Open Gaps.

An independent plan audit found 9 blocking points in round 1 and 2 in round 2. All were taken into the design before the
code they concern was written.

## Decisions

1. **The stage is opt-in** (Settings, Computer use, off by default) and macOS only. GOAT takes 38% on the side it already
   stands, the app the rest, on displays at least 1280 points wide. It waits 150 ms before it moves and 400 ms before it
   lets go. It never shows, raises or focuses a window.
2. **GOAT's signed helper moves the app's window**, through public Accessibility attributes. Only the UI's bearer token can
   ask, and only for the exact window a running agent holds in front. The host records the old frame before anything moves,
   one lock covers a whole move or a whole restore, and a restore that starts first stops a move that has not happened yet.
3. **The way back needs no lease and no driver.** The record keeps the helper alive after a stop or a lock, and turning
   computer use off restores before the helpers end. A window the person moved meanwhile stays where they put it. An app that
   cannot get narrow enough is put back at once and left alone until another window is in front.
4. **The indicator is the existing native window border**, kept on for the staged window even when the border setting is off
   or the agent is thinking. GOAT's saved window size is never the staged one.
5. **The held window has its own stream**, `GET /api/computer-use/stage/foreground`, because the activity state is built field by
   field in host-core.
6. **The last picture** is taken after a run whose input was admitted, with the driver it used. It asks nobody, starts nothing
   and gives up when a stop, a lock, Plan mode, a denial, another thread or an unhealthy driver is in the way, or after 2 s. A
   picture that fails marks, repairs and restarts nothing: the next call finds the driver as it was. The host shelf is 16 MiB for 60 s and
   gives each picture out once. The app keeps 16 MiB, one per thread, in memory only. The next run, a dismissal or an
   emergency stop drops it, also while no thread is open. A run that failed or was interrupted gets a picture too: that hook does not know the outcome.
7. **The update notice** floats under the title bar like the other status notices. As a full-width row it pushed the composer
   out of the window and stood under the macOS window buttons. It shows for "install on quit" (the default) and "restart when
   idle", never for "paused" or over a recovery notice. Restart ignores clicks for 500 ms. Later hides that version in every
   window for 24 h, in memory.
8. **The approval line** says what the tool's name suggests and says so. It takes the riskiest word of the whole name. A server's
   own message never decides which app the line names, and only the first 600 characters are read, in linear time. The original request stays complete below it, now also
   when the provider process is gone. Names lose control, direction and invisible characters and are shown as text.
9. **The update supervisor** waits for the app and its host, follows a bundle that moved on the same volume, and then becomes
   the unchanged swap script. When another bundle stands at the installed path and the tracked one is gone or in the Trash, it
   makes the script discard the update, so that bundle is never touched. A supervisor that is missing, does not start or ends
   before it reports ready is replaced by the script alone, once it is certainly gone. It is built and signed with the app's other helpers.
10. The routes live in `goat2-host-ws`, because the `goat2-host` facade may only shrink.

An admin-hold notice from the roadmap entry is not part of this: no such state exists in the app.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/cf6d6cdd` | W3-L7 | all five parts | see the PR (2026-12-25) |

## Verification Proofs

On the rebased branch:

- `cargo test -p goat2-host-cua --lib`, `cargo test -p goat2-host --test stage_routes`,
  `cargo test -p goat2-host-ws --test route_wire_classification`: all pass.
- `cargo clippy -p goat2-host-cua -p goat2-host-ws -p goat2-host --all-targets -- -D warnings`, `cargo fmt --check`: clean.
- `scripts/test-computer-use-helper.sh`: all suites pass except `HelperSafetyTests`, no private system symbols. That suite fails the same way on
  unchanged `bd6059e164`: #7309 added a check for a password-manager app id that is not in the always-blocked list. This lane
  does not touch those files.
- `node --test apps/desktop/src/updates/updateSupervisor.test.ts`: compiles the real supervisor and runs the real swap script
  against 14 moves. One case failed about once in 14 runs because its fixture created a file before writing it. With an atomic
  write it passed 18 of 18.
- Web and desktop typecheck, `pnpm check:ratchets`, `check:parity`, `check:i18n` (9 languages), `scripts/check-discipline.ts`: clean.
- New behaviour was written test first. The new-module tests of the banner, the summary and the desktop coordinator first failed
  only because the module was missing.

NOT RUN: a signed and notarized build, a real update of an installed app, a live window move on a person's desktop, a move to
another volume, two real Electron windows sharing a snooze, the web browser-mode tests (their Chromium build is not installed on
this machine), Linux and Windows desktop runs, the full suite.

## Open Gaps

- A helper that crashes while a window is staged cannot put it back until a helper runs again. The shell retries twice and at
  each later change. Only the window's size is affected.
- While one staged window cannot be put back (minimized, full screen, or closed but kept by its app), no other window is
  staged. Next step: set such a record aside after the retries and take it up again when the window returns.
- Turning computer use or screen capture off in one window clears the last pictures there, not in other windows. Next step:
  clear them from the host's settings feed.
- Pictures of threads on another machine are not fetched.
- Between the supervisor's last identity check and the script's exchange a bundle could still be replaced. The script alone has
  the same gap.
