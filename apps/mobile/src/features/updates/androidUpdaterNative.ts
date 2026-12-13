import Constants from "expo-constants";
import { Platform } from "react-native";

import { loadExpo } from "../../native/lazyNativeModules";

export interface AndroidUpdaterDeviceInfo {
  readonly supportedAbis: readonly string[];
  readonly packageName: string;
  readonly versionName: string;
  readonly versionCode: number;
  readonly canInstallPackages: boolean;
}

export interface AndroidDownloadProgressEvent {
  readonly downloadedBytes: number;
  readonly totalBytes: number;
  readonly progress: number;
  readonly phase: "downloading" | "verifying";
}

export interface AndroidVerifiedApkResult {
  readonly fileName: string;
  readonly sha256: string;
  readonly sizeBytes: number;
}

export interface AndroidInstallApkResult {
  readonly status: "launched" | "permission_required";
}

export interface AndroidUpdaterSubscription {
  readonly remove: () => void;
}

export interface GoatAndroidUpdaterNative {
  readonly getDeviceInfo: () => AndroidUpdaterDeviceInfo | null;
  readonly canRequestPackageInstalls: () => boolean;
  readonly cancelDownload: () => void;
  readonly openUnknownSourcesSettings: () => Promise<boolean>;
  readonly downloadAndVerifyApk: (
    apkUrl: string,
    sha256Url: string,
    fileName: string,
  ) => Promise<AndroidVerifiedApkResult>;
  readonly installVerifiedApk: (
    fileName: string,
    expectedSha256: string,
  ) => Promise<AndroidInstallApkResult>;
  readonly clearCachedUpdates: () => Promise<void>;
  readonly addListener?: (
    eventName: "onDownloadProgress",
    listener: (event: AndroidDownloadProgressEvent) => void,
  ) => AndroidUpdaterSubscription;
}

const NATIVE_MODULE_NAME = "GoatAndroidUpdater";

let cachedModulePromise: Promise<GoatAndroidUpdaterNative | null> | null = null;

/**
 * True only on Android builds explicitly compiled with GOAT_ANDROID_SELF_UPDATE=1.
 * Always false on iOS and on Google Play AAB builds where the native module is excluded.
 */
export function isAndroidSelfUpdateBuildEnabled(): boolean {
  if (Platform?.OS !== "android") return false;
  const extra = Constants.expoConfig?.extra as Record<string, unknown> | undefined;
  return extra?.androidSelfUpdateEnabled === true;
}

/** Lazily loads the optional GoatAndroidUpdater native module (returns null on Play AAB / iOS / tests). */
export async function loadAndroidUpdaterNative(): Promise<GoatAndroidUpdaterNative | null> {
  if (!isAndroidSelfUpdateBuildEnabled()) return null;
  if (cachedModulePromise === null) {
    cachedModulePromise = loadExpo()
      .then((expo) => expo.requireOptionalNativeModule<GoatAndroidUpdaterNative>(NATIVE_MODULE_NAME))
      .catch(() => null);
  }
  return cachedModulePromise;
}

export function resetAndroidUpdaterNativeCacheForTests(): void {
  cachedModulePromise = null;
}
