import type { ExpoConfig } from "expo/config";

import { BRAND_CHANNEL_ICON_BACKGROUND } from "../../packages/goat2-client/src/shared/brandChannels.ts";

import { BRAND_ASSET_PATHS } from "../../scripts/lib/brand-assets.ts";
import { loadRepoEnv } from "../../scripts/lib/public-config.ts";
// Relative paths like the scripts/lib imports above: the config loader runs this file under
// require(), which @goat2/client's import-only export condition would not resolve.
import {
  DEFAULT_IOS_TEAM_ID,
  MOBILE_APP_IDENTITY,
} from "../../packages/goat2-client/src/shared/mobileAppIdentity.ts";

type AppVariant = "development" | "preview" | "production";

// Capture explicit process env before loadRepoEnv() merges .env / .env.local AND reject values
// injected from apps/mobile/.env* by @expo/env (tracked in __EXPO_ENV_LOADED) so local dotfiles
// cannot accidentally enable sideload APK self-updates (REQUEST_INSTALL_PACKAGES) on Play AAB builds.
function isEnvLoadedFromExpoDotenv(key: string): boolean {
  const raw = process.env.__EXPO_ENV_LOADED;
  if (!raw) return false;
  try {
    const parsed: unknown = JSON.parse(raw);
    return Array.isArray(parsed) && parsed.includes(key);
  } catch {
    return false;
  }
}

const explicitAndroidSelfUpdateEnv = isEnvLoadedFromExpoDotenv("GOAT_ANDROID_SELF_UPDATE")
  ? undefined
  : process.env.GOAT_ANDROID_SELF_UPDATE;
const isEasProductionBuild =
  process.env.EAS_BUILD === "true" && process.env.EAS_BUILD_PROFILE === "production";
const isAndroidSelfUpdateEnabled =
  explicitAndroidSelfUpdateEnv === "1" && !isEasProductionBuild;

const repoEnv = loadRepoEnv();
Object.assign(process.env, repoEnv);

const APP_VARIANT = resolveAppVariant(repoEnv.APP_VARIANT);
// The Go-blocked diagnostic (apps/mobile/src/native/penGoGuard.ts) breaks every service still on Go: never a production
// build.
if (process.env.EXPO_PUBLIC_GOAT_PEN_GO_BLOCKED === "1" && APP_VARIANT === "production") {
  throw new Error("EXPO_PUBLIC_GOAT_PEN_GO_BLOCKED=1 is a diagnostic build: use APP_VARIANT=development or preview.");
}
const isIosPersonalTeamBuild = repoEnv.GOAT_IOS_PERSONAL_TEAM === "1";
const isIosWatchCompanionEnabled =
  repoEnv.GOAT_IOS_WATCH_COMPANION === "1" && !isIosPersonalTeamBuild;
const runtimeVersionPolicy =
  process.env.MOBILE_VERSION_POLICY ??
  (APP_VARIANT === "development" ? "appVersion" : "fingerprint");

const personalTeamBundleIdentifier = repoEnv.GOAT_IOS_PERSONAL_TEAM_BUNDLE_ID?.trim();
const IOS_BUNDLE_IDENTIFIER_PATTERN = /^[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)+$/;

const fromRepoRoot = (relativePath: string) => `../../${relativePath}`;
// QR pairing (expo-camera) and composer Take Photo (GoatCameraCapture on iOS, expo-image-picker on
// Android) share the iOS camera prompt.
const CAMERA_PERMISSION =
  "Allow GOAT 2 to use your camera to take photos for your messages and scan pairing QR codes.";
// Android layers are rendered by scripts/export-android-icons.ts from the GOAT 2 head the iOS and desktop tiles draw
// (assets/goat2/README.md): the head sits inside the adaptive 66 dp safe circle and the Android 12+ splash's 192 dp
// circle; the channel colour is the full-bleed background, the launch splash background and the eyes' colour.
const androidAdaptiveForeground = "./assets/android-icon-foreground.png";

