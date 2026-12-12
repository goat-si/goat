// Opening the sign-in page from the cloud sign-in gate on phones and plain browsers (popup blockers) and in the desktop app.
import { openSafeExternalUrl, sanitizeExternalUrl } from "../settings/AccountSignInSheet.tsx";
import { closeReservedTab, hasDesktopOpener, openInDesktopBrowser, pointReservedTab, reserveBrowserTab } from "./browserTab.ts";
import { beginCloudSignIn, CloudSignInUnavailableError, type CloudAuthProvider } from "./cloudAccountClient.ts";

export { hasDesktopOpener, openInDesktopBrowser };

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
  const tab = usesOpener ? null : reserveBrowserTab();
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
      return pointReservedTab(tab, url) ? "opened" : "blocked";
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
