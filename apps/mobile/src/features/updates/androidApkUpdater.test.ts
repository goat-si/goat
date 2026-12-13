import { describe, expect, it, vi } from "vite-plus/test";

vi.mock("react-native", () => ({
  AppState: {
    currentState: "active",
    addEventListener: vi.fn(() => ({ remove: vi.fn() })),
  },
  Platform: { OS: "android" },
}));

vi.mock("expo-constants", () => ({
  default: { expoConfig: { extra: { androidSelfUpdateEnabled: false } } },
}));

import { createAndroidApkUpdaterController } from "./androidApkUpdater";
import type { AndroidReleaseCandidate, AndroidReleaseChecker } from "./androidReleaseChecker";
import type {
  AndroidDownloadProgressEvent,
  GoatAndroidUpdaterNative,
} from "./androidUpdaterNative";

const SAMPLE_RELEASE: AndroidReleaseCandidate = {
  tagName: "goat2-android-v0.1.0-beta.20261213.4",
  versionName: "0.1.0-beta.20261213.4",
  versionCode: 29952683,
  packageName: "si.goat.goat2.mobile",
  displayName: "GOAT 2 Android Beta 0.1.0-beta.20261213.4",
  publishedAt: "2026-12-13T11:56:11Z",
  releaseUrl: "https://github.com/goat-si/goat2-releases/releases/tag/goat2-android-v0.1.0-beta.20261213.4",
  asset: {
    abi: "arm64-v8a",
    apkFileName: "goat2-android-beta-20261213.4-arm64-v8a.apk",
    apkDownloadUrl:
      "https://github.com/goat-si/goat2-releases/releases/download/goat2-android-v0.1.0-beta.20261213.4/goat2-android-beta-20261213.4-arm64-v8a.apk",
    apkSizeBytes: 117_767_120,
    sha256FileName: "goat2-android-beta-20261213.4-arm64-v8a.apk.sha256",
    sha256DownloadUrl:
      "https://github.com/goat-si/goat2-releases/releases/download/goat2-android-v0.1.0-beta.20261213.4/goat2-android-beta-20261213.4-arm64-v8a.apk.sha256",
  },
};

const VALID_DIGEST = "764d72d234cbd2542a9920d3a8f61cc022dfac4151f46b723bd711ca5ce8186c";

function makeNativeMock(overrides: Partial<GoatAndroidUpdaterNative> = {}): {
  readonly native: GoatAndroidUpdaterNative;
  readonly emitProgress: (event: AndroidDownloadProgressEvent) => void;
} {
  let listener: ((event: AndroidDownloadProgressEvent) => void) | null = null;
  const native: GoatAndroidUpdaterNative = {
    getDeviceInfo: vi.fn(() => ({
      supportedAbis: ["arm64-v8a", "armeabi-v7a"],
      packageName: "si.goat.goat2.mobile",
      versionName: "0.1.0-beta.20261213.3",
      versionCode: 29952682,
      canInstallPackages: true,
    })),
    canRequestPackageInstalls: vi.fn(() => true),
    cancelDownload: vi.fn(),
    openUnknownSourcesSettings: vi.fn(async () => true),
    downloadAndVerifyApk: vi.fn(async () => ({
      fileName: SAMPLE_RELEASE.asset.apkFileName,
      sha256: VALID_DIGEST,
      sizeBytes: SAMPLE_RELEASE.asset.apkSizeBytes,
    })),
    installVerifiedApk: vi.fn(async () => ({ status: "launched" as const })),
    clearCachedUpdates: vi.fn(async () => {}),
    addListener: vi.fn((_, cb) => {
      listener = cb;
      return {
        remove: () => {
          listener = null;
        },
      };
    }),
    ...overrides,
  };
  return {
    native,
    emitProgress: (event) => listener?.(event),
  };
}

function makeCheckerMock(
  checkImpl: AndroidReleaseChecker["check"] = async () => ({
    status: "available",
    release: SAMPLE_RELEASE,
    fromCache: false,
  }),
): AndroidReleaseChecker {
  return {
    check: vi.fn(checkImpl),
    resetCache: vi.fn(),
  };
}

