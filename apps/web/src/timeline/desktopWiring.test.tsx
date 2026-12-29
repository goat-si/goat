// @vitest-environment jsdom
import { act, createElement, memo } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { EnvironmentId, ThreadId } from "@goat2/contracts";
import { scopeThreadRef } from "@goat2/client/scoped-refs";
import { publishMainComposer } from "../threads/mainComposer.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import type { HostClient } from "../host/client.ts";
import { emptyState } from "../host/store.ts";
import { ensureLocalApi } from "../localApi.ts";
import { resetDesktopEditorsCacheForTest } from "../state/shell.ts";
import { buildMarkdownServerConfigFields, markdownServerConfigFieldsAtom } from "../components/chatMarkdownServerConfig.ts";
import { canUseMarkdownFileShellActions } from "../components/chat/MarkdownFileLink.logic.ts";
import { useFileOpenInTarget } from "../components/chat/OpenInPicker.logic.ts";
import { isAllowedRemoteEditorUrl, openRemoteEditorUrl, useRemoteCapableEditors, useRemoteOpenResolution } from "../remoteOpen.ts";
import { createMainComposerHandle, ThreadComposerHandleProvider, useComposerHandleContext } from "../composerHandleContext.ts";
import { useReplyToResponseAvailable } from "../components/chat/composerReply.tsx";
import { AssistantSelectionToolbar } from "../components/chat/AssistantSelectionToolbar.tsx";
import { renderTablePng } from "../components/chat/tablePng.ts";
import { openTerminalLinkInPreview } from "../components/preview/openTerminalLinkInPreview.ts";
import { resolveContainedWorkspaceFilePath, V1FilesSurface } from "../files/V1FilesSurface.tsx";
import { V1Boundary } from "../V1Boundary.tsx";
import { appAtomRegistry } from "../rpc/atomRegistry";
import { selectThreadRightPanelState, useRightPanelStore } from "../rightPanelStore";
import { updateClientSettings } from "../hooks/useSettings.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const ENV_ID = EnvironmentId.make("goat2-local");
const NOW = new Date("2026-12-01T00:00:00Z");