if (
  isIosPersonalTeamBuild &&
  (!personalTeamBundleIdentifier ||
    !IOS_BUNDLE_IDENTIFIER_PATTERN.test(personalTeamBundleIdentifier))
) {
  throw new Error(
    "GOAT_IOS_PERSONAL_TEAM_BUNDLE_ID must be a reverse-DNS identifier such as com.example.goat when GOAT_IOS_PERSONAL_TEAM=1.",
  );
}

const iosTeamId = repoEnv.GOAT_IOS_TEAM_ID?.trim() || DEFAULT_IOS_TEAM_ID;
// OTA updates and EAS builds need an EAS project the GOAT account owns. Without one the binary
// ships with updates off rather than pointing at another account's project.
const easProjectId = repoEnv.GOAT_MOBILE_EAS_PROJECT_ID?.trim() || null;
const easOwner = repoEnv.GOAT_MOBILE_EAS_OWNER?.trim() || null;
const updatesEnabled = easProjectId !== null && repoEnv.GOAT_MOBILE_UPDATES_ENABLED !== "0";
const buildNumber = parseBuildNumber(repoEnv.GOAT_MOBILE_BUILD_NUMBER);

function parseBuildNumber(value: string | undefined): string | null {
  const trimmed = value?.trim();
  if (!trimmed) return null;
  if (!/^[1-9][0-9]*$/.test(trimmed)) {
    throw new Error("GOAT_MOBILE_BUILD_NUMBER must be a positive integer.");
  }
  return trimmed;
}

const DEVELOPMENT_ASSETS = {
  appIcon: fromRepoRoot(BRAND_ASSET_PATHS.goat2IosIconPng),
  iosIcon: fromRepoRoot(BRAND_ASSET_PATHS.goat2IosIconPng),
  splashIcon: fromRepoRoot(BRAND_ASSET_PATHS.goat2IosIconPng),
  androidAdaptiveForeground,
  androidAdaptiveBackgroundColor: BRAND_CHANNEL_ICON_BACKGROUND.dev,
  androidAdaptiveBackgroundImage: "./assets/android-icon-background-dev.png",
  androidSplashIcon: "./assets/android-splash-icon-dev.png",
  androidMonochromeIcon: "./assets/android-icon-mark.png",
  androidNotificationIcon: "./assets/android-notification-icon.png",
  androidNotificationColor: "#00639B",
} as const;

const PREVIEW_ASSETS = {
  appIcon: fromRepoRoot(BRAND_ASSET_PATHS.goat2IosIconPng),
  iosIcon: fromRepoRoot(BRAND_ASSET_PATHS.goat2IosIconPng),
  splashIcon: fromRepoRoot(BRAND_ASSET_PATHS.goat2IosIconPng),
  androidAdaptiveForeground,
  androidAdaptiveBackgroundColor: BRAND_CHANNEL_ICON_BACKGROUND.nightly,
  androidAdaptiveBackgroundImage: "./assets/android-icon-background-nightly.png",
  androidSplashIcon: "./assets/android-splash-icon-nightly.png",
  androidMonochromeIcon: "./assets/android-icon-mark.png",
  androidNotificationIcon: "./assets/android-notification-icon.png",
  androidNotificationColor: "#7565C7",
} as const;

const RELEASE_ASSETS = {
  appIcon: fromRepoRoot(BRAND_ASSET_PATHS.goat2IosIconPng),
  iosIcon: fromRepoRoot(BRAND_ASSET_PATHS.goat2IosIconPng),
  splashIcon: fromRepoRoot(BRAND_ASSET_PATHS.goat2IosIconPng),
  androidAdaptiveForeground,
  androidAdaptiveBackgroundColor: BRAND_CHANNEL_ICON_BACKGROUND.stable,
  androidAdaptiveBackgroundImage: undefined,
  androidSplashIcon: "./assets/android-splash-icon-prod.png",
  androidMonochromeIcon: "./assets/android-icon-mark.png",
  androidNotificationIcon: "./assets/android-notification-icon.png",
  androidNotificationColor: "#FFFFFF",
} as const;

