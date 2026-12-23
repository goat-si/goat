// GOAT v1 apps/desktop/src/preview/loadUrlAllowingRedirects.ts:1-49 @ 916b5ccc1b2, adapted: effect/Predicate's
// hasProperty became an inline check; everything else unchanged.

interface NavigationDetails {
  readonly isMainFrame?: boolean;
  readonly isSameDocument?: boolean;
  readonly url?: string;
  readonly defaultPrevented?: boolean;
}

const ERR_ABORTED = -3;
/** Time kept back before the caller's deadline so a navigation's answer still reaches the host in time. */
const NAVIGATION_REPLY_RESERVE_MS = 250;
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
 *
 * With a deadline (the caller's, on `now`'s clock) the wait never outlives it: loadURL() answers on the page's load
 * event, which a slow single-page app with a pending request may not fire for minutes. Shortly before the deadline a
 * load whose main-frame document committed settles as landed (it keeps loading its subresources), and a load that
 * never committed is stopped and rejects, so the tab is never left mid-navigation with a step that never answers.
 */
export function loadUrlAllowingRedirects(
  wc: Electron.WebContents,
  url: string,
  deadlineAt?: number,
  now: () => number = () => performance.now(),
): Promise<void> {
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
  const loaded = loadPromise.then(detach, (error: unknown) => {
    detach();
    const aborted = isErrAborted(error);
    const hasBlockedRedirect = pendingRedirectEvents.some((ev) => ev.defaultPrevented === true);
    const hasAllowedWillRedirect =
      !hasBlockedRedirect && pendingRedirectEvents.some((ev) => ev.defaultPrevented !== true);
    const settled = redirected || hasAllowedWillRedirect || committedMainFrame || stopped.get(wc) === load;
    if (aborted && settled && !hasBlockedRedirect && !unloadPrevented && loads.get(wc) === load) return;
    throw error;
  });
  if (deadlineAt === undefined) return loaded;
  return new Promise<void>((resolve, reject) => {
    let done = false;
    const finish = (settle: () => void) => {
      if (done) return;
      done = true;
      clearTimeout(timer);
      settle();
    };
    const timer = setTimeout(() => {
      if (done) return;
      detach();
      // The load keeps running (or is stopped below); its own answer is no longer awaited.
      loaded.catch(() => undefined);
      if (committedMainFrame && loads.get(wc) === load) {
        finish(resolve);
        return;
      }
      if (loads.get(wc) === load) {
        try {
          stopLoad(wc);
        } catch {
          // destroyed webContents: nothing left to stop
        }
      }
      finish(() => reject(new Error(`navigation did not commit before the deadline: ${url}`)));
    }, Math.max(0, deadlineAt - now() - NAVIGATION_REPLY_RESERVE_MS));
    loaded.then(
      () => finish(resolve),
      (error: unknown) => finish(() => reject(error)),
    );
  });
}

const HISTORY_NAV_WAIT_MS = 5_000;
/** How long a page's refusal to leave is held before it is reported (onPreventUnload below). */
const UNLOAD_REFUSAL_SETTLE_MS = 100;

/**
 * Reloads the guest itself (`wc.reload()` / `wc.reloadIgnoringCache()`) and waits for the reload's commit
 * (`did-navigate` or a main-frame `did-fail-load`) within the bounded deadline. A CDP `Page.reload` sent to a
 * <webview> guest reloads the embedding window instead and destroys the guest (Electron 45 probe), so an agent reload
 * goes through here. Like navigateHistoryAndWait, a timeout or a destroyed guest rejects with a regular Error.
 */
