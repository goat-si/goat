// Standalone File, Diff & Terminal popout launcher and popout-context indicator.
// Kept intentionally tiny (leaf imports only) so entry points in FileViewMenu, DiffPanelShell, and
// ThreadTerminalDrawer add zero heavy dependencies to the main entry or terminal first-frame bundles.
import { createContext, useContext } from "react";
import { closeReservedTab, type ReservedTab } from "../auth/browserTab.ts";
import { toastManager } from "../components/ui/toast.tsx";
import { threadPopoutRefOfKey, threadPopoutsBridge } from "../desktop/threadPopouts.ts";
import { hostAuthToken } from "../host/hostHttpBase.ts";
import { webT } from "../i18n/index.ts";
import { threadAppLinkUrl } from "../lib/threadAppLinks.ts";
import {
  buildSurfacePopoutPath,
  DEFAULT_POPOUT_ENVIRONMENT_ID,
  isValidSurfaceTargetPath,
  type DesktopSurfacePopoutRef,
  type PopoutDiffScope,
  type PopoutSurfaceKind,
} from "./threadPopoutLocation.ts";

export { isValidSurfaceTargetPath, type DesktopSurfacePopoutRef, type PopoutDiffScope, type PopoutSurfaceKind };

/** True inside a standalone File / Diff / Terminal popout window so inner pop-out triggers stay hidden. */
export const PopoutSurfaceContext = createContext<boolean>(false);

export function useIsInSurfacePopout(): boolean {
  return useContext(PopoutSurfaceContext);
}

export interface SurfacePopoutOpenInput {
  readonly surface: PopoutSurfaceKind;
  readonly environmentId?: string | undefined;
  /** Raw thread id or canonical cards key (including :remote:["nodeId","threadId"]). */
  readonly threadKey: string;
  readonly targetPath?: string | undefined;
  /** The line a file opens at. */
  readonly line?: number | undefined;
  readonly terminalId?: string | undefined;
  readonly diffScope?: PopoutDiffScope | undefined;
  readonly baseRef?: string | undefined;
  readonly turnId?: string | undefined;
  readonly cwd?: string | undefined;
  /** Web: a browser tab, as a link opens, where a Pop out button opens a small window. */
  readonly asTab?: boolean | undefined;
  /** Web: the blank tab opened during the click, for a target known only later. */
  readonly into?: ReservedTab | null | undefined;
}

const WEB_POPOUT_SIZES: Readonly<Record<PopoutSurfaceKind, { readonly width: number; readonly height: number }>> = {
  file: { width: 960, height: 720 },
  diff: { width: 960, height: 720 },
  terminal: { width: 840, height: 580 },
};

const ALLOWED_HOST_PROTOCOLS = new Set(["ws:", "wss:", "http:", "https:"]);
const FORWARDED_QUERY_KEYS = ["fake", "demo", "safeAppearance"] as const;

function fnv1a(input: string): string {
  let hash = 0x811c9dc5;
  for (let i = 0; i < input.length; i += 1) {
    hash ^= input.charCodeAt(i);
    hash = Math.imul(hash, 0x01000193);
  }
  return (hash >>> 0).toString(16).padStart(8, "0");
}

function isAllowedHostUrl(raw: string): boolean {
  try {
    return ALLOWED_HOST_PROTOCOLS.has(new URL(raw).protocol);
  } catch {
    return false;
  }
}

/** Normalizes a surface popout open request (splitting :remote: keys into { threadId, machineId }). */
export function toDesktopSurfacePopoutRef(input: SurfacePopoutOpenInput): DesktopSurfacePopoutRef | null {
  const trimmedKey = input.threadKey.trim();
  if (trimmedKey.length === 0) return null;
  const base = threadPopoutRefOfKey(trimmedKey);
  if (base.threadId.trim().length === 0) return null;
  const environmentId = input.environmentId?.trim() || DEFAULT_POPOUT_ENVIRONMENT_ID;

  if (input.surface === "file") {
    if (!input.targetPath || !isValidSurfaceTargetPath(input.targetPath)) return null;
    return {
      threadId: base.threadId,
      machineId: base.machineId,
      surface: "file",
      environmentId,
      targetPath: input.targetPath,
      ...(input.line !== undefined && Number.isInteger(input.line) && input.line > 0 && input.line < 1e9 ? { line: input.line } : {}),
    };
  }

  if (input.surface === "terminal") {
    const terminalId = input.terminalId?.trim() ?? "";
    if (terminalId.length === 0) return null;
    const cwd = input.cwd?.trim();
    return {
      threadId: base.threadId,
      machineId: base.machineId,
      surface: "terminal",
      environmentId,
      terminalId,
      ...(cwd ? { cwd } : {}),
    };
  }

  const targetPath = input.targetPath && isValidSurfaceTargetPath(input.targetPath) ? input.targetPath : undefined;
  const baseRef = input.baseRef?.trim() || undefined;
  const turnId = input.turnId?.trim() || undefined;
  return {
    threadId: base.threadId,
    machineId: base.machineId,
    surface: "diff",
    environmentId,
    ...(targetPath !== undefined ? { targetPath } : {}),
    ...(input.diffScope !== undefined ? { diffScope: input.diffScope } : {}),
    ...(baseRef !== undefined ? { baseRef } : {}),
    ...(turnId !== undefined ? { turnId } : {}),
  };
}

