import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

import {
  getStartupMetrics,
  markInteractive,
  resetStartupMetricsForTests,
} from "../../lib/startupMetrics";
import {
  HOT_SHELL_SCHEMA_VERSION,
  readHotShellSnapshotSync,
  resetHotShellStoreForTests,
  writeHotShellSnapshotSync,
} from "../../persistence/hot-shell-store";
import {
  createLaunchSplashHomeRows,
  FRAME_ZERO_SPLASH_GUARD_MS,
  splashCanHide,
} from "./home-launch-splash";

const launched = {
  preferencesReady: true,
  hotShellReady: true,
  homeRowsPending: false,
  waitEnded: false,
};

describe("progressive Frame-0 launch splash (<100ms non-blocking boot)", () => {
  beforeEach(() => {
    resetHotShellStoreForTests();
    resetStartupMetricsForTests(0);
  });

  it.each([
    {
      name: "hides immediately at Frame 0 once preferences and synchronous hot-shell read are ready",
      input: launched,
      hides: true,
    },
    {
      name: "waits briefly while Home lays out initial cached rows",
      input: { ...launched, homeRowsPending: true },
      hides: false,
    },
    {
      name: "stops waiting for rows at the <100ms Frame-0 layout guard",
      input: { ...launched, homeRowsPending: true, waitEnded: true },
      hides: true,
    },
    {
      name: "waits briefly for appearance before the 80ms guard when neither full prefs nor boot mirror is ready",
      input: { ...launched, preferencesReady: false, bootAppearanceReady: false, waitEnded: false },
      hides: false,
    },
    {
      name: "hides immediately at Frame 0 when mirrored boot appearance is ready even while full Runtime.layer preferences are still loading",
      input: { ...launched, preferencesReady: false, bootAppearanceReady: true, waitEnded: false },
      hides: true,
    },
    {
      name: "stops waiting for preferences at the 80ms guard so splash never blocks past FRAME_ZERO_SPLASH_GUARD_MS",
      input: { ...launched, preferencesReady: false, bootAppearanceReady: false, waitEnded: true },
      hides: true,
    },
  ])("the launch splash $name", ({ input, hides }) => {
    expect(splashCanHide(input)).toBe(hides);
  });

  it("reads cached 30-host hot shell synchronously, hides splash without async waits, and marks interactive < 100ms", () => {
    writeHotShellSnapshotSync({
      schemaVersion: HOT_SHELL_SCHEMA_VERSION,
      savedAt: Date.now(),
      lastRoute: "Home",
      activeMachineId: "machine-0",
      machines: Array.from({ length: 30 }, (_, index) => ({
        id: `machine-${index}`,
        name: `Host ${index}`,
        status: index === 0 ? "online" : "sleeping",
        route: index === 0 ? "direct" : "via-home",
        waiting: 0,
        running: index === 0 ? 1 : 0,
        unread: 0,
        lastActivityMs: Date.now(),
        summarySeq: 1,
      })),
      cards: [],
      pinnedBots: [],
      inboxCounts: { needsYou: 0, unread: 0, pendingApprovals: 0 },
      cursors: {},
      composerDrafts: {},
      outboxCount: 0,
    });

    const bootStartedAt = performance.now();
    resetStartupMetricsForTests(bootStartedAt);

    // Zero awaits: read L1 hot shell synchronously and check splash hide eligibility.
    const snapshot = readHotShellSnapshotSync();
    expect(snapshot?.machines).toHaveLength(30);
    expect(FRAME_ZERO_SPLASH_GUARD_MS).toBeLessThan(100);
    expect(
      splashCanHide({
        preferencesReady: true,
        hotShellReady: snapshot !== null,
        homeRowsPending: false,
      }),
    ).toBe(true);

    const metrics = markInteractive({ source: "cached-shell-frame-0" });
    expect(metrics.durationMs).not.toBeNull();
    expect(metrics.durationMs!).toBeLessThan(100);
    expect(getStartupMetrics().interactiveAt).not.toBeNull();
  });

  it("hides immediately at Frame 0 on fresh install when readHotShellSnapshotSync() returns null", () => {
    expect(readHotShellSnapshotSync()).toBeNull();
    expect(
      splashCanHide({
        preferencesReady: true,
        hotShellReady: true,
        homeRowsPending: false,
        waitEnded: false,
      }),
    ).toBe(true);
  });

  it("the launch splash is held only while a Home list has rows to lay out", () => {
    const rows = createLaunchSplashHomeRows();
    const onChange = vi.fn();
    rows.subscribe(onChange);

    const release = rows.hold();
    expect(rows.pending()).toBe(true);
    release();
    expect(rows.pending(), "a list that lost its rows releases the splash").toBe(false);
    expect(onChange).toHaveBeenCalledTimes(2);

    const releaseLater = rows.hold();
    const releaseOther = rows.hold();
    releaseLater();
    release();
    expect(rows.pending(), "another list still has rows to lay out").toBe(true);

    rows.settle();
    expect(rows.pending()).toBe(false);
    releaseOther();
    rows.hold();
    expect(rows.pending(), "a list that mounts after the launch holds nothing").toBe(false);
  });
});
