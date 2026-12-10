// One Allow path for every macOS computer use permission entry point (Settings > Computer use, its
// setup checklist, Settings > Permissions, the Thread Dock and Inbox permission cards): the desktop has
// the computer use helper raise macOS's own prompt first, which adds the helper's switch to System
// Settings, and only a pane still missing afterwards opens, pointed at that helper copy.
import { readPermissionPromptOutcome, type PermissionPromptOutcome, type SetupPane } from "@goat2/client";
import type { DesktopPermissionGuideTarget, Goat2DesktopBridge } from "../env.d.ts";

type DesktopBridge = Pick<
  Goat2DesktopBridge,
  "requestComputerUsePermission" | "openSystemSettings" | "openPermissionGuide"
>;

export interface AllowPaneResult {
  /** Null when this desktop cannot ask the helper (an older desktop build or not macOS). */
  readonly outcome: PermissionPromptOutcome | null;
  /** System Settings (or the guide) was opened for the pane. */
  readonly opened: boolean;
}

export function canRequestHelperPermission(desktop: DesktopBridge | undefined): boolean {
  return typeof desktop?.requestComputerUsePermission === "function";
}

/** The helper's grant for `pane` right after its prompt. */
export function promptGrantedPane(outcome: PermissionPromptOutcome | null, pane: SetupPane): boolean {
  if (outcome?.outcome !== "requested") return false;
  return pane === "accessibility" ? outcome.accessibility : outcome.screenRecording;
}

/** The helper copy the prompt ran for, as a System Settings / guide target. */
export function promptGuideTarget(
  outcome: PermissionPromptOutcome | null,
  fallback: DesktopPermissionGuideTarget | undefined,
): DesktopPermissionGuideTarget | undefined {
  if (outcome?.outcome === "requested" && outcome.helperPath.endsWith(".app")) {
    return fallback?.name ? { bundlePath: outcome.helperPath, name: fallback.name } : { bundlePath: outcome.helperPath };
  }
  return fallback;
}

async function requestHelperPermission(desktop: DesktopBridge | undefined): Promise<PermissionPromptOutcome | null> {
  const request = desktop?.requestComputerUsePermission;
  if (typeof request !== "function") return null;
  try {
    return readPermissionPromptOutcome(await request());
  } catch {
    return { outcome: "host_unavailable" };
  }
}

/**
 * Allow for one pane: the helper's own macOS prompt first, then System Settings (`via: "settings"`)
 * or the drag guide (`via: "guide"`) for a pane that is still off. A standalone or helperless host
 * opens nothing when the caller has somewhere better to send the person (`openWithoutHelper: false`).
 */
export async function allowComputerUsePane(
  pane: SetupPane,
  desktop: DesktopBridge | undefined,
  options: {
    readonly via: "settings" | "guide";
    readonly fallbackTarget?: DesktopPermissionGuideTarget | undefined;
    readonly openWithoutHelper?: boolean;
  },
): Promise<AllowPaneResult> {
  const outcome = await requestHelperPermission(desktop);
  if (promptGrantedPane(outcome, pane)) return { outcome, opened: false };
  const helperless = outcome?.outcome === "no_helper" || outcome?.outcome === "helper_unreachable";
  if (helperless && options.openWithoutHelper === false) return { outcome, opened: false };
  const target = promptGuideTarget(outcome, options.fallbackTarget);
  const open = options.via === "guide" ? desktop?.openPermissionGuide ?? desktop?.openSystemSettings : desktop?.openSystemSettings;
  if (typeof open !== "function") return { outcome, opened: false };
  const opened = await (target ? open(pane, target) : open(pane)).catch(() => false);
  return { outcome, opened };
}

