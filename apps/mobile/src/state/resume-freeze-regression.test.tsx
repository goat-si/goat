// @vitest-environment jsdom
import { effectiveSnoozed } from "@goat2/client-runtime/state/thread-settled";
import { EnvironmentId, ProviderInstanceId, ThreadId } from "@goat2/contracts";
import type { EnvironmentShellState, EnvironmentThreadShell } from "@goat2/client-runtime/state/shell";
import * as Option from "effect/Option";
import { AsyncResult, Atom, AtomRegistry } from "effect/reactivity";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";

const expoClockMock = vi.hoisted(() => ({ is24Hour: true, calls: 0 }));

vi.mock("expo", () => ({
  requireNativeModule: () => ({
    is24HourFormat: () => {
      expoClockMock.calls += 1;
      return expoClockMock.is24Hour;
    },
  }),
}));

const rnPlatformMock = vi.hoisted(() => ({ os: "ios" as string }));

vi.mock("react-native", () => ({
  AppState: {
    currentState: "active",
    addEventListener: () => ({ remove: () => {} }),
  },
  Platform: {
    get OS() {
      return rnPlatformMock.os;
    },
  },
}));

vi.mock("@react-navigation/native", () => ({
  useFocusEffect: () => {},
}));

vi.mock("../connection/runtime", () => ({
  connectionAtomRuntime: {},
  focusMobileMachine: () => {},
  setMobileHomeEnvironment: () => {},
  setVisibleMobileMachines: () => {},
}));

vi.mock("../connection/catalog", () => ({
  environmentCatalog: {
    catalogValueAtom: Atom.make({ isReady: true, entries: new Map() }),
    networkStatusValueAtom: Atom.make("online"),
    stateAtom: () => Atom.make(AsyncResult.initial()),
  },
}));

vi.mock("@goat2/client-runtime/state/shell", async () => {
  const actual = await vi.importActual<typeof import("@goat2/client-runtime/state/shell")>(
    "@goat2/client-runtime/state/shell",
  );
  return {
    ...actual,
    createShellEnvironmentAtoms: () => ({}),
    createEnvironmentShellAtoms: () => ({
      stateAtom: () => Atom.make(AsyncResult.success(actual.EMPTY_SHELL_STATE)),
      stateValueAtom: () => Atom.make(actual.EMPTY_SHELL_STATE),
    }),
    createEnvironmentSnapshotAtom: () => () => Atom.make(null),
  };
});

import { scopedThreadKey } from "../lib/scopedEntities";
import type { HotShellSnapshot } from "../persistence/hot-shell-store";
import {
  attachForegroundResumeAppState,
  foregroundResumeCoordinator,
  installForegroundResumeCoordinator,
  resetForegroundResumeCoordinatorForTests,
} from "./foreground-resume-coordinator";
import { sameHotShellSnapshotContent } from "./shell";
import {
  clearComposerDraft,
  getComposerDraftSnapshot,
  installComposerDraftBackgroundFlush,
  setComposerDraftText,
  subscribeComposerDraftModelReconciliation,
  updateComposerDraftSettings,
} from "./use-composer-drafts";
import { resolveThreadListEffectiveNow } from "./use-visible-minute-clock";
import { useAndroid24HourClock } from "../features/threads/useMessageTimeFormatter";
import { createThreadFeedReturnTracker } from "../features/threads/useThreadFeedReturnLanding";
import {
  createWidgetWebViewLruPool,
  MAX_ACTIVE_MOBILE_WEBVIEWS_NORMAL,
} from "../features/threads/widgetWebViewLru";

function createCountingAppState() {
  let changeAdds = 0;
  let currentState = "active";
  const listeners = new Map<string, Set<(state?: string) => void>>();
  return {
    get currentState() {
      return currentState;
    },
    get changeAdds() {
      return changeAdds;
    },
    addEventListener(type: "change" | "blur" | "focus", listener: (state?: string) => void) {
      if (type === "change") changeAdds += 1;
      const set = listeners.get(type) ?? new Set();
      set.add(listener);
      listeners.set(type, set);
      return {
        remove() {
          set.delete(listener);
        },
      };
    },
    emit(nextState: string) {
      currentState = nextState;
      for (const listener of [...(listeners.get("change") ?? [])]) {
        listener(nextState);
      }
    },
    emitEvent(type: "blur" | "focus") {
      for (const listener of [...(listeners.get(type) ?? [])]) {
        listener();
      }
    },
  };
}

