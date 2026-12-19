// Sidebar row helpers outside the row menu's chunk (devlog 2026-12-19-bot-sprint-web-entry-bundle-headroom). The row menu
// (threadMenu.ts: v1's thread context menu, its actions and the delegated child menu) loads on a right-click or a child's
// Stop, or with the idle preload after the first frame (surfaces.shell.ts preloadDeferredSurfaces), so a first
// right-click finds it there. What runs inside a gesture and cannot wait for a chunk stays here: the clipboard copy (it
// must write within the click) and the pinned reorder check (a drag end applies the held order in the same frame);
// threadMenu.ts re-exports both.
import type { DeferredSurface } from "../deferredSurface.ts";
import type { HostClient } from "../host/client.ts";
import { toastManager } from "../components/ui/toast.tsx";
import { webT } from "../i18n/index.ts";

type ThreadMenuModule = typeof import("./threadMenu.ts");

let loadedThreadMenu: ThreadMenuModule | null = null;
let pendingThreadMenu: Promise<ThreadMenuModule> | null = null;

/** The row menu module; a failed fetch is not cached, so the next gesture fetches again. */
export function loadThreadMenu(): Promise<ThreadMenuModule> {
  pendingThreadMenu ??= import("./threadMenu.ts").then(
    (module) => {
      loadedThreadMenu = module;
      return module;
    },
    (error: unknown) => {
      pendingThreadMenu = null;
      throw error;
    },
  );
  return pendingThreadMenu;
}

export function logThreadMenuLoadError(error: unknown): void {
  console.error("GOAT 2 sidebar thread menu did not load", error);
}

/**
 * Runs `use` with the row menu module: in the same task once it is loaded (the idle preload's usual result, so a
 * right-click opens the menu as before), else when it arrives.
 */
export function withThreadMenu(use: (menu: ThreadMenuModule) => void): void {
  if (loadedThreadMenu) {
    use(loadedThreadMenu);
    return;
  }
  void loadThreadMenu().then(use, logThreadMenuLoadError);
}

/** For the idle preload after the first frame (surfaces.shell.ts preloadDeferredSurfaces). */
export const threadMenuChunk: DeferredSurface = { preload: () => loadThreadMenu().then(() => undefined) };

/** Confirmation toast title for sidebar clipboard copy actions. */
export function copyToastTitle(what: string): string {
  switch (what) {
    case "path":
      return webT("sidebar.copied.path");
    case "branch":
      return webT("sidebar.copied.branch");
    case "thread link":
      return webT("sidebar.copied.thread");
    case "thread ID":
      return webT("sidebar.copied.threadId");
    default:
      return webT("sidebar.copied.other");
  }
}

/** Copies text to the clipboard and shows a confirmation toast (or notifies onError when unavailable). */
export function copySidebarText(text: string, what: string, onError: (message: string) => void): void {
  const failed = () => onError(`Could not copy the ${what}: the clipboard is not available.`);
  if (typeof navigator === "undefined" || !navigator.clipboard) {
    failed();
    return;
  }
  navigator.clipboard.writeText(text).then(
    () => {
      toastManager.add({ type: "success", title: copyToastTitle(what), description: text });
    },
    failed,
  );
}

/** v1 checkThreadOperations (Sidebar.tsx:678-688, 1834-1842 @ 916b5ccc1b2) before a pinned reorder: every remote pin
 * it writes must be one this host forwards (host_status remoteMoreThreadCommands), else nothing is written and the
 * person is told, so a drag across machines never half-applies (review P2 of S4). */
export function pinnedReorderAllowed(
  client: Partial<Pick<HostClient, "remoteMoreThreadCommands">> | null,
  machines: ReadonlyArray<{ readonly nodeId: string } | null | undefined>,
): boolean {
  if (!machines.some(Boolean) || client?.remoteMoreThreadCommands?.() === true) return true;
  toastManager.add({ type: "error", title: webT("sidebar.threadActionUnavailable.title"), description: webT("sidebar.threadActionUnavailable.description") });
  return false;
}
