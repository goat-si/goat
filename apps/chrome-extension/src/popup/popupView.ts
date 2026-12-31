// The popup's words for each state of the bridge: where it stands, what that means, and one next step.

import type { BridgeUiSnapshot } from "../protocol.ts";

export interface PopupView {
  readonly connection: "connected" | "paused" | "waiting" | "disconnected";
  readonly title: string;
  readonly detail: string;
  readonly action: "pause" | "resume" | "reconnect";
  readonly actionLabel: string;
  /** GOAT can only let this extension in once it knows the ID. */
  readonly needsExtensionId: boolean;
}

const NEXT_STEP: Readonly<Record<string, string>> = {
  not_installed: "GOAT is not set up for this browser yet. In GOAT, open Settings, then Browser, and choose Install bridge.",
  host_forbidden: "GOAT does not know this extension yet. In GOAT, open Settings, then Browser, choose Set extension ID, and paste the ID below.",
  host_start_failed: "The bridge to GOAT did not start. In GOAT, open Settings, then Browser, and choose Repair.",
  host_update_required: "This extension is newer than GOAT. Update GOAT, then try again.",
  extension_update_required: "This extension is older than GOAT. Update the extension, then try again.",
  replaced_by_newer_connection: "Another connection from this browser profile took over. Try again to use this one.",
  clock_skew_exceeded: "The clock of this computer changed while connecting. Check the time, then try again.",
  invalid_proof: "GOAT and this extension could not verify each other. Restart GOAT, then try again.",
};

const tabs = (count: number): string => (count === 1 ? "1 tab" : `${count} tabs`);

export function buildPopupView(snapshot: BridgeUiSnapshot | null, browserName: string): PopupView {
  const reconnect = { action: "reconnect", actionLabel: "Try again" } as const;
  if (snapshot === null) {
    return {
      ...reconnect,
      connection: "disconnected",
      title: "Disconnected",
      detail: "The extension did not answer. Try again, or turn it off and on in the browser's extension list.",
      needsExtensionId: false,
    };
  }
  const unsaved = snapshot.agentPauseSaved ? "" : " The pause could not be saved yet and may end by itself. Keep this open while it tries again.";
  const stillPaused = snapshot.agentPaused ? ` GOAT is paused in ${browserName}.${unsaved || " It stays so until you resume."}` : "";
  const pairing = snapshot.wsPaired ? snapshot.wsFailure : null;
  if (snapshot.status === "connecting") {
    return {
      ...reconnect,
      connection: "waiting",
      title: "Waiting for GOAT",
      detail: (pairing ?? "Open GOAT on this computer. The extension connects by itself.") + stillPaused,
      needsExtensionId: false,
    };
  }
  if (snapshot.status === "off" || snapshot.status === "error") {
    const code = snapshot.lastErrorCode ?? "";
    return {
      ...reconnect,
      connection: "disconnected",
      title: "Disconnected",
      detail: (NEXT_STEP[code] ?? pairing ?? snapshot.lastErrorMessage ?? `${browserName} is not connected to GOAT.`) + stillPaused,
      needsExtensionId: code === "not_installed" || code === "host_forbidden",
    };
  }

  const held = snapshot.controlledTabs.filter((tab) => tab.paused).length;
  const active = snapshot.controlledTabs.length - held;
  if (snapshot.agentPaused) {
    return {
      connection: "paused",
      title: "Paused",
      detail:
        (active === 0
          ? `GOAT cannot open or use tabs in ${browserName} until you resume.`
          : `GOAT can use ${tabs(active)} in ${browserName} that you handed back. It cannot open or use others.`) + unsaved,
      action: "resume",
      actionLabel: "Resume GOAT",
      needsExtensionId: false,
    };
  }
  const yours = held === 0 ? "" : ` You have control of ${tabs(held)}.`;
  return {
    connection: "connected",
    title: "Connected",
    detail:
      active + held === 0
        ? `GOAT controls no tabs in ${browserName}. Tabs it opens or uses appear here.`
        : `GOAT controls ${active === 0 ? "no tabs" : tabs(active)} in ${browserName}.${yours}`,
    action: "pause",
    actionLabel: "Pause GOAT",
    needsExtensionId: false,
  };
}