/**
 * Builds a strictly same-origin Web popout URL, forwarding validated host/runtime params and placing any
 * in-memory bearer token solely in the URL hash fragment (#token=...) so captureLocationAuthToken scrubs it on boot.
 */
export function buildWebSurfacePopoutUrl(
  ref: DesktopSurfacePopoutRef,
  loc: Pick<Location, "origin" | "search"> = window.location,
  authToken: string | null = hostAuthToken(),
): string {
  return sameHostUrl(buildSurfacePopoutPath(ref), loc, authToken);
}

/** A page of this app at the host, demo scene and access token this page uses. */
function sameHostUrl(path: string, loc: Pick<Location, "origin" | "search">, authToken: string | null): string {
  const url = new URL(path, loc.origin);
  if (url.origin !== loc.origin) {
    throw new Error("Refused non-same-origin popout URL.");
  }
  const current = new URLSearchParams(loc.search);
  const host = current.get("host");
  if (host !== null && isAllowedHostUrl(host)) {
    url.searchParams.set("host", host);
  }
  for (const key of FORWARDED_QUERY_KEYS) {
    const value = current.get(key);
    if (value !== null) url.searchParams.set(key, value);
  }
  if (authToken) {
    url.hash = "token=" + encodeURIComponent(authToken);
  }
  return url.toString();
}

/** Points a tab opened during the click at this app's own page. It keeps its opener, which Return to main goes back to. */
function pointOwnTab(tab: ReservedTab | null | undefined, url: string): boolean {
  if (!tab || tab.closed) return false;
  try {
    tab.location.replace(url);
    return true;
  } catch {
    closeReservedTab(tab);
    return false;
  }
}

function popupBlocked(): void {
  toastManager.add({
    type: "info",
    title: webT("popout.surface.popupBlocked.title"),
    description: webT("popout.surface.popupBlocked.description"),
  });
}

/** Web: a thread by its cards key in a new browser tab, with its right panel open when asked. */
export function openThreadInNewTab(key: string, options?: { readonly panel?: boolean; readonly into?: ReservedTab | null | undefined }): void {
  const { threadId, machineId } = threadPopoutRefOfKey(key);
  const url = new URL(threadAppLinkUrl({ kind: "origin", origin: window.location.origin }, threadId, machineId));
  if (options?.panel) url.searchParams.set("panel", "1");
  const target = sameHostUrl(url.pathname + url.search, window.location, hostAuthToken());
  if (pointOwnTab(options?.into, target)) return;
  if (window.open(target, "_blank") === null) popupBlocked();
}

function webPopoutWindowName(ref: DesktopSurfacePopoutRef): string {
  const sig = fnv1a(
    JSON.stringify([
      ref.machineId ?? "",
      ref.threadId,
      ref.surface,
      ref.environmentId,
      ref.targetPath ?? "",
      ref.terminalId ?? "",
    ]),
  );
  return `goat2-popout-${ref.surface}-${sig}`;
}

/** Opens a standalone File, Diff, or Terminal popout window in Electron Desktop or Web. */
export async function popOutSurface(input: SurfacePopoutOpenInput): Promise<boolean> {
  const ref = toDesktopSurfacePopoutRef(input);
  if (ref === null) return false;
  const bridge = threadPopoutsBridge();
  if (bridge !== null) {
    try {
      const result = await bridge.open(ref);
      if (result.ok) return true;
      toastManager.add(
        result.reason === "limit"
          ? {
              type: "info",
              title: webT("popout.surface.limit.title"),
              description: webT("popout.surface.limit.description", { limit: result.limit }),
            }
          : {
              type: "error",
              title: webT("popout.surface.failed.title"),
              description: webT("popout.surface.failed.description"),
            },
      );
      return false;
    } catch {
      toastManager.add({
        type: "error",
        title: webT("popout.surface.failed.title"),
        description: webT("popout.surface.failed.description"),
      });
      return false;
    }
  }

  if (typeof window === "undefined" || typeof window.open !== "function") return false;
  try {
    const url = buildWebSurfacePopoutUrl(ref, window.location, hostAuthToken());
    const size = WEB_POPOUT_SIZES[ref.surface];
    // Same-origin popup: omit noopener so popup-blocking returns null reliably and Return-to-main can focus opener.
    if (pointOwnTab(input.into, url)) return true;
    const popup = input.asTab ? window.open(url, "_blank") : window.open(url, webPopoutWindowName(ref), `popup=yes,width=${size.width},height=${size.height}`);
    if (popup === null) {
      popupBlocked();
      return false;
    }
    popup.focus?.();
    return true;
  } catch {
    toastManager.add({
      type: "error",
      title: webT("popout.surface.failed.title"),
      description: webT("popout.surface.failed.description"),
    });
    return false;
  }
}

/** Docks a standalone surface popout back to the main window on Desktop or focuses opener & closes on Web. */
export async function returnPopoutToMain(
  ref: DesktopSurfacePopoutRef,
  options?: { readonly panelTab?: string | undefined },
): Promise<void> {
  const bridge = threadPopoutsBridge();
  if (bridge !== null) {
    await bridge.dock({ ...ref, ...(options?.panelTab ? { panelTab: options.panelTab } : {}) }).catch(() => undefined);
    return;
  }
  if (typeof window === "undefined") return;
  try {
    const opener = window.opener as Window | null | undefined;
    if (opener && !opener.closed) {
      opener.focus?.();
      window.close();
      return;
    }
  } catch {
    // Fall through to in-window navigation when cross-context opener access is unavailable.
  }
  window.location.assign("/");
}