const VARIANT_CONFIG = {
  development: {
    ...MOBILE_APP_IDENTITY.development,
    assets: DEVELOPMENT_ASSETS,
  },
  preview: {
    ...MOBILE_APP_IDENTITY.preview,
    assets: PREVIEW_ASSETS,
  },
  production: {
    ...MOBILE_APP_IDENTITY.production,
    assets: RELEASE_ASSETS,
  },
} as const;

function resolveAppVariant(value: string | undefined): AppVariant {
  switch (value) {
    case "development":
    case "preview":
    case "production":
      return value;
    case undefined:
      return "production";
    default:
      throw new Error("APP_VARIANT must be development, preview, or production.");
  }
}

const variant = VARIANT_CONFIG[APP_VARIANT];
const iosBundleIdentifier = isIosPersonalTeamBuild
  ? personalTeamBundleIdentifier!
  : variant.iosBundleIdentifier;

const widgetsPlugin: NonNullable<ExpoConfig["plugins"]>[number] = [
  "expo-widgets",
  {
    bundleIdentifier: `${iosBundleIdentifier}.widgets`,
    groupIdentifier: `group.${iosBundleIdentifier}`,
    enablePushNotifications: true,
    // Frequent updates need the iOS entitlement to avoid early throttling.
    frequentUpdates: true,
    enableAndroid: true,
    widgets: [
      {
        name: "SubscriptionUsage",
        displayName: "Subscription usage",
        description: "Subscription quotas from your connected GOAT 2 environments.",
        ios: {
          configuration: {
            title: "Subscription usage",
            description:
              "Both shows Session and Weekly when available. The Lock Screen shows the tightest selected limit.",
            parameters: {
              codexPeriod: {
                title: "Codex limits",
                type: "enum",
                default: "auto",
                values: [
                  { name: "Both", value: "auto" },
                  { name: "Session", value: "session" },
                  { name: "Weekly", value: "weekly" },
                ],
              },
              claudePeriod: {
                title: "Claude limits",
                type: "enum",
                default: "auto",
                values: [
                  { name: "Both", value: "auto" },
                  { name: "Session", value: "session" },
                  { name: "Weekly", value: "weekly" },
                ],
              },
            },
          },
          supportedFamilies: [
            "systemSmall",
            "systemMedium",
            "systemLarge",
            "systemExtraLarge",
            "accessoryRectangular",
          ],
        },
        android: {
          minWidth: 250,
          minHeight: 180,
          targetCellWidth: 4,
          targetCellHeight: 3,
          resizeMode: "both",
          // The embedded layout renders before first launch; publishing replaces it with stored props.
          initialLayout: "./src/widgets/SubscriptionUsage.android.tsx",
        },
      },
      {
        name: "AgentActivity",
        displayName: "Agent Activity",
        description: "Shows the current state of active GOAT 2 agents.",
        android: null,
        ios: { supportedFamilies: ["systemSmall", "systemMedium", "accessoryRectangular"] },
      },
    ],
  },
];

const sharingPlugin: NonNullable<ExpoConfig["plugins"]>[number] = [
  "expo-sharing",
  {
    ios: {
      // Personal Teams cannot sign App Groups or extension targets; keep local builds usable.
      enabled: !isIosPersonalTeamBuild,
      extensionBundleIdentifier: `${iosBundleIdentifier}.sharing`,
      appGroupId: `group.${iosBundleIdentifier}`,
      activationRule: {
        supportsText: true,
        supportsWebUrlWithMaxCount: 1,
        supportsImageWithMaxCount: 8,
        supportsMovieWithMaxCount: 8,
        supportsFileWithMaxCount: 8,
      },
    },
    android: {
      enabled: true,
      singleShareMimeTypes: ["*/*"],
      multipleShareMimeTypes: ["*/*"],
    },
  },
];

const watchCompanionPlugin: NonNullable<ExpoConfig["plugins"]>[number] = [
  "./plugins/withAppleWatchCompanion.cjs",
  { enabled: true },
];

