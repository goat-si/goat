import { describe, expect, it, vi } from "vitest";
import type { DesktopUpdateState } from "../env.d.ts";
import { createDesktopUpdatesStore, describeDesktopUpdateStatus } from "./desktopUpdates.ts";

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

describe("describeDesktopUpdateStatus", () => {
  it("formats every updater lifecycle state accurately", () => {
    expect(describeDesktopUpdateStatus(null)).toMatchObject({
      actionLabel: null,
      actionKind: null,
      busy: false,
    });
    expect(describeDesktopUpdateStatus(makeState({ enabled: false, status: "disabled", channel: "dev" }))).toMatchObject({
      description: "Automatic updates are not available in this build. Install a newer Dev build to update.",
      actionLabel: null,
      busy: false,
    });
    expect(describeDesktopUpdateStatus(makeState({ status: "checking" }))).toEqual({
      description: "Checking for updates…",
      actionLabel: "Checking…",
      actionKind: null,
      busy: true,
    });
    expect(describeDesktopUpdateStatus(makeState({ status: "up-to-date" }))).toEqual({
      description: "GOAT is up to date (v1.0.0).",
      actionLabel: "Check for updates",
      actionKind: "check",
      busy: false,
    });
    expect(describeDesktopUpdateStatus(makeState({ status: "available", availableVersion: "1.2.0" }))).toEqual({
      description: "Update v1.2.0 is available.",
      actionLabel: "Download update",
      actionKind: "download",
      busy: false,
    });
    expect(
      describeDesktopUpdateStatus(makeState({ status: "downloading", availableVersion: "1.2.0", downloadPercent: 64.4 })),
    ).toEqual({
      description: "Downloading update v1.2.0 (64%)…",
      actionLabel: "Downloading…",
      actionKind: null,
      busy: true,
    });
    expect(
      describeDesktopUpdateStatus(makeState({ status: "downloaded", downloadedVersion: "1.2.0" })),
    ).toEqual({
      description: "Update v1.2.0 is ready to install.",
      actionLabel: "Install & restart",
      actionKind: "install",
      busy: false,
    });
    expect(
      describeDesktopUpdateStatus(
        makeState({ status: "downloaded", downloadedVersion: "1.2.0", pendingRestartReason: "running-work" }),
      ),
    ).toEqual({
      description: "Update v1.2.0 is downloaded and will install once running work finishes.",
      actionLabel: "Install & restart",
      actionKind: "install",
      busy: false,
    });
    expect(
      describeDesktopUpdateStatus(
        makeState({ status: "error", message: "Offline", errorContext: "check", canRetry: true }),
      ),
    ).toEqual({
      description: "Offline",
      actionLabel: "Retry",
      actionKind: "check",
      busy: false,
    });
  });
});

describe("createDesktopUpdatesStore", () => {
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

    expect(seen).toEqual(["idle", "checking", "available", "downloading", "downloaded", "idle"]);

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
    stop();
  });
});
