// Context-scoped connection-time egress enforcement for @goat2/browser-helper.
// Combines:
// 1. Per-context SOCKS5 policy proxy (default-denying loopback unless the context has an active
//    agent-authorized loopback document or in-flight loopback navigation).
// 2. CDP Fetch.enable on every page (including popups and cross-origin OOPIFs) so every HTTP/HTTPS
//    request AND every 3xx redirect hop is checked against its exact initiating frame and previous
//    hop URL before Chromium connects.
// 3. Context-wide init-script WebSocket origin guard + context.routeWebSocket covering all pages,
//    popups, and child frames using each frame's own origin (never substituting the top frame).
import type { Browser, BrowserContext, CDPSession, Frame, Page } from "playwright-core";
import {
  isAllowedEgressHost,
  isAllowedNavigationUrl,
  isAllowedSubrequest,
  isExplicitLoopbackHost,
  startEgressPolicyProxy,
  type EgressPolicyProxy,
} from "./egressPolicy.ts";

const MAX_TRACKED_REQUEST_URLS = 512;

interface FrameTreeEntry {
  readonly frame: { readonly id: string; readonly parentId?: string; readonly url?: string };
  readonly childFrames?: ReadonlyArray<FrameTreeEntry>;
}

interface FetchPausedEvent {
  readonly requestId: string;
  readonly request: { readonly url: string };
  readonly frameId: string;
  readonly resourceType?: string;
  readonly redirectedRequestId?: string;
  readonly networkId?: string;
}

interface FrameNavigatedEvent {
  readonly frame: { readonly id: string; readonly parentId?: string; readonly url?: string };
}

interface FrameAttachedEvent {
  readonly frameId: string;
  readonly parentFrameId: string;
}

function sendCdp<A>(session: CDPSession, method: string, params?: Record<string, unknown>): Promise<A> {
  const send = session.send.bind(session) as (m: string, p?: Record<string, unknown>) => Promise<unknown>;
  return send(method, params) as Promise<A>;
}

function extractExplicitLoopbackPort(rawUrl: string): number | null {
  try {
    const parsed = new URL(rawUrl);
    if (parsed.protocol !== "http:" && parsed.protocol !== "https:") return null;
    if (!isExplicitLoopbackHost(parsed.hostname)) return null;
    if (parsed.port) {
      const p = Number.parseInt(parsed.port, 10);
      return Number.isFinite(p) && p > 0 && p <= 65535 ? p : null;
    }
    return parsed.protocol === "https:" ? 443 : 80;
  } catch {
    return null;
  }
}

function originOfUrl(rawUrl: string): string | null {
  try {
    const parsed = new URL(rawUrl);
    if (parsed.protocol !== "http:" && parsed.protocol !== "https:") return null;
    return parsed.origin;
  } catch {
    return null;
  }
}

/**
 * Injected via context.addInitScript into every frame (main frame, child iframes, data:/about:blank
 * frames, OOPIFs, and window.open popups) before page JS executes. Captures native constructors and
 * evaluates each frame's own location.href (never top frame) on WebSocket construction.
 */
