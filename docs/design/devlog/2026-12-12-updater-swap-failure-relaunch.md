# Updater swap failure relaunch

- Base: `d00f54238d3bd57f32b2c1f6b34255d6fb8acfd9`.
- RED: `node --test --test-name-pattern='relaunches the old tarball executable|relaunches the old app in the background when only' apps/desktop/src/updates/applyVerifiedUpdate.test.ts` reported 0 pass, 2 fail: old executable relaunch timed out; old app was not relaunched after host timeout. Tests committed as `971fe4c76b6`.
- Fix: preserve separate old and new relaunch paths; after a host timeout, relaunch the old app only if the GUI has exited. Background activation is retained.
- Verification: targeted helper tests passed (3 pass, 0 fail); final gates recorded in lane report.
- NOT RUN: real packaged Linux and macOS runs.
