export function supportsNativeLiquidGlass(
  platform: string,
  nativeCapabilityAvailable: boolean,
): boolean {
  return platform === "ios" && nativeCapabilityAvailable;
}

const EXPLICIT_BACKGROUND_CLASS = /(?:^|\s)(?:[\w-]+:)*bg-(?!transparent\b)\S+/;

export function hasExplicitBackgroundClass(className?: string): boolean {
  return typeof className === "string" && EXPLICIT_BACKGROUND_CLASS.test(className);
}

/** React Native OutsetBoxShadowDrawable requires Android API 28+. */
export function androidSupportsBoxShadow(platform: string, version: string | number): boolean {
  if (platform !== "android") return false;
  const apiLevel = typeof version === "number" ? version : Number.parseInt(version, 10);
  return Number.isFinite(apiLevel) && apiLevel >= 28;
}
