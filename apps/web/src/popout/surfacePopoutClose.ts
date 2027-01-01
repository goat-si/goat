import { isMacPlatform } from "@goat2/client/runtime/shared/keybindings";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import type { DesktopSurfacePopoutRef } from "./threadPopoutLocation.ts";

export function basenameOf(path: string): string {
  const normalized = path.replaceAll("\\", "/").replace(/\/+$/u, "");
  const slash = normalized.lastIndexOf("/");
  return slash >= 0 ? normalized.slice(slash + 1) : normalized;
}

export function surfaceKindLabelKey(surface: DesktopSurfacePopoutRef["surface"]) {
  if (surface === "file") return "popout.surface.kind.file" as const;
  if (surface === "diff") return "popout.surface.kind.diff" as const;
  return "popout.surface.kind.terminal" as const;
}

export function buildContextLabel(project: string | null, threadTitle: string | null): string | null {
  if (project && threadTitle && project !== threadTitle) return `${project} / ${threadTitle}`;
  return project ?? threadTitle ?? null;
}

export interface PopoutCloseKeyEventLike {
  readonly key: string;
  readonly code?: string;
  readonly metaKey: boolean;
  readonly ctrlKey: boolean;
  readonly altKey: boolean;
  readonly shiftKey: boolean;
  readonly repeat?: boolean;
  readonly isComposing?: boolean;
  readonly keyCode?: number;
}

/** Whether a keydown should close a standalone popout window: Cmd+W on macOS (all surfaces) or Ctrl+W off macOS
 * (preserving Ctrl+W for readline backward-kill-word inside non-macOS terminal popouts). */
export function isPopoutCloseShortcut(
  event: PopoutCloseKeyEventLike,
  options?: { readonly platform?: string | undefined; readonly surface?: "file" | "diff" | "terminal" | undefined },
): boolean {
  if (event.repeat || event.altKey || event.shiftKey) return false;
  if (isImeComposingEvent(event) || event.key === "Process") return false;
  const lower = event.key.toLowerCase();
  const isW = lower === "w" || (event.code === "KeyW" && !/^[a-z]$/.test(lower));
  if (!isW) return false;
  const platform =
    options?.platform ??
    (typeof window !== "undefined" ? window.goat2Desktop?.platform : undefined) ??
    (typeof navigator !== "undefined" ? navigator.platform : "");
  const mac = platform === "darwin" || isMacPlatform(platform);
  if (mac) return event.metaKey && !event.ctrlKey;
  if (options?.surface === "terminal") return false;
  return event.ctrlKey && !event.metaKey;
}

/** Encodes a standalone File, Diff, or Terminal popout into a serialized RightPanelSurface for main-window dock handoff. */
export function encodeSurfacePopoutPanelTab(
  popout: DesktopSurfacePopoutRef,
  activeFilePath?: string | null,
): string | undefined {
  if (popout.surface === "file") {
    const relativePath = activeFilePath !== undefined && activeFilePath !== null ? activeFilePath : (popout.targetPath ?? "");
    if (relativePath === "") return JSON.stringify({ id: "files", kind: "files" });
    const revealLine = relativePath === popout.targetPath ? (popout.line ?? null) : null;
    return JSON.stringify({
      id: `file:${relativePath}`,
      kind: "file",
      relativePath,
      revealLine,
      revealRequestId: 1,
    });
  }
  if (popout.surface === "diff") {
    return JSON.stringify({ id: "diff", kind: "diff" });
  }
  const terminalId = popout.terminalId?.trim();
  if (!terminalId) return undefined;
  return JSON.stringify({
    id: `terminal:${terminalId}`,
    kind: "terminal",
    resourceId: terminalId,
    terminalIds: [terminalId],
    activeTerminalId: terminalId,
  });
}

export function createPopoutCloseShortcutRef(surface: DesktopSurfacePopoutRef["surface"]) {
  return (node: HTMLSpanElement | null) => {
    if (!node || typeof window === "undefined") return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented || !isPopoutCloseShortcut(event, { surface })) return;
      event.preventDefault();
      event.stopPropagation();
      window.close();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  };
}