afterEach(() => {
  resetForegroundResumeCoordinatorForTests();
});

describe("ResumeFreeze-L3 regression proofs", () => {
  it("keeps a single native AppState change subscription across coordinator + draft background flush", () => {
    const appState = createCountingAppState();
    const stopCoordinator = installForegroundResumeCoordinator(appState, "ios");
    const stopDraftFlush = installComposerDraftBackgroundFlush(appState, "ios");
    const stopLeave = foregroundResumeCoordinator.subscribeLeave(() => {});
    const stopResume = foregroundResumeCoordinator.subscribeResume("deferred", () => {});

    expect(appState.changeAdds).toBe(1);
    expect(foregroundResumeCoordinator.nativeSubscriptionCount()).toBe(1);

    stopResume();
    stopLeave();
    stopDraftFlush();
    stopCoordinator();
  });

  it("ignores savedAt-only timestamp churn in sameHotShellSnapshotContent while detecting real changes", () => {
    const base: HotShellSnapshot = {
      schemaVersion: 1,
      savedAt: 1_000,
      lastRoute: null,
      activeMachineId: "env-1",
      machines: [
        {
          id: "env-1",
          name: "Mac",
          status: "online",
          route: "direct",
          waiting: 0,
          running: 1,
          unread: 0,
          lastActivityMs: 500,
          summarySeq: 12,
        },
      ],
      cards: [],
      pinnedBots: [],
      inboxCounts: { needsYou: 0, unread: 0, pendingApprovals: 0 },
      cursors: { "env-1": "12" },
      composerDrafts: {},
      outboxCount: 0,
    };

    expect(sameHotShellSnapshotContent(base, { ...base, savedAt: 9_999 })).toBe(true);
    expect(
      sameHotShellSnapshotContent(base, {
        ...base,
        savedAt: 9_999,
        inboxCounts: { needsYou: 1, unread: 0, pendingApprovals: 0 },
      }),
    ).toBe(false);
    expect(
      sameHotShellSnapshotContent(
        {
          ...base,
          pinnedBots: [
            { environmentId: "env-1", botId: "bot-1", name: "Nova", pinned: true, unreadCount: 0 },
          ],
        },
        {
          ...base,
          savedAt: 9_999,
          pinnedBots: [
            { environmentId: "env-1", botId: "bot-1", name: "Nova", pinned: true, unreadCount: 0 },
          ],
        },
      ),
    ).toBe(true);
    expect(
      sameHotShellSnapshotContent(
        {
          ...base,
          pinnedBots: [
            { environmentId: "env-1", botId: "bot-1", name: "Nova", pinned: true, unreadCount: 0 },
          ],
        },
        {
          ...base,
          pinnedBots: [
            { environmentId: "env-1", botId: "bot-1", name: "Nova", pinned: true, unreadCount: 2 },
          ],
        },
      ),
    ).toBe(false);
  });

  it("skips threadRefsAtom fan-out when no draft has modelSelection and re-activates when one does", () => {
    const registry = AtomRegistry.make();
    const envId = EnvironmentId.make("env-rec");
    const threadId = ThreadId.make("thr-rec");
    const draftKey = scopedThreadKey(envId, threadId);
    clearComposerDraft(draftKey);

    let refsReads = 0;
    const refsSource = Atom.make<ReadonlyArray<{ readonly environmentId: EnvironmentId; readonly threadId: ThreadId }>>([
      { environmentId: envId, threadId },
    ]).pipe(Atom.keepAlive);
    const threadRefsAtom = Atom.make((get) => {
      refsReads += 1;
      return get(refsSource);
    });
    const selection = { instanceId: ProviderInstanceId.make("codex"), model: "gpt-6" };
    const threadShellAtom = () =>
      Atom.make({
        environmentId: envId,
        id: threadId,
        modelSelection: selection,
      } as unknown as EnvironmentThreadShell);
    const shellStateAtom = () =>
      Atom.make(
        AsyncResult.success({
          status: "live",
          snapshot: Option.some({
            threads: [{ id: threadId, modelSelection: selection }],
          }),
        } as unknown as EnvironmentShellState),
      );

    const stop = subscribeComposerDraftModelReconciliation({
      registry,
      threadRefsAtom,
      threadShellAtom,
      shellStateAtom,
    });

    // No draft carries modelSelection -> threadRefsAtom was NOT read, and updates never trigger reads.
    expect(refsReads).toBe(0);
    registry.set(refsSource, [{ environmentId: envId, threadId }]);
    expect(refsReads).toBe(0);

    // Once a draft gains modelSelection, reconciliation automatically activates and clears the matched pick.
    updateComposerDraftSettings(draftKey, { modelSelection: selection });
    expect(refsReads).toBeGreaterThan(0);
    expect(getComposerDraftSnapshot(draftKey).modelSelection).toBeUndefined();

    stop();
    clearComposerDraft(draftKey);
  });

  it("staggers widget WebView foreground restoration 1 slot at a time and evicts immediately on background", () => {
    const pool = createWidgetWebViewLruPool();
    pool.updateSlot("w1", { visible: true, streaming: false, sizeVisible: 100 });
    pool.updateSlot("w2", { visible: true, streaming: false, sizeVisible: 100 });
    expect(pool.getActiveCount()).toBe(Math.min(2, MAX_ACTIVE_MOBILE_WEBVIEWS_NORMAL));

    pool.setAppState("background");
    expect(pool.getActiveCount()).toBe(0);

    // Step 1: only 1 WebView re-hydrates on the first post-resume frame.
    pool.stepForegroundRestore(1);
    expect(pool.getActiveCount()).toBe(1);

    // Step 2: full cap restores cleanly on the subsequent frame.
    pool.stepForegroundRestore(null);
    expect(pool.getActiveCount()).toBe(Math.min(2, MAX_ACTIVE_MOBILE_WEBVIEWS_NORMAL));
  });

  it("clears leftAt on cancel() so a Frame-0 user scroll never gets yanked back to the bottom", () => {
    let tail = "msg-1:5";
    let landed = 0;
    const tracker = createThreadFeedReturnTracker({
      tail: () => tail,
      catchingUp: () => false,
      jumping: () => false,
      landAtLatest: () => {
        landed += 1;
      },
    });

    tracker.leave("app");
    tail = "msg-2:10";
    // User scrolls on Frame 0 before return landing completes: cancel() clears leftAt.
    tracker.cancel();
    tracker.return("app");
    expect(landed).toBe(0);

    // Also ensure attachForegroundResumeAppState attaches cleanly.
    const appState = createCountingAppState();
    attachForegroundResumeAppState(appState, "ios");
    expect(foregroundResumeCoordinator.isManagedAppState(appState)).toBe(true);
  });

  it("unsnoozes mid-minute duration snoozes immediately on wake without spinning at 50 ms", () => {
    const snoozedUntil = "2026-12-14T10:00:15.000Z";
    const flooredMinute = "2026-12-14T10:00:00.000Z";
    const wakeWallClock = "2026-12-14T10:00:15.050Z";

    const snoozedThread = {
      snoozedUntil,
      hasPendingApprovals: false,
      hasPendingUserInput: false,
    };

    // Before wake timer fires, floored minute keeps the thread snoozed.
    expect(
      effectiveSnoozed(
        snoozedThread,
        { now: resolveThreadListEffectiveNow(flooredMinute, null) },
      ),
    ).toBe(true);

    // Once the wake timer records the exact wall clock, effectiveNow immediately passes snoozedUntil.
    const effectiveAfterWake = resolveThreadListEffectiveNow(flooredMinute, wakeWallClock);
    expect(effectiveAfterWake).toBe(wakeWallClock);
    expect(effectiveSnoozed(snoozedThread, { now: effectiveAfterWake })).toBe(false);

    // Once the minute clock advances past the wake floor, the minute clock takes over again.
    expect(resolveThreadListEffectiveNow("2026-12-14T10:01:00.000Z", wakeWallClock)).toBe(
      "2026-12-14T10:01:00.000Z",
    );
  });

  it("never wedges feed return landing across transient inactive -> active overlays", () => {
    const appState = createCountingAppState();
    const stopCoordinator = installForegroundResumeCoordinator(appState, "ios");
    let tail = "msg-1:5";
    let landed = 0;
    const tracker = createThreadFeedReturnTracker({
      tail: () => tail,
      catchingUp: () => false,
      jumping: () => false,
      landAtLatest: () => {
        landed += 1;
      },
    });
    const stopBg = foregroundResumeCoordinator.subscribeBackground(() => tracker.leave("app"));
    const stopUrgent = foregroundResumeCoordinator.subscribeResume("urgent", () =>
      tracker.return("app"),
    );

    // Transient Control Center / Face ID overlay does not wedge away.app = true.
    appState.emit("inactive");
    appState.emit("active");
    tracker.cancel();

    // Subsequent real background -> active with a new tail still lands properly.
    appState.emit("background");
    tail = "msg-2:12";
    appState.emit("active");
    expect(landed).toBe(1);

    stopUrgent();
    stopBg();
    stopCoordinator();
  });

  it("flushes composer drafts after Android blur -> focus -> edit -> background without skipping", () => {
    const appState = createCountingAppState();
    const stopCoordinator = installForegroundResumeCoordinator(appState, "android");
    const stopFlush = installComposerDraftBackgroundFlush(appState, "android");
    const draftKey = scopedThreadKey(EnvironmentId.make("env-draft"), ThreadId.make("thr-draft"));
    const leaveReasons: Array<{ reason: string; firstLeave: boolean }> = [];
    const stopProbe = foregroundResumeCoordinator.subscribeLeave(
      (reason, firstLeave) => leaveReasons.push({ reason, firstLeave }),
      { includeBackgroundAfterLeave: true },
    );

    appState.emitEvent("blur");
    appState.emitEvent("focus");
    setComposerDraftText(draftKey, "unsaved after focus");
    appState.emit("background");

    // Coordinator marks the post-focus background as a fresh firstLeave so draft flush always runs.
    expect(leaveReasons).toEqual([
      { reason: "blur", firstLeave: true },
      { reason: "background", firstLeave: true },
    ]);

    stopProbe();
    stopFlush();
    stopCoordinator();
    clearComposerDraft(draftKey);
  });

  it("resets cached Android 24-hour clock when last consumer unmounts so next mount reads fresh", () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    rnPlatformMock.os = "android";
    expoClockMock.is24Hour = true;
    expoClockMock.calls = 0;
    const seen: Array<boolean | undefined> = [];

    function ClockProbe() {
      seen.push(useAndroid24HourClock());
      return null;
    }

    const root1 = createRoot(document.createElement("div"));
    act(() => root1.render(<ClockProbe key="t1" />));
    expect(seen.at(-1)).toBe(true);

    // Keyed remount in the same root (e.g., Android thread-to-thread switch): t1 cleanup runs before
    // t2 mount effect and must NEVER overwrite is24Hour with undefined.
    act(() => root1.render(<ClockProbe key="t2" />));
    expect(seen.at(-1)).toBe(true);
    expect(seen.includes(undefined)).toBe(false);

    act(() => root1.unmount());

    // System setting changes while zero consumers are mounted.
    expoClockMock.is24Hour = false;
    const root2 = createRoot(document.createElement("div"));
    act(() => root2.render(<ClockProbe key="t3" />));
    expect(seen.at(-1)).toBe(false);
    act(() => root2.unmount());
    rnPlatformMock.os = "ios";
  });
});