function installFrameWebSocketOriginGuard(allowLoopback: boolean): void {
  const OrigWebSocket = globalThis.WebSocket;
  const OrigURL = globalThis.URL;
  const OrigDOMException = globalThis.DOMException;
  const reflectConstruct = Reflect.construct;
  const locationHrefGetter = Object.getOwnPropertyDescriptor(Location.prototype, "href")?.get;

  const currentHref = (): string => {
    try {
      return locationHrefGetter ? String(locationHrefGetter.call(globalThis.location)) : String(globalThis.location.href);
    } catch {
      return "";
    }
  };

  const isLoopbackHost = (hostname: string): boolean => {
    const h = hostname.toLowerCase().replace(/^\[|\]$/g, "").replace(/\.$/, "");
    return (
      h === "localhost" ||
      h.endsWith(".localhost") ||
      h === "::1" ||
      h === "0:0:0:0:0:0:0:1" ||
      h === "0.0.0.0" ||
      h === "::" ||
      /^127\./.test(h)
    );
  };

  const isMetadataOrPrivateLiteral = (hostname: string): boolean => {
    const h = hostname.toLowerCase().replace(/^\[|\]$/g, "").replace(/\.$/, "");
    if (
      h === "metadata" ||
      h === "metadata.google.internal" ||
      h === "metadata.goog" ||
      h === "instance-data" ||
      h === "instance-data.ec2.internal"
    ) {
      return true;
    }
    return /^169\.254\./.test(h) || /^10\./.test(h) || /^192\.168\./.test(h) || /^172\.(1[6-9]|2\d|3[01])\./.test(h);
  };

  const isFrameLoopback = (): boolean => {
    try {
      const parsed = new OrigURL(currentHref());
      if (parsed.protocol !== "http:" && parsed.protocol !== "https:") return false;
      return isLoopbackHost(parsed.hostname);
    } catch {
      return false;
    }
  };

  const GuardedWebSocket = new Proxy(OrigWebSocket, {
    construct(target, args, newTarget) {
      const rawUrl = String(args[0] ?? "");
      let parsedTarget: URL;
      try {
        parsedTarget = new OrigURL(rawUrl, currentHref() || undefined);
      } catch {
        throw new OrigDOMException("Invalid WebSocket URL blocked by egress policy", "SecurityError");
      }
      if (parsedTarget.protocol !== "ws:" && parsedTarget.protocol !== "wss:") {
        throw new OrigDOMException("Unsupported WebSocket scheme blocked by egress policy", "SecurityError");
      }
      if (isMetadataOrPrivateLiteral(parsedTarget.hostname)) {
        throw new OrigDOMException("WebSocket destination blocked by egress policy", "SecurityError");
      }
      if (isLoopbackHost(parsedTarget.hostname)) {
        if (!allowLoopback || !isFrameLoopback()) {
          throw new OrigDOMException("WebSocket to loopback blocked by egress policy", "SecurityError");
        }
      }
      return reflectConstruct(target, args, newTarget);
    },
  });

  try {
    Object.defineProperty(globalThis, "WebSocket", {
      value: GuardedWebSocket,
      writable: false,
      configurable: false,
    });
  } catch {
    // Ignore if already frozen in this frame.
  }
}

export function isSameProcessFrameCdpError(err: unknown): boolean {
  const msg = err instanceof Error ? err.message : String(err);
  return /does not have a separate CDP session|not.*out-of-process|same-process|frame.*detached|target closed/i.test(
    msg,
  );
}

export interface GuardedContextHandle {
  readonly context: BrowserContext;
  readonly agentNavPages: WeakSet<Page>;
  beginAgentNavigation(page: Page, targetUrl?: string): () => void;
  attachPageGuard(page: Page): Promise<void>;
  createHelperPage(): Promise<Page>;
  close(): Promise<void>;
}