describe("createAndroidApkUpdaterController", () => {
  it("stays completely unavailable and makes zero network requests on Play AAB / disabled builds", async () => {
    const checker = makeCheckerMock();
    const controller = createAndroidApkUpdaterController({
      isBuildEnabled: () => false,
      loadNative: async () => null,
      releaseChecker: checker,
    });

    expect(controller.getSnapshot().status).toBe("unavailable");
    await controller.checkForUpdate({ manual: true });
    expect(controller.getSnapshot().status).toBe("unavailable");
    expect(checker.check).not.toHaveBeenCalled();
  });

  it("checks, downloads with progress, verifies SHA-256, and launches Android installer in 1 click", async () => {
    const downloadDeferred = Promise.withResolvers<{
      readonly fileName: string;
      readonly sha256: string;
      readonly sizeBytes: number;
    }>();
    const { native, emitProgress } = makeNativeMock({
      downloadAndVerifyApk: vi.fn(() => downloadDeferred.promise),
    });
    const controller = createAndroidApkUpdaterController({
      isBuildEnabled: () => true,
      loadNative: async () => native,
      releaseChecker: makeCheckerMock(),
    });

    await controller.checkForUpdate({ manual: true });
    expect(controller.getSnapshot().status).toBe("available");
    expect(controller.getSnapshot().availableRelease?.tagName).toBe(SAMPLE_RELEASE.tagName);

    const runDownload = controller.downloadAndInstall();
    await vi.waitFor(() => expect(controller.getSnapshot().status).toBe("downloading"));

    emitProgress({ downloadedBytes: 50_000_000, totalBytes: 100_000_000, progress: 0.5, phase: "downloading" });
    expect(controller.getSnapshot().downloadProgress).toBe(0.5);

    emitProgress({ downloadedBytes: 100_000_000, totalBytes: 100_000_000, progress: 1, phase: "verifying" });
    expect(controller.getSnapshot().status).toBe("verifying");

    downloadDeferred.resolve({
      fileName: SAMPLE_RELEASE.asset.apkFileName,
      sha256: VALID_DIGEST,
      sizeBytes: SAMPLE_RELEASE.asset.apkSizeBytes,
    });
    await runDownload;

    expect(native.installVerifiedApk).toHaveBeenCalledWith(
      SAMPLE_RELEASE.asset.apkFileName,
      VALID_DIGEST,
    );
    expect(controller.getSnapshot().status).toBe("ready-to-install");
  });

  it("guides user through Unknown Sources permission and resumes cleanly when returning to foreground", async () => {
    let permissionGranted = false;
    const appStateListeners: Array<(state: string) => void> = [];
    const { native } = makeNativeMock({
      canRequestPackageInstalls: vi.fn(() => permissionGranted),
      installVerifiedApk: vi.fn(async () => ({
        status: permissionGranted ? ("launched" as const) : ("permission_required" as const),
      })),
    });

    const controller = createAndroidApkUpdaterController({
      isBuildEnabled: () => true,
      loadNative: async () => native,
      releaseChecker: makeCheckerMock(),
      subscribeAppState: (listener) => {
        appStateListeners.push(listener);
        return { remove: vi.fn() };
      },
    });

    await controller.checkForUpdate({ manual: true });
    await controller.downloadAndInstall();
    expect(controller.getSnapshot().status).toBe("permission-required");

    await controller.openInstallPermissionSettings();
    expect(native.openUnknownSourcesSettings).toHaveBeenCalledOnce();

    permissionGranted = true;
    for (const listener of appStateListeners) listener("active");
    expect(controller.getSnapshot().status).toBe("ready-to-install");

    await controller.installVerifiedDownload();
    expect(native.installVerifiedApk).toHaveBeenCalledTimes(2);
  });

  it("fails closed on SHA-256 mismatch and allows clean retry recovery (UX-STATE-01)", async () => {
    const shaError = Object.assign(new Error("SHA-256 mismatch"), { code: "SHA256_MISMATCH" });
    const downloadSpy = vi
      .fn<GoatAndroidUpdaterNative["downloadAndVerifyApk"]>()
      .mockRejectedValueOnce(shaError)
      .mockResolvedValueOnce({
        fileName: SAMPLE_RELEASE.asset.apkFileName,
        sha256: VALID_DIGEST,
        sizeBytes: SAMPLE_RELEASE.asset.apkSizeBytes,
      });

    const { native } = makeNativeMock({ downloadAndVerifyApk: downloadSpy });
    const controller = createAndroidApkUpdaterController({
      isBuildEnabled: () => true,
      loadNative: async () => native,
      releaseChecker: makeCheckerMock(),
    });

    await controller.checkForUpdate({ manual: true });
    await controller.downloadAndInstall();

    expect(controller.getSnapshot().status).toBe("error");
    expect(controller.getSnapshot().error?.code).toBe("sha256-mismatch");
    expect(controller.getSnapshot().verifiedApk).toBeNull();
    expect(native.installVerifiedApk).not.toHaveBeenCalled();

    await controller.retry();
    expect(downloadSpy).toHaveBeenCalledTimes(2);
    expect(native.installVerifiedApk).toHaveBeenCalledOnce();
    expect(controller.getSnapshot().status).toBe("ready-to-install");
  });

  it("returns cleanly to available state when download is cancelled and supports banner dismissal", async () => {
    const cancelError = Object.assign(new Error("Cancelled"), { code: "CANCELLED" });
    const { native } = makeNativeMock({
      downloadAndVerifyApk: vi.fn(async () => {
        throw cancelError;
      }),
    });
    const controller = createAndroidApkUpdaterController({
      isBuildEnabled: () => true,
      loadNative: async () => native,
      releaseChecker: makeCheckerMock(),
    });

    await controller.checkForUpdate({ manual: true });
    await controller.downloadAndInstall();
    expect(controller.getSnapshot().status).toBe("available");
    expect(controller.getSnapshot().error).toBeNull();

    controller.dismissBanner();
    expect(controller.getSnapshot().dismissedTag).toBe(SAMPLE_RELEASE.tagName);
  });
});
