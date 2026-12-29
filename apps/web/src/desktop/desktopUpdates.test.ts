import { describe, expect, it, vi } from "vitest";
import type { DesktopUpdateState } from "../env.d.ts";
import { createDesktopUpdatesStore } from "./desktopUpdates.ts";

function makeState(overrides: Partial<DesktopUpdateState> = {}): DesktopUpdateState {
  return {
    installPolicy: "restart-when-idle",
    pendingUpdate: null,
    recoveryStatus: null,
    hostArch: "arm64",
    appArch: "arm64",
    runningUnderArm64Translation: false,
    enabled: true,
    status: "idle",
    channel: "latest",
    currentVersion: "1.0.0",
    availableVersion: null,
    downloadedVersion: null,
    releaseNotes: [],
    omittedReleaseCount: 0,
    downloadPercent: null,
    checkedAt: null,
    message: null,
    errorContext: null,
    canRetry: false,
    pendingRestartReason: null,
    ...overrides,
  };
}

describe("createDesktopUpdatesStore", () => {
  it("shows checking immediately and clears it when the response has an unchanged sequence", async () => {
    const initial = makeState({ epoch: "one", seq: 1, status: "idle" });
    let finish!: (value: { checked: boolean; state: DesktopUpdateState }) => void;
    const bridge = {
      getUpdateState: vi.fn().mockResolvedValue(initial),
      checkForUpdate: vi.fn(() => new Promise<{ checked: boolean; state: DesktopUpdateState }>((resolve) => { finish = resolve; })),
    };
    const store = createDesktopUpdatesStore(() => bridge);
    await store.refresh();
    const request = store.checkForUpdate();
    expect(store.getStoreSnapshot().checking).toBe(true);
    finish({ checked: false, state: initial });
    await request;
    expect(store.getStoreSnapshot().checking).toBe(false);
    expect(store.getSnapshot()?.status).toBe("idle");
  });

  it("loads initial state, tracks live broadcasts across transitions, runs actions, and unsubscribes cleanly", async () => {
    const listeners: Array<(state: DesktopUpdateState) => void> = [];
    const emitUpdate = (state: DesktopUpdateState) => {
      for (const listener of listeners) listener(state);
    };
    const unsubscribeMock = vi.fn();
    const initial = makeState({ status: "idle" });
    const availableState = makeState({ status: "available", availableVersion: "1.2.0" });
    const downloadedState = makeState({
      status: "downloaded",
      availableVersion: "1.2.0",
      downloadedVersion: "1.2.0",
      downloadPercent: 100,
    });

    const bridge = {
      getUpdateState: vi.fn().mockResolvedValue(initial),
      checkForUpdate: vi.fn().mockResolvedValue({ checked: true, state: availableState }),
      downloadUpdate: vi.fn().mockResolvedValue({ accepted: true, completed: true, state: downloadedState }),
      installUpdate: vi.fn().mockResolvedValue({ accepted: true, completed: true, state: downloadedState }),
      setUpdateChannel: vi.fn().mockResolvedValue(makeState({ channel: "nightly" })),
      setInstallPolicy: vi.fn().mockResolvedValue(makeState({ channel: "nightly", installPolicy: "paused" })),
      onUpdateState: vi.fn((listener: (state: DesktopUpdateState) => void) => {
        listeners.push(listener);
        return unsubscribeMock;
      }),
    };

    const store = createDesktopUpdatesStore(() => bridge);
    const seen: Array<string | null> = [];
    const stop = store.subscribe(() => {
      seen.push(store.getSnapshot()?.status ?? null);
    });

    await Promise.resolve();
    expect(bridge.getUpdateState).toHaveBeenCalledTimes(1);
    expect(store.getSnapshot()?.status).toBe("idle");

    emitUpdate(makeState({ status: "checking" }));
    expect(store.getSnapshot()?.status).toBe("checking");

    await store.checkForUpdate();
    expect(store.getSnapshot()?.status).toBe("available");

    emitUpdate(makeState({ status: "downloading", availableVersion: "1.2.0", downloadPercent: 50 }));
    expect(store.getSnapshot()?.downloadPercent).toBe(50);

    await store.downloadUpdate();
    expect(store.getSnapshot()?.status).toBe("downloaded");

    await store.installUpdate();
    expect(bridge.installUpdate).toHaveBeenCalledTimes(1);

    await store.setUpdateChannel("nightly");
    expect(store.getSnapshot()?.channel).toBe("nightly");

    await store.setInstallPolicy("paused");
    expect(bridge.setInstallPolicy).toHaveBeenCalledWith("paused");
    expect(store.getSnapshot()?.installPolicy).toBe("paused");

    // installUpdate() emits once synchronously at t=0ms for the optimistic pendingAction lock.
    expect(seen).toEqual(["idle", "checking", "checking", "available", "available", "downloading", "downloaded", "downloaded", "idle", "idle"]);

    stop();
    expect(unsubscribeMock).toHaveBeenCalledOnce();
  });

  it("handles missing desktop bridge without throwing", async () => {
    const store = createDesktopUpdatesStore(() => null);
    const stop = store.subscribe(() => undefined);
    expect(store.getSnapshot()).toBeNull();
    expect(await store.checkForUpdate()).toBeNull();
    expect(await store.downloadUpdate()).toBeNull();
    expect(await store.installUpdate()).toBeNull();
    expect(await store.setUpdateChannel("nightly")).toBeNull();
    expect(await store.setInstallPolicy("install-on-quit")).toBeNull();
    stop();
  });
});
