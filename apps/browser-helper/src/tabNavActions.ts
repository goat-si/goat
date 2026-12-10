import { runPageNavWithAbort } from "./abortUtils.ts";
import { isAllowedNavigationUrl } from "./egressPolicy.ts";
import type { ScreenTabOutcome } from "./observation.ts";
import { dispatchedOk, refused, type LiveTabHandle } from "./tabActions.ts";
import { maybeEmitTabFavicon } from "./tabFavicon.ts";
import { readMainFrameLoaderId } from "./tabGuards.ts";

export interface TabNavigationOpInput {
  readonly tab: LiveTabHandle;
  readonly op: "navigate" | "history" | "reload";
  readonly requestId: string;
  readonly request: Readonly<Record<string, unknown>>;
  readonly deadline: number;
  readonly monotonicNow: () => number;
  readonly allowLoopbackEgress?: boolean;
  readonly signal?: AbortSignal;
  readonly expired: () => boolean;
  readonly cancelled: () => boolean;
}

function remainingMs(deadline: number, monotonicNow: () => number): number {
  return Math.max(0, deadline - monotonicNow());
}

/** Executes abort-aware navigation ops (navigate, history, reload) against a live tab handle. */
export async function executeTabNavigationOp(input: TabNavigationOpInput): Promise<ScreenTabOutcome> {
  const { tab, op, requestId, request, deadline, monotonicNow, allowLoopbackEgress, signal, expired, cancelled } = input;
  switch (op) {
    case "navigate": {
      const url = request["url"];
      if (typeof url !== "string" || !isAllowedNavigationUrl(url, { allowLoopback: allowLoopbackEgress ?? true })) {
        return refused("params_not_allowed");
      }
      if (expired()) return refused("expired");
      const beforeUrl = tab.page.url();
      const beforeLoaderId = await readMainFrameLoaderId(tab.page);
      if (expired()) return refused("expired");
      tab.setNavState("loading");
      try {
        await runPageNavWithAbort(tab.page, () => tab.page.goto(url, remainingMs(deadline, monotonicNow), signal), signal);
        if (cancelled()) {
          tab.setNavState("failed");
          return { kind: "unknown", reason: "lost_channel" };
        }
        const finalUrl = tab.page.url() || url;
        const afterLoaderId = await readMainFrameLoaderId(tab.page);
        const title = await tab.page.title().catch(() => "");
        tab.guards?.onDocumentReplaced(tab.ref.tabId, { beforeUrl, afterUrl: finalUrl, beforeLoaderId, afterLoaderId });
        tab.recordNavigation(finalUrl);
        tab.setNavState("loaded", finalUrl, title);
        await maybeEmitTabFavicon(tab.ref.tabId, tab.page);
        return dispatchedOk(requestId);
      } catch {
        tab.setNavState("failed");
        return { kind: "unknown", reason: "lost_channel" };
      }
    }

    case "history": {
      const direction = request["direction"];
      if (direction !== "back" && direction !== "forward") return refused("params_not_allowed");
      if (direction === "back" && !tab.canGoBack) return refused("no_history_entry");
      if (direction === "forward" && !tab.canGoForward) return refused("no_history_entry");
      if (expired()) return refused("expired");
      const beforeUrl = tab.page.url();
      const beforeLoaderId = await readMainFrameLoaderId(tab.page);
      if (expired()) return refused("expired");
      tab.setNavState("loading");
      try {
        const moved =
          direction === "back"
            ? await runPageNavWithAbort(tab.page, () => tab.page.goBack(remainingMs(deadline, monotonicNow), signal), signal)
            : await runPageNavWithAbort(tab.page, () => tab.page.goForward(remainingMs(deadline, monotonicNow), signal), signal);
        if (cancelled()) {
          tab.setNavState("failed");
          return { kind: "unknown", reason: "lost_channel" };
        }
        const finalUrl = tab.page.url();
        const afterLoaderId = await readMainFrameLoaderId(tab.page);
        const title = await tab.page.title().catch(() => "");
        if (moved || finalUrl !== beforeUrl) {
          tab.guards?.onDocumentReplaced(tab.ref.tabId, { beforeUrl, afterUrl: finalUrl, beforeLoaderId, afterLoaderId });
          tab.stepHistory(direction, finalUrl);
          tab.setNavState("loaded", finalUrl, title);
          return dispatchedOk(requestId);
        }
        tab.setNavState("loaded", finalUrl, title);
        return { kind: "unknown", reason: "lost_channel" };
      } catch {
        tab.setNavState("failed");
        return { kind: "unknown", reason: "lost_channel" };
      }
    }

    case "reload": {
      const ignoreCache = request["ignoreCache"];
      if (ignoreCache !== undefined && typeof ignoreCache !== "boolean") return refused("params_not_allowed");
      if (expired()) return refused("expired");
      const beforeLoaderId = await readMainFrameLoaderId(tab.page);
      if (expired()) return refused("expired");
      tab.setNavState("loading");
      try {
        await runPageNavWithAbort(
          tab.page,
          () => tab.page.reload(remainingMs(deadline, monotonicNow), signal, ignoreCache === true ? { ignoreCache: true } : undefined),
          signal,
        );
        if (cancelled()) {
          tab.setNavState("failed");
          return { kind: "unknown", reason: "lost_channel" };
        }
        const finalUrl = tab.page.url();
        const afterLoaderId = await readMainFrameLoaderId(tab.page);
        const title = await tab.page.title().catch(() => "");
        tab.guards?.onDocumentReplaced(tab.ref.tabId, { beforeLoaderId, afterLoaderId, forceCrossDoc: true });
        tab.setNavState("loaded", finalUrl, title);
        return dispatchedOk(requestId);
      } catch {
        tab.setNavState("failed");
        return { kind: "unknown", reason: "lost_channel" };
      }
    }
  }
}
