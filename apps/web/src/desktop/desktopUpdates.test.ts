import { afterEach, describe, expect, it, vi } from "vitest";
import type { DesktopUpdateState } from "../env.d.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { createDesktopUpdatesStore, describeDesktopUpdateStatus, describeLastInstallFailure } from "./desktopUpdates.ts";

afterEach(() => {
  setWebLocaleForTest(null);
});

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
  it("#4262: words the Windows installer's reason for each exit code, with the folder it names", () => {
    const failed = (installerExitCode: number, folder: string | null) =>
      describeLastInstallFailure(makeState({ lastInstallFailure: { version: "1.1.0", installerExitCode, folder } }), "en");
    expect(failed(6, "C:\\P\\GOAT 2.update-new")).toBe(
      "Update v1.1.0 did not install because a folder from an earlier update is in the way: C:\\P\\GOAT 2.update-new. Move it somewhere else, then install the update again.",
    );
    expect(failed(8, "D:\\Tools")).toContain("custom folder that an update cannot replace: D:\\Tools.");
    expect(failed(7, "C:\\P\\GOAT 2.update-old")).toContain("It now runs from C:\\P\\GOAT 2.update-old;");
    const inUse = "Update v1.1.0 did not install because a program was still using the GOAT folder, such as a terminal opened there. Close it, then install the update again.";
    expect(failed(4, null)).toBe(inUse);
    expect(failed(3, null)).toBe("Update v1.1.0 did not install (installer exit code 3). Your installed version was not changed.");
    expect(failed(6, null)).toContain("installer exit code 6");
    expect(describeLastInstallFailure(makeState(), "en")).toBeNull();
    const summary = describeDesktopUpdateStatus(
      makeState({ status: "up-to-date", lastInstallFailure: { version: "1.1.0", installerExitCode: 5, folder: null } }),
      "en",
    );
    expect(summary.failureNotice).toBe("Update v1.1.0 did not install (installer exit code 5). Your installed version was not changed.");
    expect(summary.actionKind).toBe("check");
    expect(describeDesktopUpdateStatus(makeState({ status: "up-to-date" }), "en").failureNotice).toBeUndefined();
    // Whatever the updater does now, the person can install that version by hand.
    expect(summary.manualDownload).toEqual({
      version: "1.1.0",
      url: "https://github.com/goat-si/goat2-releases/releases/tag/goat2-v1.1.0",
    });
  });

  it("words the update helper's own reason: the process that kept GOAT's folder busy, a missing file, or its error", () => {
    const helper = (helperExitCode: number, reason: string, extra: { blocker?: string; detail?: string } = {}) =>
      describeLastInstallFailure(
        makeState({ lastInstallFailure: { version: "1.1.0", installerExitCode: null, folder: null, helperExitCode, reason, ...extra } }),
        "en",
      );
    expect(helper(2, "blocked", { blocker: "goat2-host (pid 4242)" })).toBe(
      "Update v1.1.0 did not install because goat2-host (pid 4242) was still running from the GOAT folder. Quit it, or end it in Task Manager, then install the update again.",
    );
    expect(helper(2, "blocked")).toBe("Update v1.1.0 did not install because a program was still using the GOAT folder, such as a terminal opened there. Close it, then install the update again.");
    expect(helper(3, "setup-missing")).toBe("Update v1.1.0 did not install because its downloaded installer was missing. Download the update again, then install it.");
    expect(helper(6, "installed-missing")).toContain("could not find the installed app afterwards");
    expect(helper(9, "helper-error", { detail: "Access to the path is denied." })).toBe(
      "Update v1.1.0 did not install: Access to the path is denied.. Your installed version was not changed.",
    );
    expect(helper(9, "helper-error")).toBe("Update v1.1.0 did not install (update helper exit code 9). Your installed version was not changed.");
    expect(helper(4, "installer-timeout")).toContain("update helper exit code 4");
    expect(helper(13, "later-reason")).toContain("update helper exit code 13");
    // The helper exit code 6 is not the installer's leftover-folder exit code 6.
    expect(helper(6, "installed-missing")).not.toContain("folder from an earlier update");
    expect(describeLastInstallFailure(makeState({ status: "downloaded", downloadedVersion: "1.1.0", notAppliedVersion: "1.1.0" }), "ko")).toBe(
      "업데이트 v1.1.0가 설치되지 않아서 GOAT가 기존 버전으로 다시 시작했어요. 이 업데이트를 위해 저절로 다시 시작하지 않으니, 준비되면 업데이트를 다시 설치해 주세요.",
    );
  });

  it("says a version did not install, and that GOAT will not restart for it on its own, when no reason was recorded", () => {
    const summary = describeDesktopUpdateStatus(
      makeState({ status: "downloaded", availableVersion: "1.1.0", downloadedVersion: "1.1.0", downloadPercent: 100, notAppliedVersion: "1.1.0" }),
      "en",
    );
    expect(summary.failureNotice).toBe(
      "Update v1.1.0 did not install, so GOAT started the version you had. GOAT will not restart for this update on its own; install it again when you are ready.",
    );
    expect(summary.actionKind).toBe("install");
  });

  it("formats every updater lifecycle state accurately", () => {
    expect(describeDesktopUpdateStatus(null)).toMatchObject({
      actionLabel: null,
      actionKind: null,
      busy: false,
    });
    expect(describeDesktopUpdateStatus(makeState({ enabled: false, status: "disabled", channel: "dev" }))).toMatchObject({
      description: "Automatic updates are not available in this build.",
      actionLabel: null,
      busy: false,
    });
    expect(
      describeDesktopUpdateStatus(makeState({ enabled: false, status: "disabled", channel: "dev" })).description,
    ).not.toContain("Dev build");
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
      actionLabel: "Restart to update",
      actionKind: "install",
      busy: false,
    });
    expect(
      describeDesktopUpdateStatus(
        makeState({ status: "downloaded", downloadedVersion: "1.2.0", pendingRestartReason: "running-work" }),
      ),
    ).toEqual({
      description: "Update v1.2.0 is downloaded and will install once running work finishes.",
      actionLabel: "Restart to update",
      actionKind: "install",
      busy: false,
    });
    expect(
      describeDesktopUpdateStatus(
        makeState({ status: "downloaded", downloadedVersion: "1.2.0", installPolicy: "install-on-quit" }),
      ),
    ).toEqual({
      description: "Update v1.2.0 is downloaded and will install when you quit GOAT.",
      actionLabel: "Restart to update",
      actionKind: "install",
      busy: false,
    });
    expect(
      describeDesktopUpdateStatus(
        makeState({ status: "downloaded", downloadedVersion: "1.2.0", installPolicy: "paused", pendingRestartReason: "paused" }),
      ),
    ).toEqual({
      description: "Update v1.2.0 is downloaded. Automatic installation is paused.",
      actionLabel: "Restart to update",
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

  it("localizes update status descriptions and action labels in Korean", () => {
    setWebLocaleForTest("ko");
    expect(describeDesktopUpdateStatus(null)).toEqual({
      description: "이 빌드에서는 자동 업데이트를 사용할 수 없어요.",
      actionLabel: null,
      actionKind: null,
      busy: false,
    });
    expect(describeDesktopUpdateStatus(makeState({ status: "up-to-date" }))).toEqual({
      description: "GOAT가 최신 상태예요 (v1.0.0).",
      actionLabel: "업데이트 확인",
      actionKind: "check",
      busy: false,
    });
    expect(
      describeDesktopUpdateStatus(
        makeState({ status: "downloaded", downloadedVersion: "1.2.0", installPolicy: "install-on-quit" }),
      ),
    ).toEqual({
      description: "업데이트 v1.2.0 다운로드가 완료되었고 GOAT를 종료할 때 설치돼요.",
      actionLabel: "재시작하여 업데이트",
      actionKind: "install",
      busy: false,
    });
    expect(
      describeDesktopUpdateStatus(
        makeState({ status: "downloaded", downloadedVersion: "1.2.0", installPolicy: "paused" }),
      ),
    ).toEqual({
      description: "업데이트 v1.2.0 다운로드가 완료되었어요. 자동 설치가 일시 중지되어 있어요.",
      actionLabel: "재시작하여 업데이트",
      actionKind: "install",
      busy: false,
    });
  });
});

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