export function reloadAndWait(
  wc: Electron.WebContents,
  ignoreCache: boolean,
  deadlineAt?: number,
  now: () => number = () => Date.now(),
): Promise<void> {
  const remaining = deadlineAt !== undefined ? Math.max(0, deadlineAt - now()) : HISTORY_NAV_WAIT_MS;
  const timeoutMs = Math.min(HISTORY_NAV_WAIT_MS, Math.max(50, remaining));
  return new Promise<void>((resolve, reject) => {
    let settled = false;
    const finish = (fn: () => void) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      detach();
      fn();
    };
    const onNavigate = () => finish(resolve);
    const onFail = (_event: unknown, code: number, _desc: string, _url: string, isMainFrame?: boolean) => {
      if (isMainFrame === false || code === ERR_ABORTED) return;
      finish(resolve);
    };
    const onDestroyed = () => finish(() => reject(new Error("reload aborted: webContents destroyed")));
    const detach = () => {
      try {
        wc.off("did-navigate", onNavigate);
        wc.off("did-fail-load", onFail as never);
        wc.off("destroyed", onDestroyed);
      } catch {
        // destroyed webContents
      }
    };
    wc.on("did-navigate", onNavigate);
    wc.on("did-fail-load", onFail as never);
    wc.on("destroyed", onDestroyed);
    const timer = setTimeout(() => finish(() => reject(new Error(`reload did not commit within ${timeoutMs}ms`))), timeoutMs);
    try {
      if (ignoreCache) wc.reloadIgnoringCache();
      else wc.reload();
    } catch (error) {
      finish(() => reject(error));
    }
  });
}

/**
 * Triggers Chromium history navigation (`goBack` / `goForward`) and waits for the navigation commit
 * (`did-navigate`, `did-navigate-in-page`, or main-frame `did-fail-load`) within the bounded deadline. The listeners
 * are on before the navigation starts, so a commit in the same turn is not missed.
 * A page that keeps its document (`will-prevent-unload` nobody overrode), a timeout or premature destruction rejects with a regular Error (never `DispatchExpiredError`) so
 * callers record an honest `unknown` / `unverifiable` outcome after dispatch.
 */
export function navigateHistoryAndWait(
  wc: Electron.WebContents,
  direction: "back" | "forward",
  deadlineAt?: number,
  now: () => number = () => Date.now(),
): Promise<void> {
  const can = direction === "back" ? wc.navigationHistory.canGoBack() : wc.navigationHistory.canGoForward();
  if (!can) return Promise.resolve();
  const remaining = deadlineAt !== undefined ? Math.max(0, deadlineAt - now()) : HISTORY_NAV_WAIT_MS;
  const timeoutMs = Math.min(HISTORY_NAV_WAIT_MS, Math.max(50, remaining));
  return new Promise<void>((resolve, reject) => {
    let settled = false;
    const finish = (fn: () => void) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      detach();
      fn();
    };
    const onNavigate = () => finish(resolve);
    const onInPage = (_event: unknown, _url?: string, isMainFrame?: boolean) => {
      if (isMainFrame === false) return;
      finish(resolve);
    };
    const onFail = (_event: unknown, code: number, _desc: string, _url: string, isMainFrame?: boolean) => {
      if (isMainFrame === false || code === ERR_ABORTED) return;
      finish(resolve);
    };
    // Electron emits it while the page's beforeunload handler asks to stay. Another listener may leave anyway
    // with preventDefault() (BrowserJavaScriptDialogs.ts), so the answer is read once every listener ran. It is held
    // until the renderer's own "stay" has reached Chromium, which no event reports: that reply cancels whatever
    // navigation is pending by then, so a retry started sooner is lost (Electron 45 probe under load).
    const onPreventUnload = (event?: { readonly defaultPrevented?: boolean }) => {
      setTimeout(() => {
        if (event?.defaultPrevented === true) return;
        finish(() => reject(new Error(`history ${direction} blocked: the page's beforeunload kept it open`)));
      }, UNLOAD_REFUSAL_SETTLE_MS);
    };
    const onDestroyed = () => finish(() => reject(new Error(`history ${direction} aborted: webContents destroyed`)));
    const detach = () => {
      try {
        wc.off("did-navigate", onNavigate);
        wc.off("did-navigate-in-page", onInPage as never);
        wc.off("will-prevent-unload", onPreventUnload);
        wc.off("did-fail-load", onFail as never);
        wc.off("destroyed", onDestroyed);
      } catch {
        // destroyed webContents
      }
    };
    wc.on("did-navigate", onNavigate);
    wc.on("did-navigate-in-page", onInPage as never);
    wc.on("will-prevent-unload", onPreventUnload);
    wc.on("did-fail-load", onFail as never);
    wc.on("destroyed", onDestroyed);
    const timer = setTimeout(
      () => finish(() => reject(new Error(`history ${direction} did not commit within ${timeoutMs}ms`))),
      timeoutMs,
    );
    try {
      if (direction === "back") wc.navigationHistory.goBack();
      else wc.navigationHistory.goForward();
    } catch (error) {
      finish(() => reject(error));
    }
  });
}
