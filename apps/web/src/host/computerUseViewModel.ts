// Web shim over @goat2/client computerUseViewModel: binds its labels to the web catalog and the active web language.
import {
  cuaTroubleshootingTips as cuaTroubleshootingTipsIn,
  cuaWaitingHint as cuaWaitingHintIn,
  deriveComputerUseHelperStatus as deriveComputerUseHelperStatusIn,
  derivePlatformReadinessChecklist as derivePlatformReadinessChecklistIn,
  formatCheckedAt as formatCheckedAtIn,
  nonMacPlatformGuidance as nonMacPlatformGuidanceIn,
  type ComputerUseHelperStatusView,
  type ComputerUsePlatformKind,
  type ComputerUseTranslate,
  type PlatformReadinessChecklist,
} from "@goat2/client";
import type { ComputerUsePermissions } from "@goat2/contracts-rs";
import { getWebLocale, webT, type WebLocale } from "../i18n/index.ts";

export {
  DEFAULT_COMPUTER_USE_CURSOR_SETTINGS,
  deriveComputerUseGrantStatus,
  isHelperUnreachable,
  isSafeRevealPath,
  resolveComputerUseCursorSettings,
  resolveComputerUsePlatform,
  resolvePermissionGuideTarget,
  sendCursorSettingsPatch,
  type ComputerUseCursorSettings,
  type ComputerUseHealthTone,
  type ComputerUseHelperSourceKind as ComputerUseHelperSource,
  type ComputerUseHelperStatusView,
  type ComputerUsePlatformKind,
  type ComputerUseReadinessKind,
  type CursorNameLabelMode,
  type CursorSettingsPatch,
  type HostSettingsWithCursor,
  type PlatformReadinessChecklist,
} from "@goat2/client";

/** Type-checks that every key the shared view model reads is in the web catalog. */
const webTranslate =
  (locale: WebLocale): ComputerUseTranslate =>
  (key, vars) =>
    webT(key, vars, locale);

type HelperStatusOptions = NonNullable<Parameters<typeof deriveComputerUseHelperStatusIn>[2]>;

/** Builds the Helper App Status Card view model; labels default to the active web language. */
export function deriveComputerUseHelperStatus(
  permissions: ComputerUsePermissions | null,
  options?: HelperStatusOptions & { readonly locale?: WebLocale },
): ComputerUseHelperStatusView {
  return deriveComputerUseHelperStatusIn(permissions, webTranslate(options?.locale ?? getWebLocale()), options);
}

/** Recovery steps shown inside the "Still not allowed?" disclosure, in the active web language by default. */
export function cuaTroubleshootingTips(
  input: Omit<Parameters<typeof cuaTroubleshootingTipsIn>[0], "t"> & { readonly locale?: WebLocale },
): readonly string[] {
  return cuaTroubleshootingTipsIn({ ...input, t: webTranslate(input.locale ?? getWebLocale()) });
}

/** Waiting hint shown after clicking Open guide while macOS permission grant is pending. */
export function cuaWaitingHint(
  input: Omit<Parameters<typeof cuaWaitingHintIn>[0], "t"> & { readonly locale?: WebLocale },
): string {
  return cuaWaitingHintIn({ ...input, t: webTranslate(input.locale ?? getWebLocale()) });
}

/** Windows or Linux readiness items and tips, in the active web language by default. */
export function derivePlatformReadinessChecklist(
  platform: "windows" | "linux",
  permissions: ComputerUsePermissions | null,
  locale: WebLocale = getWebLocale(),
): PlatformReadinessChecklist {
  return derivePlatformReadinessChecklistIn(platform, permissions, webTranslate(locale));
}

/** Non-macOS platform guidance for Linux, Windows, and browser sessions. */
export function nonMacPlatformGuidance(
  platform: Exclude<ComputerUsePlatformKind, "macos">,
  locale: WebLocale = getWebLocale(),
): { readonly title: string; readonly detail: string } {
  return nonMacPlatformGuidanceIn(platform, webTranslate(locale));
}

/** Clock time of the last helper check, formatted for the active web language (or `locale`). */
export function formatCheckedAt(checkedAt: number | null, locale: WebLocale = getWebLocale()): string | null {
  return formatCheckedAtIn(checkedAt, locale);
}
