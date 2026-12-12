// Opening the sign-in page from the cloud sign-in gate on phones and plain browsers (popup blockers) and in the desktop app.
import { openSafeExternalUrl, sanitizeExternalUrl } from "../settings/AccountSignInSheet.tsx";
import { beginCloudSignIn, CloudSignInUnavailableError, type CloudAuthProvider } from "./cloudAccountClient.ts";

/** A tab opened during the tap, to be pointed at the sign-in page once the host answers. */
interface ReservedTab {
  readonly closed: boolean;
  opener: unknown;
  readonly location: { replace(url: string): void };
  close(): void;
}

/**
 * Phone browsers (iOS Safari, Android Chrome, in-app WebViews) open a new tab only while the tap is being handled; a
 * window.open after the host's answer arrives is dropped by the popup blocker. So a plain browser opens a blank tab in
 * the tap itself. null: the browser refused it, and the waiting state's link takes over.
 */
function reserveSignInTab(): ReservedTab | null {
  try {
    return (window.open("", "_blank") as ReservedTab | null) ?? null;
  } catch {
    return null;
  }
}

function closeReservedTab(tab: ReservedTab | null): void {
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

/**
 * Opens url in the OS browser through the desktop bridge and says whether the OS took it. A refusal is reported, never
 * retried through window.open: in the desktop app that lands on the same OS opener, and when the first launch did open a
 * tab, a second /v1/oauth/<provider>/start replaces the sign-in cookie the first tab needs.
 */
export async function openInDesktopBrowser(url: string): Promise<boolean> {
  const bridge = (window as { goat2Desktop?: { openExternal?: (url: string) => Promise<boolean> } }).goat2Desktop;
  if (typeof bridge?.openExternal !== "function") return false;
  try {
    return (await bridge.openExternal(url)) === true;
  } catch {
    return false;
  }
}

/**
 * How starting sign-in ended: the page opened (or no page to open), the browser blocked the tab or the desktop app could
 * not open the OS browser (the waiting state says so and offers the link), no host to ask, or the start failed (the
 * account store holds the error).
 */
export type SignInStart = "opened" | "blocked" | "unavailable" | "failed";

/** Call from the tap handler itself: a plain browser's tab is reserved synchronously, before any await. */
export function startSignInFromTap(provider: CloudAuthProvider, onOpenExternalUrl?: (url: string) => void): Promise<SignInStart> {
  // The desktop app (and an embedder's hook) opens the system browser over IPC at any time; only a plain browser needs
  // the tab now.
  const usesDesktop = onOpenExternalUrl === undefined && hasDesktopOpener();
  const usesOpener = onOpenExternalUrl !== undefined || usesDesktop;
  const tab = usesOpener ? null : reserveSignInTab();
  return beginCloudSignIn(provider).then(
    (flow): SignInStart | Promise<SignInStart> => {
      const url = flow?.verificationUrl ? sanitizeExternalUrl(flow.verificationUrl) : null;
      if (url === null) {
        closeReservedTab(tab);
        return "opened";
      }
      if (usesDesktop) {
        return openInDesktopBrowser(url).then((opened): SignInStart => (opened ? "opened" : "blocked"));
      }
      if (usesOpener) {
        openSafeExternalUrl(url, onOpenExternalUrl);
        return "opened";
      }
      if (tab !== null && !tab.closed) {
        try {
          tab.opener = null;
          tab.location.replace(url);
          return "opened";
        } catch {
          closeReservedTab(tab);
        }
      }
      return "blocked";
    },
    (err: unknown): SignInStart => {
      closeReservedTab(tab);
      return err instanceof CloudSignInUnavailableError ? "unavailable" : "failed";
    },
  );
}

/**
 * Opens the sign-in page again from the waiting state's Open sign-in page button and says whether it opened, so a
 * popup-blocked notice can clear (or stay). Same openers as startSignInFromTap: an embedder's hook (taken as opened),
 * the desktop app's OS opener (its answer), or a plain browser's tab reserved inside the tap (null: blocked again).
 * Call from the tap handler itself.
 */
export function reopenSignInPageFromTap(url: string, onOpenExternalUrl?: (url: string) => void): Promise<boolean> {
  const safeUrl = sanitizeExternalUrl(url);
  if (safeUrl === null) return Promise.resolve(false);
  if (onOpenExternalUrl !== undefined) {
    onOpenExternalUrl(safeUrl);
    return Promise.resolve(true);
  }
  if (hasDesktopOpener()) return openInDesktopBrowser(safeUrl);
  const tab = reserveSignInTab();
  if (tab === null || tab.closed) return Promise.resolve(false);
  try {
    tab.opener = null;
    tab.location.replace(safeUrl);
    return Promise.resolve(true);
  } catch {
    closeReservedTab(tab);
    return Promise.resolve(false);
  }
}
