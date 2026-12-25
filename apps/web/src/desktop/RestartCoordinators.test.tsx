// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { DesktopUpdateState, Goat2DesktopBridge, UpdateActionResult } from "../env.d.ts";
import { ConfirmUpdateWorkspace, resetConfirmUpdateWorkspaceForTests } from "./ConfirmUpdateWorkspace.tsx";
import { createDesktopUpdatesStore, describeDesktopUpdateStatus } from "./desktopUpdates.ts";
import {
  RestartActiveWorkDialog,
  RestartProgressOverlay,
  UpdateReadyBanner,
  UpdateRecoveryBanner,
} from "./RestartCoordinators.tsx";

function makeState(overrides: Partial<DesktopUpdateState> = {}): DesktopUpdateState {
  return {
    epoch: "epoch-1",
    seq: 1,
    installPolicy: "restart-when-idle",
    pendingUpdate: null,
    recoveryStatus: null,
    hostArch: "arm64",
    appArch: "arm64",
    runningUnderArm64Translation: false,
    enabled: true,
    status: "ready",
    channel: "nightly",
    currentVersion: "2.0.0",
    availableVersion: "2.1.0",
    downloadedVersion: "2.1.0",
    stagedVersion: "2.1.0",
    stagingPhase: null,
    preStaged: true,
    progress: { percent: 100 },
    restart: null,
    errorDetail: null,
    releaseNotes: [],
    omittedReleaseCount: 0,
    downloadPercent: 100,
    checkedAt: "2026-12-10T00:00:00Z",
    message: null,
    errorContext: null,
    canRetry: true,
    pendingRestartReason: null,
    ...overrides,
  };
}

let container: HTMLDivElement | null = null;
afterEach(() => {
  if (container) {
    container.remove();
    container = null;
  }
  resetConfirmUpdateWorkspaceForTests();
  delete (window as { goat2Desktop?: unknown }).goat2Desktop;
  vi.restoreAllMocks();
});

function mount(element: React.ReactElement) {
  container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  act(() => {
    root.render(element);
  });
  return {
    container,
    rerender: (next: React.ReactElement) => {
      act(() => {
        root.render(next);
      });
    },
    unmount: () => {
      act(() => {
        root.unmount();
      });
    },
  };
}

