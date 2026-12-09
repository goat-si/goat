import { DESKTOP_TEXT_EN, desktopText, localizeHostBlocked, type DesktopTextId } from "../i18n/desktopText.ts";
import type { HostState } from "../hostSupervisor.ts";

export const HOST_REASON_IDS = ["hostReasonStopping", "hostReasonNotAttached", "hostReasonChanged", "hostReasonCancelled", "hostReasonDetached", "hostReasonStopRefused", "hostReasonRecord", "hostReasonService", "hostReasonNoOwner", "hostReasonOtherOwner", "hostReasonNoToken", "hostReasonNoGroup", "hostReasonProcess", "hostReasonLog", "hostReasonHealth", "hostReasonWorkUnknown"] as const;

export function localizeHostReason(reason: string): string {
  const id = HOST_REASON_IDS.find((key) => DESKTOP_TEXT_EN[key] === reason);
  return id ? desktopText(id) : reason;
}

/** Windows load once the host's address and token are known. */
export function hostReady(state: HostState): boolean {
  return state.phase === "ready" && state.announce !== null;
}

const HOST_SUFFIX: Partial<Record<HostState["phase"], DesktopTextId>> = {
  starting: "hostStarting",
  restarting: "hostRestarting",
  blocked: "hostWaiting",
  stuck: "hostStuck",
  "start-timeout": "hostStopped",
  "crash-loop": "hostStopped",
  exited: "hostNotRunning",
  stopping: "hostQuitting",
};

// Deliberate difference from v1 (which lets the renderer title the window after the open thread):
// the Dev build's title always carries the build and host state (lane G brief).
export function windowTitle(
  state: HostState,
  input: { readonly displayName: string; readonly versionLabel: string },
): string {
  const key = HOST_SUFFIX[state.phase];
  const suffix =
    (state.phase === "blocked" && state.blockedBy !== null ? localizeHostBlocked(state.blockedBy) : key ? desktopText(key) : undefined) ??
    (state.mode === "attached" && state.replaceQueued
      ? desktopText("hostQueuedSuffix")
      : state.mode === "attached" && state.updateNeeded
        ? desktopText("hostUpdateNeeded")
        : undefined);
  return [input.displayName, input.versionLabel, suffix].filter(Boolean).join(" · ");
}
