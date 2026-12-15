import "../i18n/groups/boardTab.ts";
import { webT } from "../i18n/index";
import { sideChatNumber } from "../sideChat/sideChatTabs";
import type { PreviewSessionSnapshot } from "@goat2/contracts";
import { getTerminalLabel } from "../terminal/terminalLabels";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import type { DesktopPreviewOverlay } from "~/previewStateStore";
import type { RightPanelSurface } from "~/rightPanelStore";
import { surfaceShortcutKey } from "~/lib/surfaceShortcutKey";

export function shouldOpenDefaultBrowserProfileFromMenuClick(pointerType: string | undefined): boolean {
  return pointerType !== "touch";
}

export type TabContextMenuAction =
  | "rename"
  | "copy-path"
  | "duplicate"
  | "toggle-mute"
  | "close"
  | "close-others"
  | "close-to-right"
  | "close-all"
  | "open-full-thread";

export function previewTabIdOf(
  surface: RightPanelSurface,
  sessions: Readonly<Record<string, PreviewSessionSnapshot>>,
): string | null {
  if (surface.kind !== "preview" || !surface.resourceId) return null;
  return sessions[surface.resourceId]?.tabId ?? null;
}

/**
 * Stays disabled until desktop overlay state arrives: a server session id can
 * resolve while the preview manager's createTab is still in flight, and muting
 * then fails with a PreviewTabNotFoundError nothing surfaces to the user.
 */
export function tabMuteMenuItem(input: {
  overlay: DesktopPreviewOverlay | null;
  canResolveRuntimeTabId: boolean;
}): { label: string; disabled: boolean } {
  const muted = input.overlay?.audioMuted ?? false;
  return {
    label: muted ? webT("browser.preview.unmuteTab") : webT("browser.preview.muteTab"),
    disabled: input.overlay === null || !input.canResolveRuntimeTabId,
  };
}

type SurfaceShortcutEvent = Pick<
  KeyboardEvent,
  "altKey" | "ctrlKey" | "defaultPrevented" | "isComposing" | "key" | "metaKey"
> &
  Partial<Pick<KeyboardEvent, "code" | "getModifierState" | "keyCode">>;

export function surfaceShortcutActionForKey<
  const Action extends { available: boolean; shortcut: string },
>(actions: readonly Action[], event: SurfaceShortcutEvent): Action | null {
  if (event.defaultPrevented || isImeComposingEvent(event)) return null;
  if (event.metaKey || event.ctrlKey || event.altKey) return null;
  const key = surfaceShortcutKey(event);
  return (
    actions.find((action) => action.available && action.shortcut.toLowerCase() === key) ?? null
  );
}

/** Skip contenteditable=false islands to find their editable host, matching the composer typing guard. */
export function surfaceShortcutTargetsTypingContext(
  target: { closest(selectors: string): unknown } | null,
): boolean {
  return (
    target?.closest('input, textarea, select, [contenteditable]:not([contenteditable="false"])') !=
    null
  );
}

export function surfaceTitle(
  surface: RightPanelSurface,
  sessions: Readonly<Record<string, PreviewSessionSnapshot>>,
  terminalLabelsById: ReadonlyMap<string, string>,
  agentsCount: number,
): string {
  switch (surface.kind) {
    case "board":
      return webT("boardTab.title");
    case "agents":
      return webT(agentsCount === 1 ? "rightPanel.agentsOne" : "rightPanel.agentsOther", { count: agentsCount });
    case "diff":
      return webT("settings.general.jump.diff");
    case "files":
      return webT("botSidebar.libraryFiles");
    case "file":
      return surface.relativePath.slice(
        Math.max(surface.relativePath.lastIndexOf("/"), surface.relativePath.lastIndexOf("\\")) + 1,
      );
    case "terminal":
      const customLabel = terminalLabelsById.get(surface.activeTerminalId);
      if (customLabel !== undefined) return customLabel;
      const fallback = getTerminalLabel(surface.activeTerminalId);
      const terminalNumber = /^Terminal (\d+)$/.exec(fallback)?.[1];
      return terminalNumber ? webT("rightPanel.terminalNumber", { number: terminalNumber }) : fallback;
    case "pull-request":
      return `#${surface.number}`;
    case "pull-requests":
      return webT("nav.pullRequests");
    case "side-chat": {
      const title = "title" in surface ? surface.title : undefined;
      if (!title) return webT("sideChat.label");
      const number = sideChatNumber(title);
      return number === null ? title : webT("sideChat.numbered", { number });
    }
    case "device":
      return surface.title ?? surface.target?.name ?? webT("settings.memory.sync.columnDevice");
    case "media":
      return surface.title || webT("mediaGen.panel.title");
    case "artifact":
      return surface.title || webT("artifacts.panel.tab");
    case "preview": {
      const snapshot = surface.resourceId ? sessions[surface.resourceId] : null;
      if (!snapshot || snapshot.navStatus._tag === "Idle") return webT("settings.skillsMcp.builtin.browser.label");
      if (snapshot.navStatus.title.trim().length > 0) return snapshot.navStatus.title;
      try {
        return new URL(snapshot.navStatus.url).host || webT("settings.skillsMcp.builtin.browser.label");
      } catch {
        return webT("settings.skillsMcp.builtin.browser.label");
      }
    }
  }
}