export async function createGuardedPlaywrightContext(
  browser: Browser,
  options: {
    readonly viewport: { readonly width: number; readonly height: number };
    readonly allowLoopback: boolean;
    readonly onPopupPage?: (popup: Page, opener?: Page | null) => void;
  },
): Promise<GuardedContextHandle> {
  const { allowLoopback, onPopupPage } = options;
  const agentNavPages = new WeakSet<Page>();
  const pagesWithLoopbackHistory = new WeakSet<Page>();
  const authorizedLoopbackPorts = new Set<number>();
  let inFlightLoopbackNavs = 0;
  const helperCreatedPages = new WeakSet<Page>();
  const inFlightHelperPages = new Set<Promise<void>>();
  let context: BrowserContext | null = null;

  const hasAuthorizedLoopbackInContext = (): boolean => {
    if (!allowLoopback) return false;
    if (inFlightLoopbackNavs > 0) return true;
    if (!context) return false;
    for (const page of context.pages()) {
      if (!page.isClosed() && extractExplicitLoopbackPort(page.url()) !== null) {
        return true;
      }
    }
    return false;
  };

  const ctxProxy: EgressPolicyProxy = await startEgressPolicyProxy({
    allowLoopback,
    authorizeLoopback: (_host, port) =>
      hasAuthorizedLoopbackInContext() && authorizedLoopbackPorts.has(port),
  });

  let closed = false;
  const closeProxy = async (): Promise<void> => {
    if (closed) return;
    closed = true;
    await ctxProxy.close().catch(() => undefined);
  };

  try {
    context = await browser.newContext({
      viewport: { ...options.viewport },
      proxy: { server: ctxProxy.proxyUrl, bypass: "<-loopback>" },
    });
  } catch (err) {
    await closeProxy();
    throw err;
  }
  const activeContext = context;
  const onDisconnected = (): void => {
    void closeProxy();
  };
  browser.on("disconnected", onDisconnected);

  await activeContext.addInitScript(installFrameWebSocketOriginGuard, allowLoopback);

  // Context-wide WebSocket interception covers all helper-created pages AND page-created popups.
  await activeContext.routeWebSocket("**/*", (ws) => {
    const rawUrl = ws.url();
    let parsed: URL;
    try {
      parsed = new URL(rawUrl);
    } catch {
      void ws.close({ code: 1008, reason: "blocked_by_egress_policy" });
      return;
    }
    if (
      (parsed.protocol !== "ws:" && parsed.protocol !== "wss:") ||
      !isAllowedEgressHost(parsed.hostname, { allowLoopback })
    ) {
      void ws.close({ code: 1008, reason: "blocked_by_egress_policy" });
      return;
    }
    if (isExplicitLoopbackHost(parsed.hostname)) {
      const wsPort = parsed.port ? Number.parseInt(parsed.port, 10) : parsed.protocol === "wss:" ? 443 : 80;
      if (!hasAuthorizedLoopbackInContext() || !authorizedLoopbackPorts.has(wsPort)) {
        void ws.close({ code: 1008, reason: "blocked_by_egress_policy" });
        return;
      }
    }
    ws.connectToServer();
  });

  const guardedPages = new WeakMap<Page, Promise<void>>();
  const guardedFrameOrigins = new WeakMap<Frame, string>();
  const attachingFrames = new WeakSet<Frame>();
  const recheckFrames = new WeakSet<Frame>();
  const frameSessions = new Map<Frame, CDPSession>();
  const frameIds = new Map<Frame, string>();
  const framesById = new Map<string, Frame>();
  const detachedFrameIds = new Set<string>();
  const attachingFrameIds = new Set<string>();
  let pendingFrameAttaches = 0;
  const detachedFrames = new WeakSet<Frame>();
  let guardClosed = false;
  const detachFrame = (frame: Frame): void => {
    guardedFrameOrigins.delete(frame);
    const id = frameIds.get(frame);
    frameIds.delete(frame);
    if (id && framesById.get(id) === frame) framesById.delete(id);
    const session = frameSessions.get(frame);
    frameSessions.delete(frame);
    if (session) void session.detach().catch(() => undefined);
  };

  const attachFetchToSession = async (
    cdp: CDPSession,
    page: Page,
    isMainSession: boolean,
  ): Promise<string> => {
    const frameUrls = new Map<string, { url: string; parentId?: string }>();
    let mainFrameId = "";
    const requestUrls = new Map<string, string>();

    const recordRequestUrl = (key: string, url: string): void => {
      if (requestUrls.size >= MAX_TRACKED_REQUEST_URLS) {
        const oldest = requestUrls.keys().next().value;
        if (oldest !== undefined) requestUrls.delete(oldest);
      }
      requestUrls.set(key, url);
    };

    // Never inherit parent URL for about:blank / about:srcdoc frames: fail closed so blank
    // child iframes cannot leverage a loopback parent's origin for HTTP fetch or subrequests.
    const resolveInitiatorForFrame = (frameId: string, resourceType?: string): string => {
      const entry = frameUrls.get(frameId);
      if (!entry) return "";
      const u = entry.url;
      if (!u || u === "about:blank" || u === "about:srcdoc") {
        // For an iframe's own initial Document navigation (e.g. <iframe src="/child">),
        // the embedding parent frame initiated the navigation; keep non-Document subrequests
        // (fetch/XHR/WebSocket) from blank/srcdoc frames strictly fail-closed.
        if (resourceType === "Document" && entry.parentId) {
          const parentEntry = frameUrls.get(entry.parentId);
          const pu = parentEntry?.url ?? "";
          if (pu && pu !== "about:blank" && pu !== "about:srcdoc") return pu;
        }
        return "";
      }
      return u;
    };

    const seedFrameTree = (node: FrameTreeEntry, parentId?: string): void => {
      const resolvedParent = node.frame.parentId ?? parentId;
      frameUrls.set(node.frame.id, {
        url: node.frame.url ?? "",
        ...(resolvedParent !== undefined ? { parentId: resolvedParent } : {}),
      });
      for (const child of node.childFrames ?? []) {
        seedFrameTree(child, node.frame.id);
      }
    };

    await sendCdp(cdp, "Page.enable", {});
    const tree = await sendCdp<{ frameTree?: FrameTreeEntry }>(cdp, "Page.getFrameTree", {});
    if (tree?.frameTree) {
      mainFrameId = tree.frameTree.frame.id;
      seedFrameTree(tree.frameTree);
      if (!isMainSession) attachingFrameIds.add(mainFrameId);
    }

    const onCdp = cdp.on.bind(cdp) as (event: string, listener: (payload: unknown) => void) => void;
    onCdp("Page.frameAttached", (raw) => {
      const ev = raw as FrameAttachedEvent;
      detachedFrameIds.delete(ev.frameId);
      if (!frameUrls.has(ev.frameId)) {
        frameUrls.set(ev.frameId, { url: "about:blank", parentId: ev.parentFrameId });
      }
    });
    onCdp("Page.frameNavigated", (raw) => {
      const ev = raw as FrameNavigatedEvent;
      const prev = frameUrls.get(ev.frame.id);
      const parentId = ev.frame.parentId ?? prev?.parentId;
      frameUrls.set(ev.frame.id, {
        url: ev.frame.url ?? "",
        ...(parentId ? { parentId } : {}),
      });
    });
    onCdp("Page.frameDetached", (raw) => {
      const ev = raw as { frameId: string };
      frameUrls.delete(ev.frameId);
      if (pendingFrameAttaches > 0 || attachingFrameIds.has(ev.frameId)) detachedFrameIds.add(ev.frameId);
      const frame = framesById.get(ev.frameId);
      if (frame) { detachedFrames.add(frame); detachFrame(frame); }
    });

    onCdp("Fetch.requestPaused", (raw) => {
      const ev = raw as FetchPausedEvent;
      const targetUrl = ev.request.url;
      const netKey = ev.networkId ?? ev.requestId;
      const prevHopUrl =
        ev.redirectedRequestId !== undefined
          ? requestUrls.get(netKey) ?? requestUrls.get(ev.redirectedRequestId) ?? ""
          : requestUrls.get(netKey);
      const isRedirect = ev.redirectedRequestId !== undefined || prevHopUrl !== undefined;

      let allowed: boolean;
      if (isRedirect) {
        // Every 3xx redirect hop is validated against its immediate previous hop URL so a
        // non-loopback origin (or external bounce) can never redirect into loopback or metadata.
        allowed = isAllowedSubrequest(targetUrl, prevHopUrl ?? "", { allowLoopback });
      } else {
        const isMainDoc = isMainSession && ev.resourceType === "Document" && ev.frameId === mainFrameId;
        if (isMainDoc && agentNavPages.has(page)) {
          allowed = isAllowedNavigationUrl(targetUrl, { allowLoopback });
        } else {
          const initiator = resolveInitiatorForFrame(ev.frameId, ev.resourceType);
          allowed = isAllowedSubrequest(targetUrl, initiator, { allowLoopback });
        }
      }

      if (!allowed) {
        void sendCdp(cdp, "Fetch.failRequest", {
          requestId: ev.requestId,
          errorReason: "BlockedByClient",
        }).catch(() => undefined);
        return;
      }

      const loopbackPort = extractExplicitLoopbackPort(targetUrl);
      if (loopbackPort !== null) {
        authorizedLoopbackPorts.add(loopbackPort);
      }
      recordRequestUrl(netKey, targetUrl);
      recordRequestUrl(ev.requestId, targetUrl);
      void sendCdp(cdp, "Fetch.continueRequest", { requestId: ev.requestId }).catch(() => undefined);
    });

    try {
      await sendCdp(cdp, "Fetch.enable", { patterns: [{ urlPattern: "*", requestStage: "Request" }] });
    } catch (error) {
      attachingFrameIds.delete(mainFrameId);
      detachedFrameIds.delete(mainFrameId);
      throw error;
    }
    return mainFrameId;
  };

  const attachFrameGuardIfOopif = async (page: Page, frame: Frame): Promise<void> => {
    if (guardClosed || detachedFrames.has(frame) || frame === page.mainFrame() || page.isClosed()) return;
    if (attachingFrames.has(frame)) {
      recheckFrames.add(frame);
      return;
    }
    attachingFrames.add(frame);
    pendingFrameAttaches += 1;
    try {
      for (;;) {
        recheckFrames.delete(frame);
        if (guardClosed || detachedFrames.has(frame) || page.isClosed()) return;
        const frameOrigin = originOfUrl(frame.url());
        const mainOrigin = originOfUrl(page.mainFrame().url());
        // Same-process frames (matching origin, data:, about:blank) are already intercepted by the
        // page's Fetch.enable session; only genuinely cross-origin frames may spawn an OOPIF.
        if (frameOrigin === null || frameOrigin === mainOrigin) {
          detachFrame(frame);
          if (!recheckFrames.has(frame)) return;
          continue;
        }
        if (guardedFrameOrigins.get(frame) === frameOrigin) {
          if (!recheckFrames.has(frame)) return;
          continue;
        }
        try {
          detachFrame(frame);
          const frameCdp = await activeContext.newCDPSession(frame);
          if (guardClosed || detachedFrames.has(frame) || page.isClosed()) {
            await frameCdp.detach().catch(() => undefined);
            return;
          }
          frameSessions.set(frame, frameCdp);
          let frameId: string;
          try {
            frameId = await attachFetchToSession(frameCdp, page, false);
          } catch (err) {
            detachFrame(frame);
            throw err;
          }
          attachingFrameIds.delete(frameId);
          if (guardClosed || detachedFrames.has(frame) || detachedFrameIds.has(frameId) || page.isClosed()) {
            detachedFrameIds.delete(frameId);
            detachFrame(frame);
            return;
          } else if (originOfUrl(frame.url()) === frameOrigin) {
            if (frameId) { frameIds.set(frame, frameId); framesById.set(frameId, frame); }
            guardedFrameOrigins.set(frame, frameOrigin);
          } else {
            detachFrame(frame);
            recheckFrames.add(frame);
          }
        } catch (err) {
          guardedFrameOrigins.delete(frame);
          // Playwright reports same-process frames (e.g. same-site different port) as not having
          // a separate CDP session; they are already covered by the page's Fetch.enable session
          // and leaving guardedFrameOrigins clear ensures a later OOPIF navigation re-attaches.
          if (!isSameProcessFrameCdpError(err)) {
            // Fail closed if a real OOPIF guard cannot be installed.
            await page.close().catch(() => undefined);
            return;
          }
        }
        if (!recheckFrames.has(frame)) return;
      }
    } finally {
      pendingFrameAttaches -= 1;
      if (pendingFrameAttaches === 0) detachedFrameIds.clear();
      attachingFrames.delete(frame);
      recheckFrames.delete(frame);
    }
  };

  const attachPageGuard = (page: Page, isPopup: boolean): Promise<void> => {
    const existing = guardedPages.get(page);
    if (existing) {
      return isPopup ? existing.catch(() => undefined) : existing;
    }
    if (page.isClosed()) return Promise.resolve();
    const setupPromise = (async () => {
      try {
        const pageCdp = await activeContext.newCDPSession(page);
        await attachFetchToSession(pageCdp, page, true);
      } catch (err) {
        // Fail closed: never leave an unguarded page or popup running.
        await page.close().catch(() => undefined);
        throw err;
      }
      page.on("frameattached", (frame) => {
        void attachFrameGuardIfOopif(page, frame);
      });
      page.on("framenavigated", (frame) => {
        void attachFrameGuardIfOopif(page, frame);
      });
      page.on("framedetached", (frame) => {
        detachedFrames.add(frame);
        detachFrame(frame);
      });
    })();
    // Prevent unhandled rejection when only the context 'page' listener observes a popup failure.
    void setupPromise.catch(() => undefined);
    guardedPages.set(page, setupPromise);
    return isPopup ? setupPromise.catch(() => undefined) : setupPromise;
  };

  // Automatically guard page-created popups (window.open / target="_blank"); closes popup on failure.
  // Distinguishes helper-created pages via exact object identity + opener() check (no counter race).
  activeContext.on("page", (popup) => {
    const guardPromise = attachPageGuard(popup, true);
    void (async () => {
      const opener = typeof popup.opener === "function" ? await popup.opener().catch(() => null) : null;
      if (opener === null && inFlightHelperPages.size > 0) {
        await Promise.all([...inFlightHelperPages]);
      }
      if (helperCreatedPages.has(popup)) return;
      await guardPromise;
      if (!guardClosed && !popup.isClosed()) {
        try {
          onPopupPage?.(popup, opener);
        } catch {
          // Popup observer failure must never leave guard listeners broken.
        }
      }
    })();
  });

  return {
    context: activeContext,
    agentNavPages,
    async createHelperPage() {
      let settled: () => void = () => undefined;
      const inflight = new Promise<void>((resolve) => {
        settled = resolve;
      });
      inFlightHelperPages.add(inflight);
      let page: Page;
      try {
        page = await activeContext.newPage();
        helperCreatedPages.add(page);
      } finally {
        inFlightHelperPages.delete(inflight);
        settled();
      }
      await attachPageGuard(page, false);
      return page;
    },
    beginAgentNavigation(page, targetUrl) {
      agentNavPages.add(page);
      const loopbackPort = targetUrl !== undefined ? extractExplicitLoopbackPort(targetUrl) : null;
      const isLoopbackTarget =
        targetUrl !== undefined ? loopbackPort !== null : pagesWithLoopbackHistory.has(page);
      if (loopbackPort !== null) {
        authorizedLoopbackPorts.add(loopbackPort);
      }
      if (isLoopbackTarget) {
        pagesWithLoopbackHistory.add(page);
        inFlightLoopbackNavs += 1;
      }
      let ended = false;
      return () => {
        if (ended) return;
        ended = true;
        agentNavPages.delete(page);
        if (isLoopbackTarget) {
          inFlightLoopbackNavs = Math.max(0, inFlightLoopbackNavs - 1);
        }
      };
    },
    attachPageGuard: (page) => attachPageGuard(page, false),
    async close() {
      guardClosed = true;
      browser.off("disconnected", onDisconnected);
      for (const frame of frameSessions.keys()) detachFrame(frame);
      detachedFrameIds.clear();
      attachingFrameIds.clear();
      try {
        await activeContext.close();
      } finally {
        await closeProxy();
      }
    },
  };
}