describe("Slice U1 — Frontier Restart UX & Store Convergence", () => {
  it("restarts the guard when a new version appears and hides for paused or deferred updates", async () => {
    let now = 1000;
    let push: ((state: DesktopUpdateState) => void) | undefined;
    const install = vi.fn(async () => ({ accepted: true, completed: false, state: makeState() }));
    const store = createDesktopUpdatesStore(() => ({ getUpdateState: async () => makeState(), onUpdateState: (listener: (state: DesktopUpdateState) => void) => { push = listener; return () => {}; }, installUpdate: install } as unknown as Goat2DesktopBridge));
    const unsub = store.subscribe(() => {});
    await store.refresh();
    const view = mount(<UpdateReadyBanner store={store} nowMs={() => now} />);
    now += 1000;
    act(() => push?.(makeState({ seq: 2, stagedVersion: "3", downloadedVersion: "3", availableVersion: "3" })));
    now += 499;
    act(() => view.container.querySelector<HTMLButtonElement>("[data-update-ready-restart]")?.click());
    expect(install).not.toHaveBeenCalled();
    now++;
    act(() => view.container.querySelector<HTMLButtonElement>("[data-update-ready-restart]")?.click());
    expect(install).toHaveBeenCalledTimes(1);
    act(() => push?.(makeState({ seq: 3, installPolicy: "paused" })));
    expect(view.container.querySelector("[data-update-ready-restart]")).toBeNull();
    act(() => push?.(makeState({ seq: 4, pendingRestartReason: "running-work" })));
    expect(view.container.querySelector("[data-update-ready-restart]")).toBeNull();
    view.unmount();
    unsub();
  });
  it("keeps a failed install hidden after the recovery notice is dismissed", async () => {
    const state = makeState({ notAppliedVersion: "2.1.0" });
    const store = createDesktopUpdatesStore(() => ({ getUpdateState: async () => state, onUpdateState: () => () => {} } as unknown as Goat2DesktopBridge));
    const unsub = store.subscribe(() => {});
    await store.refresh();
    const view = mount(<><UpdateRecoveryBanner store={store} /><UpdateReadyBanner store={store} /></>);
    act(() => view.container.querySelector<HTMLButtonElement>("[data-recovery-dismiss]")?.click());
    expect(view.container.querySelector("[data-update-ready-restart]")).toBeNull();
    view.unmount();
    unsub();
  });
  it("shows a ready update and guards restart at 499ms, allowing it at 500ms", async () => {
    let now = 1000;
    const install = vi.fn(async () => ({ accepted: true, completed: false, state: makeState() }));
    const store = createDesktopUpdatesStore(() => ({ getUpdateState: async () => makeState(), onUpdateState: () => () => {}, installUpdate: install } as unknown as Goat2DesktopBridge));
    const unsub = store.subscribe(() => {});
    await store.refresh();
    const view = mount(<UpdateReadyBanner store={store} nowMs={() => now} />);
    const button = view.container.querySelector<HTMLButtonElement>('[data-update-ready-restart]');
    expect(button).not.toBeNull();
    now += 499;
    act(() => button?.click());
    expect(install).not.toHaveBeenCalled();
    now += 1;
    act(() => button?.click());
    expect(install).toHaveBeenCalledTimes(1);
    view.unmount();
    unsub();
  });
  it("drops stale invoke responses and delayed replies from retired epochs (P1 #6)", async () => {
    const holder: { push: ((s: DesktopUpdateState) => void) | null } = { push: null };
    let resolveOldRefresh!: (s: DesktopUpdateState) => void;
    const bridge: Partial<Goat2DesktopBridge> = {
      getUpdateState: () =>
        new Promise<DesktopUpdateState>((resolve) => {
          resolveOldRefresh = resolve;
        }),
      onUpdateState: (listener) => {
        holder.push = listener;
        return () => {
          holder.push = null;
        };
      },
    };
    const store = createDesktopUpdatesStore(() => bridge as Goat2DesktopBridge);
    const unsub = store.subscribe(() => {});

    // Newer push arrives on epoch-1 seq 5.
    holder.push?.(makeState({ epoch: "epoch-1", seq: 5, status: "ready" }));
    expect(store.getSnapshot()?.seq).toBe(5);

    // Delayed invoke response from epoch-1 seq 2 must be dropped.
    resolveOldRefresh(makeState({ epoch: "epoch-1", seq: 2, status: "downloading" }));
    await Promise.resolve();
    expect(store.getSnapshot()?.status).toBe("ready");
    expect(store.getSnapshot()?.seq).toBe(5);

    // Push from new main session epoch-2 retires epoch-1.
    holder.push?.(makeState({ epoch: "epoch-2", seq: 1, status: "up-to-date" }));
    expect(store.getSnapshot()?.epoch).toBe("epoch-2");
    expect(store.getSnapshot()?.status).toBe("up-to-date");

    // Delayed push from retired epoch-1 with higher seq must still be dropped!
    holder.push?.(makeState({ epoch: "epoch-1", seq: 99, status: "available" }));
    expect(store.getSnapshot()?.epoch).toBe("epoch-2");
    expect(store.getSnapshot()?.status).toBe("up-to-date");
    unsub();
  });

  it("t=0ms optimistic lock blocks double-clicks, unlocks on refusal or rejection, and surfaces rejection", async () => {
    let resolveInstall!: (r: UpdateActionResult) => void;
    const installSpy = vi.fn(
      () =>
        new Promise<UpdateActionResult>((resolve) => {
          resolveInstall = resolve;
        }),
    );
    const bridge: Partial<Goat2DesktopBridge> = {
      getUpdateState: async () => makeState({ seq: 3 }),
      onUpdateState: () => () => {},
      installUpdate: installSpy,
    };
    const store = createDesktopUpdatesStore(() => bridge as Goat2DesktopBridge);
    const unsub = store.subscribe(() => {});
    await store.refresh();

    // First click sets pendingAction synchronously at t=0ms.
    const first = store.installUpdate();
    expect(store.getStoreSnapshot().pendingAction?.kind).toBe("restart");
    expect(describeDesktopUpdateStatus(store.getSnapshot(), "en", true)).toMatchObject({
      busy: true,
      actionLabel: "Restarting…",
    });

    // Second click while pending is ignored.
    const second = await store.installUpdate();
    expect(second).toBeNull();
    expect(installSpy).toHaveBeenCalledTimes(1);

    // Explicit refusal clears lock so button never gets stuck.
    resolveInstall({ accepted: false, completed: false, state: makeState({ seq: 3 }) });
    await first;
    expect(store.getStoreSnapshot().pendingAction).toBeNull();

    // Rejection clears lock and records actionError instead of swallowing it.
    installSpy.mockRejectedValueOnce(new Error("IPC channel unavailable"));
    const failed = await store.installUpdate();
    expect(failed).toBeNull();
    expect(store.getStoreSnapshot().pendingAction).toBeNull();
    expect(store.getStoreSnapshot().actionError).toContain("IPC channel unavailable");
    unsub();
  });

  const confirming = async (restart: Partial<NonNullable<DesktopUpdateState["restart"]>>) => {
    const installSpy = vi.fn(async () => ({ accepted: true, completed: false, state: makeState({ seq: 2 }) }));
    const bridge: Partial<Goat2DesktopBridge> = {
      getUpdateState: async () =>
        makeState({
          status: "restarting_confirm_active",
          restart: { attemptId: "a1", startedAtMs: 1000, deadlineMs: 16000, activeWorkCount: 2, preStaged: true, ...restart },
        }),
      onUpdateState: () => () => {},
      installUpdate: installSpy,
    };
    const store = createDesktopUpdatesStore(() => bridge as Goat2DesktopBridge);
    await store.refresh();
    return { installSpy, mounted: mount(<RestartActiveWorkDialog store={store} />) };
  };
  const answerRow = (mode: string) => document.querySelector<HTMLButtonElement>('[data-restart-confirm="' + mode + '"]');

  it("RestartActiveWorkDialog says what each answer does to the host core, with safe initial focus on waiting", async () => {
    const { mounted } = await confirming({ uiOnlyAvailable: true });
    expect(answerRow("force")?.textContent).toBe("Stop work and update nowEnds the running work, then restarts the app and its host core on the new version.");
    expect(answerRow("when-work-finishes")?.textContent).toBe("Update when work finishesKeeps everything running, then restarts the app and its host core.");
    expect(answerRow("ui-only")?.textContent).toBe("Update only the appKeeps the work running. The host core stays on its current version until it restarts.");
    expect(answerRow("when-work-finishes")?.getAttribute("data-slot")).toBe("dialog-action");
    expect(document.querySelectorAll('[data-slot="dialog-action"]')).toHaveLength(1);
    mounted.unmount();
  });

  for (const mode of ["force", "when-work-finishes", "ui-only", "cancel"] as const) {
    it("RestartActiveWorkDialog sends " + mode, async () => {
      const { installSpy, mounted } = await confirming({ uiOnlyAvailable: true });
      const target = mode === "cancel" ? document.querySelector<HTMLButtonElement>("[data-restart-confirm-cancel]") : answerRow(mode);
      await act(async () => { target?.click(); });
      expect(installSpy).toHaveBeenCalledExactlyOnceWith({ mode });
      mounted.unmount();
    });
  }

  it("app only cannot be chosen without a compatible host, and says why", async () => {
    const { installSpy, mounted } = await confirming({ uiOnlyAvailable: false });
    expect(answerRow("ui-only")?.getAttribute("aria-disabled")).toBe("true");
    expect(answerRow("ui-only")?.textContent).toContain("The new app needs the new host core.");
    await act(async () => { answerRow("ui-only")?.click(); });
    expect(installSpy).not.toHaveBeenCalled();
    mounted.unmount();
  });

  it("the app-only answer holds the restart lock, and an unrelated push does not release a retry", async () => {
    let push: ((s: DesktopUpdateState) => void) | undefined;
    const failed = { errorContext: "install", message: "It did not install." } as const;
    const bridge: Partial<Goat2DesktopBridge> = {
      getUpdateState: async () => makeState({ seq: 3, ...failed }),
      onUpdateState: (listener) => { push = listener; return () => {}; },
      installUpdate: () => new Promise<UpdateActionResult>(() => {}),
    };
    const store = createDesktopUpdatesStore(() => bridge as Goat2DesktopBridge);
    const unsub = store.subscribe(() => {});
    await store.refresh();
    void store.installUpdate({ mode: "ui-only" });
    expect(store.getStoreSnapshot().pendingAction?.kind).toBe("restart");
    push?.(makeState({ seq: 4, ...failed, hostCore: { runningVersion: "v1", shippedVersion: "v2", replaceQueued: true, busyThreads: 1 } }));
    expect(store.getStoreSnapshot().pendingAction?.kind).toBe("restart");
    unsub();
  });

  it("RestartProgressOverlay transitions 0-500ms -> >5s elapsed -> >15s Escape Hatch bar", async () => {
    let fakeClock = 10_000;
    const forceQuitSpy = vi.fn(async () => ({ accepted: true, completed: true, state: makeState({ status: "relaunching" }) }));
    const openLogSpy = vi.fn(async () => true);
    let pushState: ((s: DesktopUpdateState) => void) | null = null;
    const bridge: Partial<Goat2DesktopBridge> = {
      getUpdateState: async () =>
        makeState({
          seq: 1,
          status: "restarting_stopping_work",
          restart: { attemptId: "a2", startedAtMs: 10_000, deadlineMs: 25_000, activeWorkCount: 0, stoppingStep: "pausing_runs", preStaged: true },
        }),
      onUpdateState: (listener) => {
        pushState = listener;
        return () => { pushState = null; };
      },
      forceQuitAndRelaunchUpdate: forceQuitSpy,
      openUpdateLog: openLogSpy,
    };
    const store = createDesktopUpdatesStore(() => bridge as Goat2DesktopBridge);
    await store.refresh();

    const mounted = mount(<RestartProgressOverlay store={store} nowMs={() => fakeClock} />);
    expect(document.querySelector("[data-restart-step-copy]")?.textContent).toContain("Stopping active tasks");
    expect(document.querySelector("[data-restart-elapsed]")).toBeNull();
    expect(document.querySelector("[data-restart-escape-hatch]")).toBeNull();

    // >5s reveals elapsed counter and cancel button.
    fakeClock = 16_500;
    act(() => {
      pushState?.(
        makeState({
          seq: 2,
          status: "restarting_stopping_work",
          restart: { attemptId: "a2", startedAtMs: 10_000, deadlineMs: 25_000, activeWorkCount: 0, stoppingStep: "flushing_threads", preStaged: true },
        }),
      );
    });
    mounted.rerender(<RestartProgressOverlay store={store} nowMs={() => fakeClock} />);
    expect(document.querySelector("[data-restart-elapsed]")?.textContent).toContain("6s");
    expect(document.querySelector("[data-restart-overlay-cancel]")).not.toBeNull();

    // >15s / stalled reveals Escape Hatch bar.
    fakeClock = 26_000;
    act(() => {
      pushState?.(
        makeState({
          seq: 3,
          status: "restarting_stopping_work",
          restart: { attemptId: "a2", startedAtMs: 10_000, deadlineMs: 25_000, activeWorkCount: 0, stoppingStep: "closing_helpers", preStaged: true, stalled: true },
        }),
      );
    });
    mounted.rerender(<RestartProgressOverlay store={store} nowMs={() => fakeClock} />);
    expect(document.querySelector("[data-restart-escape-hatch]")).not.toBeNull();
    act(() => {
      (document.querySelector("[data-restart-force-quit]") as HTMLButtonElement).click();
      (document.querySelector("[data-restart-open-log]") as HTMLButtonElement).click();
    });
    expect(forceQuitSpy).toHaveBeenCalledTimes(1);
    expect(openLogSpy).toHaveBeenCalledTimes(1);
    mounted.unmount();
  });

  it("RestartProgressOverlay offers Force quit during a swap only once the app marked it stalled", async () => {
    const swapping = (seq: number, stalled: boolean) =>
      makeState({
        seq,
        status: "restarting_swapping",
        restart: { attemptId: "a3", startedAtMs: 10_000, deadlineMs: 25_000, activeWorkCount: 0, stoppingStep: "swapping", preStaged: true, ...(stalled ? { stalled: true } : {}) },
      });
    let pushState: ((s: DesktopUpdateState) => void) | null = null;
    const bridge: Partial<Goat2DesktopBridge> = {
      getUpdateState: async () => swapping(1, false),
      onUpdateState: (listener) => {
        pushState = listener;
        return () => { pushState = null; };
      },
      forceQuitAndRelaunchUpdate: vi.fn(async () => ({ accepted: true, completed: true, state: makeState({ status: "relaunching" }) })),
      openUpdateLog: vi.fn(async () => true),
    };
    const store = createDesktopUpdatesStore(() => bridge as Goat2DesktopBridge);
    await store.refresh();
    const mounted = mount(<RestartProgressOverlay store={store} nowMs={() => 30_000} />);
    // 20 s into a swap an installer helper may own the relaunch (Windows): the app would refuse a force quit.
    expect(document.querySelector("[data-restart-escape-hatch]")).not.toBeNull();
    expect(document.querySelector("[data-restart-force-quit]")).toBeNull();
    expect(document.querySelector("[data-restart-open-log]")).not.toBeNull();
    expect(document.querySelector("[data-restart-escape-hatch]")?.textContent).toContain("The installer reopens GOAT when it finishes");
    expect(document.querySelector("[data-restart-escape-hatch]")?.textContent).not.toContain("force quit");
    act(() => { pushState?.(swapping(2, true)); });
    mounted.rerender(<RestartProgressOverlay store={store} nowMs={() => 30_000} />);
    expect(document.querySelector("[data-restart-force-quit]")).not.toBeNull();
    expect(document.querySelector("[data-restart-escape-hatch]")?.textContent).toContain("You can force quit and reopen");
    mounted.unmount();
  });

  it("ConfirmUpdateWorkspace emits one-time 'Updated to vX.Y.Z' toast with What's changed action", async () => {
    const notifyApplied = vi.fn();
    const onOpenAbout = vi.fn();
    (window as { goat2Desktop?: Partial<Goat2DesktopBridge> }).goat2Desktop = {
      confirmUpdateWorkspace: async () => ({
        confirmed: true,
        appliedUpdate: { fromVersion: "2.0.0", targetVersion: "2.1.0", releaseNotes: [] },
      }),
    };
    const mounted = mount(
      <ConfirmUpdateWorkspace onOpenAboutUpdates={onOpenAbout} notifyApplied={notifyApplied} />,
    );
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(notifyApplied).toHaveBeenCalledTimes(1);
    expect(notifyApplied).toHaveBeenCalledWith(
      { fromVersion: "2.0.0", targetVersion: "2.1.0", releaseNotes: [] },
      onOpenAbout,
    );
    mounted.unmount();
  });

  it("UpdateRecoveryBanner renders role=alert for unlinked bundle and enforces 500ms accidental-click guard", async () => {
    let fakeClock = 50_000;
    const forceQuitSpy = vi.fn(async () => ({ accepted: true, completed: true, state: makeState({ status: "relaunching" }) }));
    const bridge: Partial<Goat2DesktopBridge> = {
      getUpdateState: async () => makeState({ status: "unlinked_bundle_restart_required" }),
      onUpdateState: () => () => {},
      forceQuitAndRelaunchUpdate: forceQuitSpy,
    };
    const store = createDesktopUpdatesStore(() => bridge as Goat2DesktopBridge);
    await store.refresh();

    const mounted = mount(<UpdateRecoveryBanner store={store} nowMs={() => fakeClock} />);
    const banner = document.querySelector("[data-update-recovery-banner='unlinked']");
    expect(banner?.getAttribute("role")).toBe("alert");
    const btn = document.querySelector("[data-recovery-quit-reopen]") as HTMLButtonElement;

    // Click within 500ms of mount is guarded against accidental clicks.
    act(() => { btn.click(); });
    expect(forceQuitSpy).not.toHaveBeenCalled();

    // Click after 500ms fires cleanly.
    fakeClock += 600;
    act(() => { btn.click(); });
    expect(forceQuitSpy).toHaveBeenCalledTimes(1);
    mounted.unmount();
  });
});
