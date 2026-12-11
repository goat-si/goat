"use strict";

/**
 * Opt-in Expo config plugin for Apple Watch companion metadata and shared App Group wiring.
 * Disabled by default (and always disabled on Personal Team builds) so existing iOS/Android
 * builds never change unless explicitly opted in via `{ enabled: true }`.
 */
function withAppleWatchCompanion(config, props = {}) {
  const enabled = props && props.enabled === true;
  if (!enabled) {
    return config;
  }
  if (config?.extra?.iosPersonalTeamBuild === true) {
    return config;
  }

  const ios = config.ios ?? {};
  const bundleIdentifier =
    typeof ios.bundleIdentifier === "string" && ios.bundleIdentifier.trim().length > 0
      ? ios.bundleIdentifier.trim()
      : null;
  if (bundleIdentifier === null) {
    return config;
  }

  const companionBundleIdentifier =
    typeof props.companionBundleIdentifier === "string" &&
    props.companionBundleIdentifier.trim().length > 0
      ? props.companionBundleIdentifier.trim()
      : `${bundleIdentifier}.watchkitapp`;
  const appGroupIdentifier =
    typeof props.appGroupIdentifier === "string" && props.appGroupIdentifier.trim().length > 0
      ? props.appGroupIdentifier.trim()
      : `group.${bundleIdentifier}`;

  const existingGroups = Array.isArray(ios.entitlements?.["com.apple.security.application-groups"])
    ? ios.entitlements["com.apple.security.application-groups"]
    : [];
  const nextGroups = existingGroups.includes(appGroupIdentifier)
    ? existingGroups
    : [...existingGroups, appGroupIdentifier];

  return {
    ...config,
    ios: {
      ...ios,
      infoPlist: {
        ...(ios.infoPlist ?? {}),
        GoatWatchCompanionEnabled: true,
        GoatWatchCompanionBundleIdentifier: companionBundleIdentifier,
      },
      entitlements: {
        ...(ios.entitlements ?? {}),
        "com.apple.security.application-groups": nextGroups,
      },
    },
  };
}

module.exports = withAppleWatchCompanion;
