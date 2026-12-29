// Opening a sign-in page outside the app: the desktop app's OS browser and a plain browser's tab reserved during the
// click. Shared by the cloud sign-in gate (signInTab.ts) and MCP OAuth sign-in (settings/mcp/mcpOAuthClient.ts).

/** A tab opened during the tap, to be pointed at the sign-in page once the host answers. */
export interface ReservedTab {
  readonly closed: boolean;
  opener: unknown;
  readonly location: { replace(url: string): void };
  close(): void;
}

// Reserve a tab during the tap because mobile browsers block popups after an await. A null result
// triggers the fallback link. Using noopener here would return null even on success, so pointReservedTab
// clears the opener before navigating.
export function reserveBrowserTab(): ReservedTab | null {
  try {
    return (window.open("", "_blank") as ReservedTab | null) ?? null;
  } catch {
    return null;
  }
}

/** Points a reserved tab at url without an opener; false when there is no tab or the browser refused. */
export function pointReservedTab(tab: ReservedTab | null, url: string): boolean {
  if (tab === null || tab.closed) return false;
  try {
    tab.opener = null;
    tab.location.replace(url);
    return true;
  } catch {
    closeReservedTab(tab);
    return false;
  }
}

export function closeReservedTab(tab: ReservedTab | null): void {
  try {
    if (tab !== null && !tab.closed) tab.close();
  } catch {
    // A tab the person already closed or navigated away.
  }
}

/** GOAT 2 Desktop's preload bridge opens the system browser over IPC (localApi shell.openExternal), at any time. */
export function hasDesktopOpener(): boolean {
  return typeof window !== "undefined" && typeof (window as { goat2Desktop?: { openExternal?: unknown } }).goat2Desktop?.openExternal === "function";
}

// Never retry a desktop refusal through window.open. It uses the same OS opener, and a second
// OAuth start can replace the cookie needed by a tab that actually opened.
export async function openInDesktopBrowser(url: string): Promise<boolean> {
  const bridge = (window as { goat2Desktop?: { openExternal?: (url: string) => Promise<boolean> } }).goat2Desktop;
  if (typeof bridge?.openExternal !== "function") return false;
  try {
    return (await bridge.openExternal(url)) === true;
  } catch {
    return false;
  }
}