const config: ExpoConfig = {
  name: variant.appName,
  slug: "goat2",
  platforms: ["ios", "android"],
  scheme: variant.scheme,
  version: repoEnv.GOAT_MOBILE_VERSION ?? "1.0.0",
  runtimeVersion: {
    // Skip costly fingerprinting on dev launches; preview and production OTAs require matching native projects.
    policy: runtimeVersionPolicy,
  },
  orientation: "portrait",
  icon: variant.assets.appIcon,
  userInterfaceStyle: "automatic",
  updates: {
    enabled: updatesEnabled,
    ...(easProjectId ? { url: `https://u.expo.dev/${easProjectId}` } : {}),
    checkAutomatically: "ON_LOAD",
    fallbackToCacheTimeout: 0,
  },
  ios: {
    icon: variant.assets.iosIcon,
    supportsTablet: true,
    requireFullScreen: process.env.GOAT_SHOWCASE_CAPTURE_BUILD === "1",
    bundleIdentifier: iosBundleIdentifier,
    ...(buildNumber ? { buildNumber } : {}),
    // Pin code signing to the GOAT team so non-interactive `expo run:ios` and archives
    // do not fall back to a personal team (which cannot sign app groups or push entitlements).
    appleTeamId: iosTeamId,
    usesAppleSignIn: !isIosPersonalTeamBuild,
    entitlements: {
      "keychain-access-groups": [`$(AppIdentifierPrefix)${variant.iosBundleIdentifier}`],
    },
    infoPlist: {
      UISupportedInterfaceOrientations: [
        "UIInterfaceOrientationPortrait",
        "UIInterfaceOrientationLandscapeLeft",
        "UIInterfaceOrientationLandscapeRight",
      ],
      // Enforce ATS on public endpoints while permitting local LAN/.local servers, plain-HTTP
      // Tailscale MagicDNS (*.ts.net) hostnames learned by routes.ts, and WebView dev previews.
      NSAppTransportSecurity: {
        NSAllowsLocalNetworking: true,
        NSAllowsArbitraryLoadsInWebContent: true,
        NSExceptionDomains: {
          "ts.net": {
            NSIncludesSubdomains: true,
            NSExceptionAllowsInsecureHTTPLoads: true,
          },
        },
      },
      NSLocalNetworkUsageDescription:
        "Allow GOAT 2 to connect to GOAT 2 servers on your local network or tailnet.",
      // The Pen module browses for GOAT 2 machines on the same network (goat-pen PenLANDiscovery) so it can reach
      // them directly; iOS lets an app browse only the Bonjour types listed here.
      NSBonjourServices: ["_pen._tcp"],
      NSPhotoLibraryAddUsageDescription: "Allow GOAT 2 to save images to your photo library.",
      NSFaceIDUsageDescription:
        "Allow GOAT 2 to use Face ID to confirm device approvals and temporary web logins.",
      // Background audio supports system picture in picture; remote-notification enables background push delivery.
      UIBackgroundModes: ["audio", "remote-notification"],
      ITSAppUsesNonExemptEncryption: false,
      ...(APP_VARIANT === "development" ? { GOATLegacyPreIos26PreviewAllowed: true } : {}),
      // iPad supports every orientation so it can join Split View, Slide Over and Stage Manager;
      // the layout follows the window size, not the orientation. Capture builds additionally require
      // full screen (above) because iPadOS otherwise ignores their orientation requests.
      "UISupportedInterfaceOrientations~ipad": [
        "UIInterfaceOrientationPortrait",
        "UIInterfaceOrientationPortraitUpsideDown",
        "UIInterfaceOrientationLandscapeLeft",
        "UIInterfaceOrientationLandscapeRight",
      ],
    },
  },
  android: {
    icon: variant.assets.appIcon,
    package: variant.androidPackage,
    ...(buildNumber ? { versionCode: Number(buildNumber) } : {}),
    ...(repoEnv.GOAT_ANDROID_GOOGLE_SERVICES_FILE
      ? { googleServicesFile: repoEnv.GOAT_ANDROID_GOOGLE_SERVICES_FILE }
      : {}),
    adaptiveIcon: {
      backgroundColor: variant.assets.androidAdaptiveBackgroundColor,
      ...(variant.assets.androidAdaptiveBackgroundImage
        ? { backgroundImage: variant.assets.androidAdaptiveBackgroundImage }
        : {}),
      foregroundImage: variant.assets.androidAdaptiveForeground,
      monochromeImage: variant.assets.androidMonochromeIcon,
    },
    // JS back dispatch needs RN's Android 16 shim and withAndroidPredictiveBackCompat on Android 13-15.
    predictiveBackGestureEnabled: true,
    permissions: ["android.permission.RECORD_AUDIO"],
    // expo-sensors declares ACTIVITY_RECOGNITION for its unused pedometer; Play AAB builds also
    // block REQUEST_INSTALL_PACKAGES so no transitive AAR can declare sideload install permission.
    blockedPermissions: [
      "android.permission.ACTIVITY_RECOGNITION",
      ...(isAndroidSelfUpdateEnabled ? [] : ["android.permission.REQUEST_INSTALL_PACKAGES"]),
    ],
  },
  web: {
    favicon: variant.assets.appIcon,
  },
  plugins: [
    "expo-asset",
    ...(!isIosPersonalTeamBuild ? ["expo-apple-authentication"] : []),
    "expo-secure-store",
    "expo-sqlite",
    ...(isIosPersonalTeamBuild
      ? [sharingPlugin]
      : ["./plugins/withShareExtensionDisplayName.cjs", sharingPlugin]),
    [
      "expo-notifications",
      {
        icon: variant.assets.androidNotificationIcon,
        color: variant.assets.androidNotificationColor,
        mode: APP_VARIANT === "development" ? "development" : "production",
      },
    ],
    "expo-web-browser",
    [
      "expo-quick-actions",
      {
        androidIcons: {
          shortcut_icon: {
            foregroundImage: variant.assets.androidAdaptiveForeground,
            backgroundColor: variant.assets.androidAdaptiveBackgroundColor,
            ...(variant.assets.androidAdaptiveBackgroundImage
              ? { backgroundImage: variant.assets.androidAdaptiveBackgroundImage }
              : {}),
          },
        },
      },
    ],
    [
      "expo-audio",
      {
        microphonePermission: "Allow GOAT 2 to use your microphone for voice input.",
        recordAudioAndroid: true,
        enableBackgroundPlayback: false,
        enableBackgroundRecording: false,
      },
    ],
    [
      "expo-camera",
      {
        cameraPermission: CAMERA_PERMISSION,
        microphonePermission: false,
        barcodeScannerEnabled: true,
        recordAudioAndroid: false,
      },
    ],
    [
      "expo-image-picker",
      {
        photosPermission: false,
        // Android Take Photo; expo-camera writes the same NSCameraUsageDescription, which iOS Take Photo
        // (GoatCameraCapture) checks before it opens the camera.
        cameraPermission: CAMERA_PERMISSION,
        // Setting microphonePermission: false makes expo-image-picker emit
        // tools:node="remove" for android.permission.RECORD_AUDIO, breaking voice input.
        microphonePermission: "Allow GOAT 2 to use your microphone for voice input.",
      },
    ],
    [
      "expo-splash-screen",
      {
        image: variant.assets.splashIcon,
        resizeMode: "contain",
        backgroundColor: variant.assets.androidAdaptiveBackgroundColor,
        imageWidth: 220,
        dark: {
          image: variant.assets.splashIcon,
          backgroundColor: variant.assets.androidAdaptiveBackgroundColor,
        },
        android: {
          // Android 12+ masks the central two thirds of the 288dp canvas; adaptive layers avoid clipped corners.
          image: variant.assets.androidSplashIcon,
          imageWidth: 288,
          dark: { image: variant.assets.androidSplashIcon },
        },
      },
    ],
    [
      "expo-build-properties",
      {
        android: {
          minSdkVersion: 24,
          // R8 shrinks code and drops unused resources in release builds.
          enableMinifyInReleaseBuilds: true,
          enableShrinkResourcesInReleaseBuilds: true,
          // SDK 58 lacks Kotlin 2.3's runtime-inert annotation. R8 needs explicit InputMerger constructors for widgets.
          // The Pen AAR is a raw file dependency, so its gomobile classes (called back from Go over JNI) are kept here;
          // the terminal's and highlighter's JNI symbols name GhosttyBridge, HighlightsNative and their native methods.
          extraProguardRules: [
            "-dontwarn kotlin.MustUseReturnValues",
            "-keep class * extends androidx.work.InputMerger { <init>(); }",
            "-keep class go.** { *; }",
            "-keep class mobile.** { *; }",
            "-keep class penbridge.** { *; }",
            "-keep class expo.modules.goatterminal.GhosttyBridge { native <methods>; }",
            "-keep class expo.modules.goathighlights.HighlightsNative { native <methods>; }",
          ].join("\n"),
        },
        ios: {
          deploymentTarget: "18.0",
          // AppCheckCore 11.3+ includes Swift and needs module maps for these Objective-C dependencies.
          extraPods: [
            { name: "GoogleUtilities", modular_headers: true },
            { name: "RecaptchaInterop", modular_headers: true },
          ],
        },
      },
    ],
    "./plugins/withIosCocoaPodsUuidCache.cjs",
    // Registered before withGoatPenRs so LIFO mod execution runs our additive settings.gradle exclude
    // after withGoatPenRs's assignment, keeping both exclusions intact when goat-pen-rs is unlinked.
    ["./plugins/withAndroidSelfUpdate.cjs", { enabled: isAndroidSelfUpdateEnabled }],
    // goat-pen-rs (the Rust client core and conversation cache) is linked only when its native artifacts match the
    // sources; otherwise autolinking leaves it out with a warning (GOAT_MOBILE_REQUIRE_PEN_RS=1 fails instead).
    "./plugins/withGoatPenRs.cjs",
    // Compile out the unused pedometer to avoid an iOS motion purpose string.
    ["expo-sensors", { motionPermission: false }],
    // Mods run in reverse order; expo-widgets must create and wipe the target before assets are added.
    ...(!isIosPersonalTeamBuild ? ["./plugins/withWidgetLogoAsset.cjs", widgetsPlugin] : []),
    // Opt-in Apple Watch companion wiring: disabled by default so existing builds never change.
    ...(isIosWatchCompanionEnabled ? [watchCompanionPlugin] : []),
    "./plugins/withAndroidNetworkSecurityConfig.cjs",
    "./plugins/withAndroidGradleHeap.cjs",
    "./plugins/withAndroidReleasePerf.cjs",
    "./plugins/withAndroidInputBackground.cjs",
    "./plugins/withAndroidEdgeToEdgeTheme.cjs",
    "./plugins/withAndroidCompatInsetsDispatch.cjs",
    "./plugins/withAndroidModernPopupMenu.cjs",
    "./plugins/withAndroidModernAlertDialog.cjs",
    "./plugins/withAndroidPredictiveBackCompat.cjs",
    // MainActivity mods run in reverse order; extend the tablet-orientation override.
    "./plugins/withAndroidWindowDisplayMetrics.cjs",
    "./plugins/withAndroidTabletOrientation.cjs",
    ...(isIosPersonalTeamBuild ? ["./plugins/withoutIosPersonalTeamCapabilities.cjs"] : []),
  ],
  extra: {
    appVariant: APP_VARIANT,
    iosPersonalTeamBuild: isIosPersonalTeamBuild,
    androidSelfUpdateEnabled: isAndroidSelfUpdateEnabled,
    relay: {
      hostedAppUrl: repoEnv.GOAT_HOSTED_APP_URL ?? null,
      connectAuthPolicyVersion: 1,
      url: repoEnv.GOAT_RELAY_URL ?? null,
    },
    observability: {
      tracesUrl: repoEnv.EXPO_PUBLIC_OTLP_TRACES_URL ?? "https://api.axiom.co/v1/traces",
      tracesDataset: repoEnv.EXPO_PUBLIC_OTLP_TRACES_DATASET ?? null,
      tracesToken: repoEnv.EXPO_PUBLIC_OTLP_TRACES_TOKEN ?? null,
    },
    ...(easProjectId ? { eas: { projectId: easProjectId } } : {}),
  },
  ...(easOwner ? { owner: easOwner } : {}),
  experiments: {
    // Metro only runs babel-plugin-react-compiler when this is set; see src/reactCompilerCoverage.test.ts.
    reactCompiler: true,
  },
};

export default config;
