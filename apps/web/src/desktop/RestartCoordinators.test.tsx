// @vitest-environment jsdom
// discipline-allow: test-bloat-ratio exercises UpdateButton.tsx and updates/RestartCoordinators.tsx across directories
import { UpdateButton } from "../updates/UpdateButton.tsx";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import type { DesktopUpdateRestartPhase, DesktopUpdateState, Goat2DesktopBridge, UpdateActionResult } from "../env.d.ts";
import { ConfirmUpdateWorkspace, resetConfirmUpdateWorkspaceForTests } from "./ConfirmUpdateWorkspace.tsx";
import { createDesktopUpdatesStore, describeDesktopUpdateStatus } from "./desktopUpdates.ts";
import {
  DesktopRestartCoordinator,
  RestartActiveWorkDialog,
  RestartProgressOverlay,
  UpdateRecoveryBanner,
} from "../updates/RestartCoordinators.tsx";

beforeAll(() => DesktopRestartCoordinator.preload());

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
  vi.useRealTimers();
  vi.restoreAllMocks();
});

function mount(element: React.ReactElement) {
  container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  const rerender = (next: React.ReactElement) => {
    act(() => root.render(next));
  };
  rerender(element);
  function unmount() {
    act(() => root.unmount());
  }
  return { container, rerender, unmount };
}

function subscribedStore(getBridge: () => Partial<Goat2DesktopBridge>) {
  const store = createDesktopUpdatesStore(getBridge);
  const unsub = store.subscribe(() => {});
  return { store, unsub };
}

function forceQuitAction() {
  return vi.fn(async () => ({ accepted: true, completed: true, state: makeState({ status: "relaunching" }) }));
}

function progressState(seq: number, stoppingStep: NonNullable<DesktopUpdateRestartPhase["stoppingStep"]>, stalled = false) {
  const swapping = stoppingStep === "swapping";
  return makeState({
    seq,
    status: swapping ? "restarting_swapping" : "restarting_stopping_work",
    restart: {
      attemptId: swapping ? "a3" : "a2",
      startedAtMs: 10_000,
      deadlineMs: 25_000,
      activeWorkCount: 0,
      stoppingStep,
      preStaged: true,
      ...(stalled ? { stalled: true } : {}),
    },
  });
}

async function progressOverlay(initial: () => DesktopUpdateState, now: () => number) {
  const forceQuitSpy = forceQuitAction();
  const openLogSpy = vi.fn(async () => true);
  let pushState: ((s: DesktopUpdateState) => void) | null = null;
  const bridge: Partial<Goat2DesktopBridge> = {
    getUpdateState: async () => initial(),
    onUpdateState: (listener) => {
      pushState = listener;
      return () => { pushState = null; };
    },
    forceQuitAndRelaunchUpdate: forceQuitSpy,
    openUpdateLog: openLogSpy,
  };
  const store = createDesktopUpdatesStore(() => bridge);
  await store.refresh();
  const overlay = () => <RestartProgressOverlay store={store} nowMs={() => now()} />;
  const mounted = mount(overlay());
  function update(state: DesktopUpdateState) {
    act(() => pushState?.(state));
    mounted.rerender(overlay());
  }
  return { mounted, update, forceQuitSpy, openLogSpy };
}