describe("describeDesktopUpdateStatus after a failed install or download (P1-04.3 item 4, GOAT 1 #3993)", () => {
  it("names a failed install, offers Retry install and the version's release page", () => {
    const summary = describeDesktopUpdateStatus(
      makeState({
        status: "downloaded",
        downloadedVersion: "1.3.0",
        availableVersion: "1.3.0",
        errorContext: "install",
        canRetry: true,
        message: "The installer was denied access.",
      }),
    );
    expect(summary).toEqual({
      description: "Could not install update v1.3.0. The installer was denied access.",
      actionLabel: "Retry install",
      actionKind: "install",
      busy: false,
      canOpenLog: true,
      manualDownload: {
        version: "1.3.0",
        url: "https://github.com/goat-si/goat2-releases/releases/tag/goat2-v1.3.0",
      },
    });
    setWebLocaleForTest("ko");
    expect(
      describeDesktopUpdateStatus(
        makeState({ status: "downloaded", downloadedVersion: "1.3.0", errorContext: "install", canRetry: true, message: "x" }),
      ).actionLabel,
    ).toBe("다시 설치");
  });

  it("links the release page after a failed download it retries", () => {
    expect(
      describeDesktopUpdateStatus(
        makeState({ status: "error", availableVersion: "1.3.0", errorContext: "download", canRetry: true, message: "Download stopped." }),
      ).manualDownload?.url,
    ).toBe("https://github.com/goat-si/goat2-releases/releases/tag/goat2-v1.3.0");
  });

  it("adds no release link to an ordinary downloaded update", () => {
    expect(
      describeDesktopUpdateStatus(makeState({ status: "downloaded", downloadedVersion: "1.3.0" })).manualDownload,
    ).toBeUndefined();
  });
});