let cleanup: (() => void) | null = null;
afterEach(() => {
  cleanup?.();
  cleanup = null;
  resetDesktopEditorsCacheForTest();
  delete (window as { goat2Desktop?: unknown }).goat2Desktop;
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

function render(node: ReturnType<typeof createElement>) {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => root.render(node));
  cleanup = () => {
    act(() => root.unmount());
    host.remove();
  };
  return host;
}

const makeRect = (left: number, top: number, width: number, height: number): DOMRect =>
  ({ left, top, right: left + width, bottom: top + height, width, height, x: left, y: top, toJSON: () => ({}) }) as DOMRect;

function makeFakeCanvasCtx(measure = { width: 10, fontBoundingBoxAscent: 10, fontBoundingBoxDescent: 2 }) {
  return {
    fillStyle: "",
    strokeStyle: "",
    lineWidth: 1,
    globalAlpha: 1,
    font: "",
    direction: "ltr" as CanvasDirection,
    textBaseline: "alphabetic" as CanvasTextBaseline,
    textAlign: "left" as CanvasTextAlign,
    fillRect: vi.fn(),
    fillText: vi.fn(),
    measureText: vi.fn(() => measure),
    beginPath: vi.fn(),
    rect: vi.fn(),
    roundRect: vi.fn(),
    fill: vi.fn(),
    stroke: vi.fn(),
    save: vi.fn(),
    restore: vi.fn(),
    clip: vi.fn(),
    scale: vi.fn(),
    drawImage: vi.fn(),
    getImageData: vi.fn(),
  } as unknown as CanvasRenderingContext2D;
}

function withSelectionToolbar(
  options: { messageId: string; text: string; endOffset: number; onCite?: (q: { text: string }) => boolean },
  run: (quoteBtn: HTMLButtonElement) => void,
) {
  vi.useFakeTimers();
  const viewport = document.createElement("div");
  viewport.setAttribute("data-assistant-citation-viewport", "true");
  viewport.getBoundingClientRect = () => makeRect(0, 0, 600, 400);
  const source = document.createElement("div");
  source.setAttribute("data-assistant-citation-source", options.messageId);
  source.setAttribute("data-assistant-citation-thread", "t-1");
  source.setAttribute("data-assistant-citation-environment", "goat2-local");
  const textNode = document.createTextNode(options.text);
  source.appendChild(textNode);
  viewport.appendChild(source);
  document.body.appendChild(viewport);

  const mockRect = makeRect(20, 40, 200, 20);
  const mockRectList = {
    length: 1,
    item: (i: number) => (i === 0 ? mockRect : null),
    0: mockRect,
    [Symbol.iterator]: function* () { yield mockRect; },
  } as unknown as DOMRectList;
  const origRect = Range.prototype.getBoundingClientRect;
  const origRects = Range.prototype.getClientRects;
  Range.prototype.getBoundingClientRect = () => mockRect;
  Range.prototype.getClientRects = () => mockRectList;

  try {
    render(
      createElement(AssistantSelectionToolbar, {
        viewport,
        threadRef: scopeThreadRef(ENV_ID, ThreadId.make("t-1")),
        onCite: options.onCite ?? (() => true),
      }),
    );
    const range = document.createRange();
    range.setStart(textNode, 0);
    range.setEnd(textNode, options.endOffset);
    const selection = window.getSelection()!;
    selection.removeAllRanges();
    selection.addRange(range);

    act(() => {
      document.dispatchEvent(new Event("selectionchange"));
      vi.advanceTimersByTime(600);
    });
    const quoteBtn = document.querySelector<HTMLButtonElement>("[data-assistant-selection-toolbar]");
    expect(quoteBtn).not.toBeNull();
    run(quoteBtn!);
  } finally {
    vi.useRealTimers();
    Range.prototype.getBoundingClientRect = origRect;
    Range.prototype.getClientRects = origRects;
  }
}

describe("Desktop openInEditor & availableEditors wiring", () => {
  it("routes localApi.shell.openInEditor and revealInFinder through window.goat2Desktop", async () => {
    const openInEditor = vi.fn().mockResolvedValue(undefined);
    const revealInFinder = vi.fn().mockResolvedValue(undefined);
    (window as { goat2Desktop?: unknown }).goat2Desktop = { platform: "darwin", openInEditor, revealInFinder };

    const api = ensureLocalApi();
    await api.shell.openInEditor({ cwd: "/repo/src/App.tsx", editor: "cursor", line: 42, col: 5, projectRoot: "/repo" });
    expect(openInEditor).toHaveBeenCalledWith({ path: "/repo/src/App.tsx", editor: "cursor", line: 42, col: 5, projectRoot: "/repo" });

    await api.shell.openInEditor({ cwd: "/repo/src/App.tsx", editor: "file-manager", reveal: true });
    expect(revealInFinder).toHaveBeenCalledWith("/repo/src/App.tsx");

    delete (window as { goat2Desktop?: unknown }).goat2Desktop;
    await expect(api.shell.openInEditor({ cwd: "/repo/src/App.tsx", editor: "cursor" })).rejects.toThrow("not available");
  });

  it("populates markdownServerConfigFieldsAtom, OpenInPicker.logic, MarkdownFileLink.logic, and remoteOpen from live desktop editors", async () => {
    (window as { goat2Desktop?: unknown }).goat2Desktop = {
      platform: "darwin",
      getAvailableEditors: vi.fn().mockResolvedValue({ editors: ["cursor", "vscode", "file-manager"], revealKind: "finder" }),
    };

    expect(buildMarkdownServerConfigFields({ editors: ["cursor", "file-manager"], revealKind: "finder" }, "darwin")).toEqual({
      isMacOS: true,
      pullRequestsEnabled: false,
      availableEditors: ["cursor", "file-manager"],
      revealInFileManagerLabel: "Reveal in Finder",
    });

    const unmountAtom = appAtomRegistry.mount(markdownServerConfigFieldsAtom(ENV_ID));
    await act(async () => { await Promise.resolve(); await Promise.resolve(); });
    const resolved = appAtomRegistry.get(markdownServerConfigFieldsAtom(ENV_ID));
    unmountAtom();
    expect(resolved.isMacOS).toBe(true);
    expect(resolved.availableEditors).toEqual(["cursor", "vscode", "file-manager"]);
    expect(resolved.revealInFileManagerLabel).toBe("Reveal in Finder");

    let observed: { canOpen: boolean; canShell: boolean; remoteEditors: readonly string[]; resolved: boolean } | null = null;
    function Probe() {
      const remoteRes = useRemoteOpenResolution(ENV_ID);
      observed = {
        canOpen: useFileOpenInTarget(ENV_ID, ENV_ID),
        canShell: canUseMarkdownFileShellActions(ENV_ID, remoteRes.state.mode, remoteRes.isResolved),
        remoteEditors: useRemoteCapableEditors(),
        resolved: remoteRes.isResolved,
      };
      return null;
    }
    render(createElement(Probe));
    await act(async () => { await Promise.resolve(); await Promise.resolve(); });
    expect(observed).toEqual({ canOpen: true, canShell: true, remoteEditors: ["cursor", "vscode"], resolved: true });
  });
});

describe("Quote-reply, composerReply, and ComposerHandleContext", () => {
  it("bridges publishMainComposer into ComposerHandleContext for Add-to-chat and Reply-to-Response", () => {
    const inserted: string[] = [];
    const quoted: unknown[] = [];
    const withdraw = publishMainComposer("t-quote", {
      blocked: null,
      send: async () => true,
      insert: (text) => inserted.push(text),
      quote: (quote) => quoted.push(quote) > 0,
    });

    let handleRefValue = null as ReturnType<typeof useComposerHandleContext>;
    let replyAvailable = false;
    function Consumer() {
      handleRefValue = useComposerHandleContext();
      replyAvailable = useReplyToResponseAvailable(ENV_ID);
      return null;
    }

    try {
      render(
        createElement(
          ThreadComposerHandleProvider,
          { threadId: "t-quote" } as import("react").ComponentProps<typeof ThreadComposerHandleProvider>,
          createElement(Consumer),
        ),
      );
      expect(replyAvailable).toBe(true);
      expect(handleRefValue?.current).not.toBeNull();
      expect(handleRefValue!.current!.insertTextAtEnd("@src/App.tsx ")).toBe(true);
      expect(inserted[0]).toBe("@src/App.tsx ");
      expect(handleRefValue!.current!.replyToResponse({ excerpt: "Line one", messageId: "m-1" })).toBe(true);
      expect(quoted).toEqual([{ excerpt: "Line one", messageId: "m-1" }]);
      expect(inserted).toHaveLength(1);
    } finally {
      act(() => withdraw());
    }
  });

  it("renders AssistantSelectionToolbar Quote button on assistant text selection and invokes onCite", () => {
    const onCite = vi.fn().mockReturnValue(true);
    withSelectionToolbar({ messageId: "msg-1", text: "Important architecture note to quote.", endOffset: 27, onCite }, (quoteBtn) => {
      expect(quoteBtn.textContent).toContain("Quote");
      expect(quoteBtn.closest("[data-v1][data-v1-portal]")).not.toBeNull();
      act(() => quoteBtn.click());
      expect(onCite).toHaveBeenCalledTimes(1);
      expect(onCite.mock.calls[0]?.[0]?.text).toBe("Important architecture note");
      expect(document.querySelector("[data-assistant-selection-toolbar]")).toBeNull();
    });
  });

  it("dismisses unfocused AssistantSelectionToolbar on Escape without bubbling to window stop_turn", () => {
    const windowKeyDown = vi.fn();
    window.addEventListener("keydown", windowKeyDown);
    try {
      withSelectionToolbar({ messageId: "msg-esc", text: "Text highlighted while turn runs.", endOffset: 16 }, (quoteBtn) => {
        expect(document.activeElement).not.toBe(quoteBtn);
        act(() => {
          document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
        });
        expect(document.querySelector("[data-assistant-selection-toolbar]")).toBeNull();
        expect(windowKeyDown).not.toHaveBeenCalled();
      });
    } finally {
      window.removeEventListener("keydown", windowKeyDown);
    }
  });

  it("reactively updates memoized useReplyToResponseAvailable when composer publishes after mount and puts quote on new line", () => {
    let latestAvailable = false;
    const MemoConsumer = memo(function MemoConsumer() {
      latestAvailable = useReplyToResponseAvailable(ENV_ID);
      return createElement("span", { "data-reply-avail": String(latestAvailable) });
    });

    render(
      createElement(
        ThreadComposerHandleProvider,
        { threadId: "t-late-publish" } as import("react").ComponentProps<typeof ThreadComposerHandleProvider>,
        createElement(MemoConsumer),
      ),
    );
    expect(latestAvailable).toBe(false);

    let withdraw: (() => void) | null = null;
    try {
      act(() => {
        withdraw = publishMainComposer("t-late-publish", { blocked: null, send: async () => true, insert: () => {} });
      });
      expect(latestAvailable).toBe(true);
    } finally {
      act(() => { withdraw?.(); });
    }
    expect(latestAvailable).toBe(false);

    const handle = createMainComposerHandle({ blocked: null, send: async () => true, insert: () => {}, quote: () => false });
    expect(handle.replyToResponse({ excerpt: "Quoted text" })).toBe(false);
  });

  it("enforces workspace containment and capture-phase drag interception in V1FilesSurface", async () => {
    expect(resolveContainedWorkspaceFilePath("/repo/app", "src/App.tsx")).toBe("/repo/app/src/App.tsx");
    for (const [cwd, rel] of [
      ["/repo/app", "../etc/passwd"],
      ["/repo/app", "src/../../etc/passwd"],
      ["/repo/app", "/etc/passwd"],
      ["/repo/app", "~/secret"],
      ["/repo/app", "src/"],
      ["relative/cwd", "src/App.tsx"],
      ["", "src/App.tsx"],
    ] as const) {
      expect(resolveContainedWorkspaceFilePath(cwd, rel)).toBeNull();
    }

    const startFileDrag = vi.fn().mockResolvedValue(true);
    (window as { goat2Desktop?: unknown }).goat2Desktop = {
      platform: "darwin",
      startFileDrag,
      getAvailableEditors: vi.fn().mockResolvedValue({ editors: [], revealKind: null }),
    };
    const snapshot = { state: emptyState(), connection: "open" as const, fromCache: false, outbox: [], demo: null };
    const fakeClient = {
      getSnapshot: () => snapshot,
      subscribe: () => () => {},
      watchWorkspace: () => ({ update: () => {}, close: () => {} }),
      workspaceListEntries: vi.fn().mockResolvedValue({ ok: true, value: { workspaceListing: { entries: [], truncated: false } } }),
      workspaceGitStatus: vi.fn().mockResolvedValue({ ok: true, value: { workspaceGitStatus: { entries: [], truncated: false } } }),
      setDocumentHidden: () => {},
    } as unknown as HostClient;

    const host = render(
      createElement(
        HostProvider,
        { value: { client: fakeClient, now: () => NOW, desktop: true, build: null } } as Parameters<typeof HostProvider>[0],
        createElement(
          V1Boundary,
          null,
          createElement(V1FilesSurface, { cwd: "/repo/app", surfaceId: "s-drag", threadRef: scopeThreadRef(ENV_ID, ThreadId.make("t-drag")) }),
        ),
      ),
    );
    await act(async () => { await Promise.resolve(); await Promise.resolve(); });

    const aside = host.querySelector<HTMLElement>("[data-files-tree]");
    expect(aside).not.toBeNull();

    const childPanel = document.createElement("div");
    const fileRow = document.createElement("div");
    fileRow.setAttribute("data-item-path", "src/index.ts");
    childPanel.appendChild(fileRow);
    aside!.appendChild(childPanel);

    const childCaptureListener = vi.fn();
    childPanel.addEventListener("dragstart", childCaptureListener, true);

    const validDrag = new Event("dragstart", { bubbles: true, cancelable: true });
    act(() => { fileRow.dispatchEvent(validDrag); });
    expect(validDrag.defaultPrevented).toBe(true);
    expect(startFileDrag).toHaveBeenCalledWith("/repo/app/src/index.ts");
    expect(childCaptureListener).not.toHaveBeenCalled();

    startFileDrag.mockClear();
    const evilRow = document.createElement("div");
    evilRow.setAttribute("data-item-path", "../../etc/passwd");
    childPanel.appendChild(evilRow);
    const evilDrag = new Event("dragstart", { bubbles: true, cancelable: true });
    act(() => { evilRow.dispatchEvent(evilDrag); });
    expect(startFileDrag).not.toHaveBeenCalled();
    expect(evilDrag.defaultPrevented).toBe(false);
  });

  it("enforces remoteOpen URL scheme allowlist and tablePng toDataURL guards", async () => {
    for (const [url, allowed] of [
      ["vscode://file/repo/a.ts", true],
      ["cursor://file/repo/a.ts", true],
      ["https://example.com/path", true],
      ["javascript:alert(1)", false],
      ["data:text/html,<script>1</script>", false],
      ["file:///etc/passwd", false],
    ] as const) {
      expect(isAllowedRemoteEditorUrl(url)).toBe(allowed);
    }

    const openSpy = vi.spyOn(window, "open").mockReturnValue(null);
    expect(await openRemoteEditorUrl("javascript:alert(1)")).toBe(false);
    expect(openSpy).not.toHaveBeenCalled();
    expect(await openRemoteEditorUrl("cursor://file/repo/a.ts")).toBe(true);
    expect(openSpy).toHaveBeenCalledTimes(1);

    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(makeFakeCanvasCtx() as unknown as RenderingContext);
    const origToBlob = HTMLCanvasElement.prototype.toBlob;
    // @ts-expect-error: testing toDataURL fallback path when toBlob is absent
    HTMLCanvasElement.prototype.toBlob = undefined;
    const toDataUrlSpy = vi.spyOn(HTMLCanvasElement.prototype, "toDataURL").mockReturnValue("data:,");
    const table = document.createElement("table");
    document.body.appendChild(table);
    table.getBoundingClientRect = () => makeRect(0, 0, 100, 40);
    try {
      await expect(renderTablePng(table)).rejects.toThrow("could not be encoded");
      toDataUrlSpy.mockImplementation(() => { throw new DOMException("Tainted canvas", "SecurityError"); });
      await expect(renderTablePng(table)).rejects.toThrow("could not be encoded");
    } finally {
      HTMLCanvasElement.prototype.toBlob = origToBlob;
      table.remove();
    }
  });
});

describe("tablePng and openTerminalLinkInPreview", () => {
  it("renders a connected HTMLTableElement into a PNG Blob via Canvas 2D without throwing", async () => {
    const fakeCtx = makeFakeCanvasCtx({ width: 40, fontBoundingBoxAscent: 11, fontBoundingBoxDescent: 3 });
    const fakeBlob = new Blob([new Uint8Array([137, 80, 78, 71])], { type: "image/png" });
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(fakeCtx as unknown as RenderingContext);
    vi.spyOn(HTMLCanvasElement.prototype, "toBlob").mockImplementation((cb) => cb(fakeBlob));

    const table = document.createElement("table");
    const row = document.createElement("tr");
    const cell = document.createElement("td");
    cell.textContent = "Metric";
    row.appendChild(cell);
    table.appendChild(row);
    document.body.appendChild(table);
    table.getBoundingClientRect = () => makeRect(10, 10, 200, 60);
    cell.getBoundingClientRect = () => makeRect(12, 12, 100, 24);

    const blob = await renderTablePng(table);
    expect(blob).toBe(fakeBlob);
    expect(blob.type).toBe("image/png");
    expect(fakeCtx.fillText).toHaveBeenCalledWith("Metric", expect.any(Number), expect.any(Number));

    table.remove();
    await expect(renderTablePng(table)).rejects.toThrow("left the page");
  });

  it("routes HTTP(S) terminal links to built-in desktop preview and falls back for non-web or forceBrowser", async () => {
    const threadRef = scopeThreadRef(ENV_ID, ThreadId.make("t-term-link"));
    await updateClientSettings({ browserLinkTarget: "app" });

    const callPreview = async (url: string, forceBrowser = false) => {
      const fallback = vi.fn();
      await openTerminalLinkInPreview({ url, threadRef, fallbackToBrowser: fallback, forceBrowser });
      return fallback;
    };

    expect(await callPreview("https://example.com/docs")).toHaveBeenCalledTimes(1);

    (window as { goat2Desktop?: unknown }).goat2Desktop = { platform: "darwin", preview: {} };
    expect(await callPreview("https://example.com/docs")).not.toHaveBeenCalled();
    const panelState = selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, threadRef);
    expect(panelState.isOpen).toBe(true);
    expect(panelState.surfaces.some((s) => s.kind === "preview")).toBe(true);

    expect(await callPreview("javascript:alert(1)")).toHaveBeenCalledTimes(1);
    expect(await callPreview("https://example.com/docs", true)).toHaveBeenCalledTimes(1);
  });
});
