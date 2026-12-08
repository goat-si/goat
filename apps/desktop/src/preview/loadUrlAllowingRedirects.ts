// GOAT v1 apps/desktop/src/preview/loadUrlAllowingRedirects.ts:1-49 @ 916b5ccc1b2, adapted: effect/Predicate's
// hasProperty became an inline check; everything else unchanged.

interface NavigationDetails {
  readonly isMainFrame?: boolean;
  readonly isSameDocument?: boolean;
  readonly url?: string;
  readonly defaultPrevented?: boolean;
}

const ERR_ABORTED = -3;
const loads = new WeakMap<Electron.WebContents, number>();
const stopped = new WeakMap<Electron.WebContents, number>();

function normalizeNavHref(raw: string | undefined): string | null {
  if (typeof raw !== "string") return null;
  const trimmed = raw.trim();
  if (!trimmed) return null;
  try {
    return new URL(trimmed).href;
  } catch {
    return trimmed;
  }
}

function isErrAborted(error: unknown): boolean {
  if (typeof error !== "object" || error === null) return false;
  if ("errno" in error && error.errno === ERR_ABORTED) return true;
  if ("code" in error && error.code === "ERR_ABORTED") return true;
  return false;
}

function isMainFrameCrossDocument(
  details: NavigationDetails | undefined,
  legacyIsInPlace?: boolean,
  legacyIsMainFrame?: boolean,
): boolean {
  const isMainFrame =
    typeof details?.isMainFrame === "boolean" ? details.isMainFrame : legacyIsMainFrame === true;
  const isSameDocument =
    typeof details?.isSameDocument === "boolean" ? details.isSameDocument : legacyIsInPlace === true;
  return isMainFrame && !isSameDocument;
}

/** Stops the current load; its ERR_ABORTED is then the person's Stop, not a failed navigation. */
export function stopLoad(wc: Electron.WebContents) {
  stopped.set(wc, loads.get(wc) ?? 0);
  wc.stop();
}

/**
 * Loads a URL, settling as success when the page itself redirected the main frame away (via
 * unblocked HTTP redirect, unblocked `will-navigate`, client-side JS / meta-refresh
 * `did-start-navigation` after this load started, or an immediate post-commit redirect).
 * ERR_ABORTED from security-blocked redirects (`event.preventDefault()`), blocked unloads
 * (`will-prevent-unload`), or a newer navigate() replacing this load all stay failures.
 * A load stopLoad() ended settles as success, as upstream's navigate does.
 */
export function loadUrlAllowingRedirects(wc: Electron.WebContents, url: string): Promise<void> {
  const load = (loads.get(wc) ?? 0) + 1;
  loads.set(wc, load);
  const requestedHref = normalizeNavHref(url);
  let redirected = false;
  // Record `will-redirect` / `will-navigate` event objects and inspect `defaultPrevented` only
  // when `loadURL` rejects, so security guards registered before OR after us are always honored.
  const pendingRedirectEvents: NavigationDetails[] = [];
  let sawStartForThisLoad = false;
  let committedMainFrame = false;
  let unloadPrevented = false;
  const onWillRedirect = (
    details: NavigationDetails,
    _legacyUrl?: string,
    legacyIsInPlace?: boolean,
    legacyIsMainFrame?: boolean,
  ) => {
    if (!sawStartForThisLoad) return;
    if (isMainFrameCrossDocument(details, legacyIsInPlace, legacyIsMainFrame)) {
      pendingRedirectEvents.push(details);
    }
  };
  const onDidRedirect = (
    details: NavigationDetails,
    _legacyUrl?: string,
    legacyIsInPlace?: boolean,
    legacyIsMainFrame?: boolean,
  ) => {
    if (!sawStartForThisLoad) return;
    if (isMainFrameCrossDocument(details, legacyIsInPlace, legacyIsMainFrame)) redirected = true;
  };
  const onStartNavigation = (
    details: NavigationDetails,
    legacyUrl?: string,
    legacyIsInPlace?: boolean,
    legacyIsMainFrame?: boolean,
  ) => {
    if (!isMainFrameCrossDocument(details, legacyIsInPlace, legacyIsMainFrame)) return;
    if (sawStartForThisLoad) {
      redirected = true;
      return;
    }
    const eventHref = normalizeNavHref(typeof details?.url === "string" ? details.url : legacyUrl);
    if (requestedHref === null || eventHref === null || eventHref === requestedHref) {
      sawStartForThisLoad = true;
    }
  };
  const onDidNavigate = () => {
    if (sawStartForThisLoad) committedMainFrame = true;
  };
  const onPreventUnload = () => {
    unloadPrevented = true;
  };
  wc.on("will-navigate", onWillRedirect);
  wc.on("will-redirect", onWillRedirect);
  wc.on("did-redirect-navigation", onDidRedirect);
  wc.on("did-start-navigation", onStartNavigation);
  wc.on("did-navigate", onDidNavigate);
  wc.on("will-prevent-unload", onPreventUnload);
  const detach = () => {
    wc.off("will-navigate", onWillRedirect);
    wc.off("will-redirect", onWillRedirect);
    wc.off("did-redirect-navigation", onDidRedirect);
    wc.off("did-start-navigation", onStartNavigation);
    wc.off("did-navigate", onDidNavigate);
    wc.off("will-prevent-unload", onPreventUnload);
  };
  let loadPromise: Promise<void>;
  try {
    loadPromise = wc.loadURL(url);
  } catch (error) {
    detach();
    return Promise.reject(error);
  }
  return loadPromise.then(detach, (error: unknown) => {
    detach();
    const aborted = isErrAborted(error);
    const hasBlockedRedirect = pendingRedirectEvents.some((ev) => ev.defaultPrevented === true);
    const hasAllowedWillRedirect =
      !hasBlockedRedirect && pendingRedirectEvents.some((ev) => ev.defaultPrevented !== true);
    const settled = redirected || hasAllowedWillRedirect || committedMainFrame || stopped.get(wc) === load;
    if (aborted && settled && !hasBlockedRedirect && !unloadPrevented && loads.get(wc) === load) return;
    throw error;
  });
}
