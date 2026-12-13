// One mount of the Files panel document viewer, as plain state the components read with useSyncExternalStore and
// attach with stable ref callbacks (no effect hooks): the nonce that binds the Web shell to this mount, the one-time
// hand-over of the document, the blocked and scripts-off counts the viewer reports, link opens from the focused viewer
// and, on the desktop app, the document registered with main for the isolated <webview>.
import {
  buildDocViewerDocument,
  docViewerLoadMessage,
  docViewerNonce,
  docViewerShellUrl,
  readDocViewerReport,
  type DocViewerReport,
} from "@goat2/client";

import type { DesktopDocViewerBridge } from "~/env.d.ts";

export interface DocViewerSnapshot {
  /** doc_viewer_blocked_egress_count: distinct external URLs the viewer kept the document from reaching. */
  readonly count: number;
  /** Scripts, handlers and javascript: URLs the viewer removed (they never run in it). */
  readonly scripts: number;
  /** The Web shell frame loaded a second document: the viewer stopped. */
  readonly navigatedAway: boolean;
}

export interface DocViewerSessionDeps {
  readonly html: string;
  readonly bridge: DesktopDocViewerBridge | undefined;
  readonly randomBytes: () => Uint8Array;
  readonly activeElement: () => Element | null;
  readonly openLink: (href: string, modifiers: { readonly metaKey: boolean; readonly ctrlKey: boolean }) => void;
}

type AttachCleanup = () => void;

export interface DocViewerSession {
  readonly shellUrl: string;
  subscribe(listener: () => void): () => void;
  snapshot(): DocViewerSnapshot;
  /** Ref callback of the Web shell iframe: listens to that frame's window only. */
  attachFrame(frame: HTMLIFrameElement | null): AttachCleanup | undefined;
  frameLoaded(): void;
  /** The desktop app's goat2-doc-viewer:// URL for this document, or null to use the Web shell. Never rejects. */
  desktopUrl(): Promise<string | null>;
  /** Ref callback of the desktop <webview> for that URL (stable per URL). */
  attachWebview(url: string): (view: Element | null) => AttachCleanup | undefined;
}

export function createDocViewerSession(deps: DocViewerSessionDeps): DocViewerSession {
  const nonce = docViewerNonce(deps.randomBytes());
  let snapshot: DocViewerSnapshot = { count: 0, scripts: 0, navigatedAway: false };
  const listeners = new Set<() => void>();
  const publish = (next: DocViewerSnapshot) => {
    snapshot = next;
    for (const listener of listeners) listener();
  };
  let delivered = false;
  let loads = 0;
  let registration: Promise<string | null> | undefined;
  const webviewRefs = new Map<string, (view: Element | null) => AttachCleanup | undefined>();

  const receive = (report: DocViewerReport, target: Element) => {
    if (report.kind === "blocked") {
      // Each report carries the viewer's running totals, so counts only grow.
      if (report.count <= snapshot.count && report.scripts <= snapshot.scripts) return;
      publish({
        ...snapshot,
        count: Math.max(snapshot.count, report.count),
        scripts: Math.max(snapshot.scripts, report.scripts),
      });
      return;
    }
    // A link opens only from a click inside the focused viewer (the bootstrap reports trusted clicks only).
    if (report.kind === "open-link" && deps.activeElement() === target) {
      deps.openLink(report.href, { metaKey: report.metaKey, ctrlKey: report.ctrlKey });
    }
  };

  return {
    shellUrl: docViewerShellUrl(nonce),
    subscribe(listener) {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    snapshot: () => snapshot,
    attachFrame(frame) {
      const win = frame?.ownerDocument.defaultView;
      if (frame === null || win === null || win === undefined) return undefined;
      const onMessage = (event: MessageEvent) => {
        if (event.source === null || event.source !== frame.contentWindow) return;
        const report = readDocViewerReport(event.data);
        if (report === undefined) return;
        if (report.kind === "hello") {
          // The document goes once, to the frame that proved it is this mount's shell.
          if (report.nonce !== nonce || delivered) return;
          delivered = true;
          frame.contentWindow?.postMessage(docViewerLoadMessage(nonce, deps.html), "*");
          return;
        }
        receive(report, frame);
      };
      win.addEventListener("message", onMessage);
      return () => win.removeEventListener("message", onMessage);
    },
    frameLoaded() {
      // The shell loads once; a second load means the frame left it.
      loads += 1;
      if (loads > 1 && !snapshot.navigatedAway) publish({ ...snapshot, navigatedAway: true });
    },
    desktopUrl() {
      const bridge = deps.bridge;
      registration ??= bridge
        ? bridge.open(buildDocViewerDocument(deps.html)).then(
            (url) => url,
            () => null,
          )
        : Promise.resolve(null);
      return registration;
    },
    attachWebview(url) {
      const known = webviewRefs.get(url);
      if (known !== undefined) return known;
      let attached = 0;
      const ref = (view: Element | null): AttachCleanup | undefined => {
        const bridge = deps.bridge;
        if (view === null || bridge === undefined) return undefined;
        attached += 1;
        const off = bridge.onEvent((event) => {
          if (event.url !== url) return;
          const report = readDocViewerReport(event.message);
          if (report !== undefined && report.kind !== "hello") receive(report, view);
        });
        return () => {
          off();
          attached -= 1;
          // A ref detached and attached again in one commit (StrictMode) keeps its document registered.
          queueMicrotask(() => {
            if (attached === 0) void bridge.close(url);
          });
        };
      };
      webviewRefs.set(url, ref);
      return ref;
    },
  };
}