describe("Slice U1 — Frontier Restart UX & Store Convergence", () => {
  it("restarts the guard when a new version appears and hides for paused or deferred updates", async () => {
    vi.useFakeTimers({ toFake: ["requestAnimationFrame", "cancelAnimationFrame"] });
    let now = 1000;
    let push: ((state: DesktopUpdateState) => void) | undefined;
    const install = vi.fn(async () => ({ accepted: true, completed: false, state: makeState() }));
    const { store, unsub } = subscribedStore(() => ({
      getUpdateState: async () => makeState(),
      onUpdateState(listener) {
        push = listener;
        return () => {};
      },
      installUpdate: install,
    }));
    await store.refresh();
    const view = mount(<UpdateButton store={store} nowMs={() => now} />);
    const open = () => act(() => view.container.querySelector<HTMLButtonElement>("[data-fleet-update-trigger]")!.click());
    open();
    now += 1000;
    act(() => push?.(makeState({ seq: 2, stagedVersion: "3", downloadedVersion: "3", availableVersion: "3" })));
    expect(document.querySelector("[data-update-ready-restart]")).toBeNull();
    open();
    document.querySelector<HTMLElement>("[data-update-ready-popover] h2")!.checkVisibility = () => true;
    act(() => { vi.advanceTimersToNextFrame(); vi.advanceTimersToNextFrame(); });
    now += 499;
    act(() => document.querySelector<HTMLButtonElement>("[data-update-ready-restart]")?.click());
    expect(install).not.toHaveBeenCalled();
    now++;
    act(() => document.querySelector<HTMLButtonElement>("[data-update-ready-restart]")?.click());
    expect(install).toHaveBeenCalledTimes(1);
    act(() => push?.(makeState({ seq: 3, installPolicy: "paused" })));
    expect(view.container.querySelector("[data-fleet-update-trigger]")).toBeNull();
    act(() => push?.(makeState({ seq: 4, pendingRestartReason: "running-work" })));
    expect(view.container.querySelector("[data-fleet-update-trigger]")).toBeNull();
    view.unmount();
    unsub();
  });
  it("keeps a failed install hidden after the recovery notice is dismissed", async () => {
    const state = makeState({ notAppliedVersion: "2.1.0" });
    const { store, unsub } = subscribedStore(() => ({
      getUpdateState: async () => state,
      onUpdateState: () => () => {},
    }));
    await store.refresh();
    const view = mount(<><UpdateRecoveryBanner store={store} /><UpdateButton store={store} /></>);
    act(() => view.container.querySelector<HTMLButtonElement>("[data-recovery-dismiss]")?.click());
    expect(view.container.querySelector("[data-fleet-update-trigger]")).toBeNull();
    view.unmount();
    unsub();
  });
  it("opens only on press, dismisses with Escape and guards restart for 500ms on every open", async () => {
    vi.useFakeTimers({ toFake: ["requestAnimationFrame", "cancelAnimationFrame"] });
    let now = 1000;
    const install = vi.fn(async () => ({ accepted: true, completed: false, state: makeState() }));
    const { store, unsub } = subscribedStore(() => ({
      getUpdateState: async () => makeState(),
      onUpdateState: () => () => {},
      installUpdate: install,
    }));
    await store.refresh();
    const view = mount(<UpdateButton store={store} nowMs={() => now} />);
    const trigger = view.container.querySelector<HTMLButtonElement>("[data-fleet-update-trigger]")!;
    await act(async () => trigger.focus());
    expect(document.querySelector("[data-update-ready-restart]")).toBeNull();
    await act(async () => trigger.click());
    expect(trigger.getAttribute("aria-expanded")).toBe("true");
    expect(trigger.closest("[inert]")).toBeNull();
    expect(document.querySelector('[role="alertdialog"]')).toBeNull();
    await act(async () => {
      document.activeElement?.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    expect(trigger.getAttribute("aria-expanded")).toBe("false");
    expect(document.activeElement).toBe(trigger);
    now += 1000;
    await act(async () => trigger.click());
    const button = document.querySelector<HTMLButtonElement>("[data-update-ready-restart]");
    expect(button).not.toBeNull();
    document.querySelector<HTMLElement>("[data-update-ready-popover] h2")!.checkVisibility = () => true;
    act(() => { vi.advanceTimersToNextFrame(); vi.advanceTimersToNextFrame(); });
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
    const { store, unsub } = subscribedStore(() => bridge);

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
    const { store, unsub } = subscribedStore(() => bridge);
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
    const store = createDesktopUpdatesStore(() => bridge);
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
      expect(installSpy).toHaveBeenCalledExactlyOnceWith({ mode, attemptId: "a1" });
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
    const { store, unsub } = subscribedStore(() => bridge);
    await store.refresh();
    void store.installUpdate({ mode: "ui-only" });
    expect(store.getStoreSnapshot().pendingAction?.kind).toBe("restart");
    push?.(makeState({ seq: 4, ...failed, hostCore: { runningVersion: "v1", shippedVersion: "v2", replaceQueued: true, busyThreads: 1 } }));
    expect(store.getStoreSnapshot().pendingAction?.kind).toBe("restart");
    unsub();
  });

  it("RestartProgressOverlay transitions 0-500ms -> >5s elapsed -> >15s Escape Hatch bar", async () => {
    let fakeClock = 10_000;
    const { mounted, update, forceQuitSpy, openLogSpy } = await progressOverlay(
      () => progressState(1, "pausing_runs"),
      () => fakeClock,
    );
    expect(document.querySelector("[data-restart-step-copy]")?.textContent).toContain("Stopping active tasks");
    expect(document.querySelector("[data-restart-elapsed]")).toBeNull();
    expect(document.querySelector("[data-restart-escape-hatch]")).toBeNull();

    // >5s reveals elapsed counter and cancel button.
    fakeClock = 16_500;
    update(progressState(2, "flushing_threads"));
    expect(document.querySelector("[data-restart-elapsed]")?.textContent).toContain("6s");
    expect(document.querySelector("[data-restart-overlay-cancel]")).not.toBeNull();

    // >15s / stalled reveals Escape Hatch bar.
    fakeClock = 26_000;
    update(progressState(3, "closing_helpers", true));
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
    const { mounted, update } = await progressOverlay(() => progressState(1, "swapping"), () => 30_000);
    // 20 s into a swap an installer helper may own the relaunch (Windows): the app would refuse a force quit.
    expect(document.querySelector("[data-restart-escape-hatch]")).not.toBeNull();
    expect(document.querySelector("[data-restart-force-quit]")).toBeNull();
    expect(document.querySelector("[data-restart-open-log]")).not.toBeNull();
    expect(document.querySelector("[data-restart-escape-hatch]")?.textContent).toContain("The installer reopens GOAT when it finishes");
    expect(document.querySelector("[data-restart-escape-hatch]")?.textContent).not.toContain("force quit");
    update(progressState(2, "swapping", true));
    expect(document.querySelector("[data-restart-force-quit]")).not.toBeNull();
    expect(document.querySelector("[data-restart-escape-hatch]")?.textContent).toContain("You can force quit and reopen");
    mounted.unmount();
  });

  it("opens changes once from the update dot after workspace confirmation", async () => {
    const onOpenAbout = vi.fn();
    (window as { goat2Desktop?: Partial<Goat2DesktopBridge> }).goat2Desktop = {
      confirmUpdateWorkspace: async () => ({
        confirmed: true,
        appliedUpdate: { fromVersion: "2.0.0", targetVersion: "2.1.0", releaseNotes: [] },
      }),
    };
    const mounted = mount(<><ConfirmUpdateWorkspace onOpenAboutUpdates={onOpenAbout} />
      <UpdateButton store={createDesktopUpdatesStore(() => ({}))} fleet={{ label: "Updates", count: 0, open: () => {}, prefetch: () => {} }} /></>);
    await act(async () => {});
    const button = mounted.container.querySelector("button")!;
    expect(button.getAttribute("aria-label")).toBe("What's changed");
    expect(button.querySelector("[data-update-applied]")).not.toBeNull();
    act(() => button.click());
    expect(onOpenAbout).toHaveBeenCalledTimes(1);
    expect(button.querySelector("[data-update-applied]")).toBeNull();
    mounted.unmount();
  });

  it("UpdateRecoveryBanner renders role=alert for unlinked bundle and enforces 500ms accidental-click guard", async () => {
    let fakeClock = 50_000;
    const forceQuitSpy = forceQuitAction();
    const bridge: Partial<Goat2DesktopBridge> = {
      getUpdateState: async () => makeState({ status: "unlinked_bundle_restart_required" }),
      onUpdateState: () => () => {},
      forceQuitAndRelaunchUpdate: forceQuitSpy,
    };
    const store = createDesktopUpdatesStore(() => bridge);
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
