// The document viewer's per-mount session: who may receive the document, which messages count, when a link may open
// and how the desktop registration lives and ends. Fakes stand in for the frame, its window and the desktop bridge.
import { describe, expect, it, vi } from "vitest";

import type { DesktopDocViewerBridge, DesktopDocViewerEvent } from "~/env.d.ts";

import { createDocViewerSession, type DocViewerSessionDeps } from "./docViewerSession";

const NONCE_BYTES = new Uint8Array(16).fill(0xab);
const NONCE = "ab".repeat(16);

function fakeFrame() {
  const listeners = new Set<(event: { source: unknown; data: unknown }) => void>();
  const posted: Array<{ readonly message: unknown; readonly target: string }> = [];
  const contentWindow = { postMessage: (message: unknown, target: string) => void posted.push({ message, target }) };
  const view = {
    addEventListener: (_type: string, listener: (event: { source: unknown; data: unknown }) => void) => void listeners.add(listener),
    removeEventListener: (_type: string, listener: (event: { source: unknown; data: unknown }) => void) => void listeners.delete(listener),
  };
  const frame = { contentWindow, ownerDocument: { defaultView: view } } as unknown as HTMLIFrameElement;
  const dispatch = (source: unknown, data: unknown) => {
    for (const listener of [...listeners]) listener({ source, data });
  };
  return { frame, contentWindow, posted, dispatch, listeners };
}

function session(overrides: Partial<DocViewerSessionDeps> = {}) {
  let active: Element | null = null;
  const opened: string[] = [];
  const deps: DocViewerSessionDeps = {
    html: "<p>secret report</p>",
    bridge: undefined,
    randomBytes: () => NONCE_BYTES,
    activeElement: () => active,
    openLink: (href) => void opened.push(href),
    ...overrides,
  };
  return { viewer: createDocViewerSession(deps), opened, focus: (element: Element | null) => void (active = element) };
}

describe("document viewer session", () => {
  it("hands the document once, only to its own frame after a hello with this mount's nonce", () => {
    const { viewer } = session();
    expect(viewer.shellUrl).toBe("/doc-viewer-shell.html#" + NONCE);
    const shell = fakeFrame();
    const cleanup = viewer.attachFrame(shell.frame);
    shell.dispatch({ other: true }, { type: "goat.docViewer.hello", nonce: NONCE });
    shell.dispatch(shell.contentWindow, { type: "goat.docViewer.hello", nonce: "cd".repeat(16) });
    expect(shell.posted).toEqual([]);
    shell.dispatch(shell.contentWindow, { type: "goat.docViewer.hello", nonce: NONCE });
    shell.dispatch(shell.contentWindow, { type: "goat.docViewer.hello", nonce: NONCE });
    expect(shell.posted).toEqual([
      { message: { type: "goat.docViewer.load", nonce: NONCE, html: "<p>secret report</p>" }, target: "*" },
    ]);
    cleanup?.();
    expect(shell.listeners.size).toBe(0);
  });

  it("takes counts only from its own frame, and they only grow", () => {
    const { viewer } = session();
    const shell = fakeFrame();
    viewer.attachFrame(shell.frame);
    const seen = vi.fn();
    viewer.subscribe(seen);
    shell.dispatch({}, { type: "goat.docViewer.blocked", count: 9, scripts: 9 });
    expect(viewer.snapshot()).toEqual({ count: 0, scripts: 0, navigatedAway: false });
    shell.dispatch(shell.contentWindow, { type: "goat.docViewer.blocked", count: 2, scripts: 1 });
    shell.dispatch(shell.contentWindow, { type: "goat.docViewer.blocked", count: 1, scripts: 0 });
    expect(viewer.snapshot()).toEqual({ count: 2, scripts: 1, navigatedAway: false });
    expect(seen).toHaveBeenCalledTimes(1);
  });

  it("opens a link only while its own frame holds focus", () => {
    const { viewer, opened, focus } = session();
    const shell = fakeFrame();
    viewer.attachFrame(shell.frame);
    const link = { type: "goat.docViewer.openLink", href: "https://example.com/report", metaKey: false, ctrlKey: false };
    shell.dispatch(shell.contentWindow, link);
    focus(shell.frame);
    shell.dispatch({}, link);
    shell.dispatch(shell.contentWindow, { ...link, href: "javascript:alert(1)" });
    expect(opened).toEqual([]);
    shell.dispatch(shell.contentWindow, link);
    expect(opened).toEqual(["https://example.com/report"]);
  });

  it("stops when the shell frame loads a second document", () => {
    const { viewer } = session();
    viewer.frameLoaded();
    expect(viewer.snapshot().navigatedAway).toBe(false);
    viewer.frameLoaded();
    expect(viewer.snapshot().navigatedAway).toBe(true);
  });

  it("registers the document with the desktop once, keeps it across a StrictMode re-attach and releases it on detach", async () => {
    const listeners = new Set<(event: DesktopDocViewerEvent) => void>();
    const bridge: DesktopDocViewerBridge = {
      open: vi.fn(async (document: string) => {
        expect(document).toContain('id="goat-doc-viewer-payload"');
        return "goat2-doc-viewer://doc/" + "1".repeat(32);
      }),
      close: vi.fn(async () => undefined),
      onEvent: (listener) => {
        listeners.add(listener);
        return () => listeners.delete(listener);
      },
    };
    const { viewer, opened, focus } = session({ bridge });
    const url = await viewer.desktopUrl();
    expect(await viewer.desktopUrl()).toBe(url);
    expect(bridge.open).toHaveBeenCalledTimes(1);
    if (url === null) throw new Error("expected a desktop URL");
    const ref = viewer.attachWebview(url);
    expect(viewer.attachWebview(url)).toBe(ref);
    const view = {} as Element;
    ref(view)?.();
    const cleanup = ref(view);
    await Promise.resolve();
    expect(bridge.close).not.toHaveBeenCalled();
    for (const listener of listeners) listener({ url: "goat2-doc-viewer://doc/" + "2".repeat(32), message: { type: "goat.docViewer.blocked", count: 5, scripts: 0 } });
    for (const listener of listeners) listener({ url, message: { type: "goat.docViewer.blocked", count: 3, scripts: 2 } });
    expect(viewer.snapshot()).toEqual({ count: 3, scripts: 2, navigatedAway: false });
    focus(view);
    for (const listener of listeners) listener({ url, message: { type: "goat.docViewer.openLink", href: "https://example.com/", metaKey: false, ctrlKey: false } });
    expect(opened).toEqual(["https://example.com/"]);
    cleanup?.();
    await Promise.resolve();
    expect(bridge.close).toHaveBeenCalledWith(url);
    expect(listeners.size).toBe(0);
  });

  it("falls back to the Web shell when the desktop refuses or fails to register", async () => {
    const refused = session({ bridge: { open: async () => null, close: async () => undefined, onEvent: () => () => undefined } });
    expect(await refused.viewer.desktopUrl()).toBeNull();
    const failed = session({ bridge: { open: async () => Promise.reject(new Error("ipc")), close: async () => undefined, onEvent: () => () => undefined } });
    expect(await failed.viewer.desktopUrl()).toBeNull();
    expect(await session().viewer.desktopUrl()).toBeNull();
  });
});
