// @vitest-environment jsdom
import { act, createElement, memo } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { EnvironmentId, ThreadId } from "@goat2/contracts";
import { scopeThreadRef } from "~/runtime-overrides/client-runtime/environment/index.ts";
import { publishMainComposer } from "../threads/mainComposer.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import type { HostClient } from "../host/client.ts";
import { emptyState } from "../host/store.ts";
import { ensureLocalApi } from "../localApi.ts";
import { resetDesktopEditorsCacheForTest } from "../state/shell.ts";
import {
  buildMarkdownServerConfigFields,
  markdownServerConfigFieldsAtom,
} from "../components/chatMarkdownServerConfig.ts";
import { canUseMarkdownFileShellActions } from "../components/chat/MarkdownFileLink.logic.ts";
import { useFileOpenInTarget } from "../components/chat/OpenInPicker.logic.ts";
import {
  isAllowedRemoteEditorUrl,
  openRemoteEditorUrl,
  useRemoteCapableEditors,
  useRemoteOpenResolution,
} from "../remoteOpen.ts";
import {
  createMainComposerHandle,
  formatQuotedMarkdownBlock,
  formatQuotedReplyInsert,
  ThreadComposerHandleProvider,
  useComposerHandleContext,
} from "../composerHandleContext.ts";
import { useReplyToResponseAvailable } from "../components/chat/composerReply.tsx";
import { AssistantSelectionToolbar } from "../components/chat/AssistantSelectionToolbar.tsx";
import { renderTablePng } from "../components/chat/tablePng.ts";
import { openTerminalLinkInPreview } from "../components/preview/openTerminalLinkInPreview.ts";
import {
  resolveContainedWorkspaceFilePath,
  V1FilesSurface,
} from "../files/V1FilesSurface.tsx";
import { V1Boundary } from "../V1Boundary.tsx";
import { appAtomRegistry } from "../rpc/atomRegistry";
import { selectThreadRightPanelState, useRightPanelStore } from "../rightPanelStore";
import { updateClientSettings } from "../hooks/useSettings.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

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

describe("Wave 3-3 desktop openInEditor & availableEditors wiring", () => {
  it("routes localApi.shell.openInEditor and revealInFinder through window.goat2Desktop", async () => {
    const openInEditor = vi.fn().mockResolvedValue(undefined);
    const revealInFinder = vi.fn().mockResolvedValue(undefined);
    (window as { goat2Desktop?: unknown }).goat2Desktop = {
      platform: "darwin",
      openInEditor,
      revealInFinder,
    };

    const api = ensureLocalApi();
    await api.shell.openInEditor({
      cwd: "/repo/src/App.tsx",
      editor: "cursor",
      line: 42,
      col: 5,
      projectRoot: "/repo",
    });
    expect(openInEditor).toHaveBeenCalledWith({
      path: "/repo/src/App.tsx",
      editor: "cursor",
      line: 42,
      col: 5,
      projectRoot: "/repo",
    });

    await api.shell.openInEditor({
      cwd: "/repo/src/App.tsx",
      editor: "file-manager",
      reveal: true,
    });
    expect(revealInFinder).toHaveBeenCalledWith("/repo/src/App.tsx");

    delete (window as { goat2Desktop?: unknown }).goat2Desktop;
    await expect(
      api.shell.openInEditor({ cwd: "/repo/src/App.tsx", editor: "cursor" }),
    ).rejects.toThrow("not available");
  });

  it("populates markdownServerConfigFieldsAtom, OpenInPicker.logic, MarkdownFileLink.logic, and remoteOpen from live desktop editors", async () => {
    const getAvailableEditors = vi.fn().mockResolvedValue({
      editors: ["cursor", "vscode", "file-manager"],
      revealKind: "finder",
    });
    (window as { goat2Desktop?: unknown }).goat2Desktop = {
      platform: "darwin",
      getAvailableEditors,
    };

    const built = buildMarkdownServerConfigFields(
      { editors: ["cursor", "file-manager"], revealKind: "finder" },
      "darwin",
    );
    expect(built).toEqual({
      isMacOS: true,
      pullRequestsEnabled: false,
      availableEditors: ["cursor", "file-manager"],
      revealInFileManagerLabel: "Reveal in Finder",
    });

    const envId = EnvironmentId.make("goat2-local");
    // Kick off atom load and wait for microtask resolution.
    const unmountAtom = appAtomRegistry.mount(markdownServerConfigFieldsAtom(envId));
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });
    const resolved = appAtomRegistry.get(markdownServerConfigFieldsAtom(envId));
    unmountAtom();
    expect(resolved.isMacOS).toBe(true);
    expect(resolved.availableEditors).toEqual(["cursor", "vscode", "file-manager"]);
    expect(resolved.revealInFileManagerLabel).toBe("Reveal in Finder");

    let observed: {
      canOpen: boolean;
      canShell: boolean;
      remoteEditors: readonly string[];
      resolved: boolean;
    } | null = null;
    function Probe() {
      const remoteRes = useRemoteOpenResolution(envId);
      const canShell = canUseMarkdownFileShellActions(envId, remoteRes.state.mode, remoteRes.isResolved);
      const canOpen = useFileOpenInTarget(envId, envId);
      const remoteEditors = useRemoteCapableEditors();
      observed = { canOpen, canShell, remoteEditors, resolved: remoteRes.isResolved };
      return null;
    }
    render(createElement(Probe));
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(observed).toEqual({
      canOpen: true,
      canShell: true,
      remoteEditors: ["cursor", "vscode"],
      resolved: true,
    });
  });
});

describe("Wave 3-3 quote-reply, composerReply, and ComposerHandleContext", () => {
  it("bridges publishMainComposer into ComposerHandleContext for Add-to-chat and Reply-to-Response", () => {
    const inserted: string[] = [];
    const withdraw = publishMainComposer("t-quote", {
      blocked: null,
      send: async () => true,
      insert: (text) => inserted.push(text),
    });

    const envId = EnvironmentId.make("goat2-local");
    let handleRefValue = null as ReturnType<typeof useComposerHandleContext>;
    let replyAvailable = false;

    function Consumer() {
      handleRefValue = useComposerHandleContext();
      replyAvailable = useReplyToResponseAvailable(envId);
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

      expect(
        handleRefValue!.current!.replyToResponse({
          citation: { text: "Line one\nLine two" },
        }),
      ).toBe(true);
      expect(inserted[1]).toBe("> Line one\n> Line two\n\n");
      expect(formatQuotedMarkdownBlock("Single line")).toBe("> Single line\n\n");
    } finally {
      act(() => {
        withdraw();
      });
    }
  });

  it("renders AssistantSelectionToolbar Quote button on assistant text selection and invokes onCite", () => {
    vi.useFakeTimers();
    const viewport = document.createElement("div");
    viewport.setAttribute("data-assistant-citation-viewport", "true");
    viewport.getBoundingClientRect = () =>
      ({
        left: 0,
        top: 0,
        right: 600,
        bottom: 400,
        width: 600,
        height: 400,
        x: 0,
        y: 0,
        toJSON: () => ({}),
      }) as DOMRect;
    const source = document.createElement("div");
    source.setAttribute("data-assistant-citation-source", "msg-1");
    source.setAttribute("data-assistant-citation-thread", "t-1");
    source.setAttribute("data-assistant-citation-environment", "goat2-local");
    const textNode = document.createTextNode("Important architecture note to quote.");
    source.appendChild(textNode);
    viewport.appendChild(source);
    document.body.appendChild(viewport);

    const mockRect = {
      left: 20,
      top: 40,
      right: 220,
      bottom: 60,
      width: 200,
      height: 20,
      x: 20,
      y: 40,
      toJSON: () => ({}),
    } as DOMRect;
    const mockRectList = {
      length: 1,
      item: (i: number) => (i === 0 ? mockRect : null),
      0: mockRect,
      [Symbol.iterator]: function* () {
        yield mockRect;
      },
    } as unknown as DOMRectList;
    const origGetBoundingClientRect = Range.prototype.getBoundingClientRect;
    const origGetClientRects = Range.prototype.getClientRects;
    Range.prototype.getBoundingClientRect = () => mockRect;
    Range.prototype.getClientRects = () => mockRectList;

    try {
      const onCite = vi.fn().mockReturnValue(true);
      const threadRef = scopeThreadRef(EnvironmentId.make("goat2-local"), ThreadId.make("t-1"));
      render(
        createElement(AssistantSelectionToolbar, {
          viewport,
          threadRef,
          onCite,
        }),
      );

      const range = document.createRange();
      range.setStart(textNode, 0);
      range.setEnd(textNode, 27);
      const selection = window.getSelection()!;
      selection.removeAllRanges();
      selection.addRange(range);

      act(() => {
        document.dispatchEvent(new Event("selectionchange"));
        vi.advanceTimersByTime(600);
      });

      const quoteBtn = document.querySelector<HTMLButtonElement>("[data-assistant-selection-toolbar]");
      expect(quoteBtn).not.toBeNull();
      expect(quoteBtn?.textContent).toContain("Quote");
      // P1-1: toolbar must portal inside [data-v1][data-v1-portal], never directly into document.body
      expect(quoteBtn?.closest("[data-v1][data-v1-portal]")).not.toBeNull();

      act(() => {
        quoteBtn!.click();
      });
      expect(onCite).toHaveBeenCalledTimes(1);
      expect(onCite.mock.calls[0]?.[0]?.text).toBe("Important architecture note");
      expect(document.querySelector("[data-assistant-selection-toolbar]")).toBeNull();
    } finally {
      vi.useRealTimers();
      Range.prototype.getBoundingClientRect = origGetBoundingClientRect;
      Range.prototype.getClientRects = origGetClientRects;
    }
  });

  it("dismisses unfocused AssistantSelectionToolbar on Escape without bubbling to window stop_turn", () => {
    vi.useFakeTimers();
    const viewport = document.createElement("div");
    viewport.setAttribute("data-assistant-citation-viewport", "true");
    viewport.getBoundingClientRect = () =>
      ({
        left: 0,
        top: 0,
        right: 600,
        bottom: 400,
        width: 600,
        height: 400,
        x: 0,
        y: 0,
        toJSON: () => ({}),
      }) as DOMRect;
    const source = document.createElement("div");
    source.setAttribute("data-assistant-citation-source", "msg-esc");
    source.setAttribute("data-assistant-citation-thread", "t-1");
    source.setAttribute("data-assistant-citation-environment", "goat2-local");
    const textNode = document.createTextNode("Text highlighted while turn runs.");
    source.appendChild(textNode);
    viewport.appendChild(source);
    document.body.appendChild(viewport);

    const mockRect = {
      left: 20,
      top: 40,
      right: 220,
      bottom: 60,
      width: 200,
      height: 20,
      x: 20,
      y: 40,
      toJSON: () => ({}),
    } as DOMRect;
    const mockRectList = {
      length: 1,
      item: (i: number) => (i === 0 ? mockRect : null),
      0: mockRect,
      [Symbol.iterator]: function* () {
        yield mockRect;
      },
    } as unknown as DOMRectList;
    const origGetBoundingClientRect = Range.prototype.getBoundingClientRect;
    const origGetClientRects = Range.prototype.getClientRects;
    Range.prototype.getBoundingClientRect = () => mockRect;
    Range.prototype.getClientRects = () => mockRectList;

    const windowKeyDown = vi.fn();
    window.addEventListener("keydown", windowKeyDown);
    try {
      const threadRef = scopeThreadRef(EnvironmentId.make("goat2-local"), ThreadId.make("t-1"));
      render(
        createElement(AssistantSelectionToolbar, {
          viewport,
          threadRef,
          onCite: () => true,
        }),
      );

      const range = document.createRange();
      range.setStart(textNode, 0);
      range.setEnd(textNode, 16);
      const selection = window.getSelection()!;
      selection.removeAllRanges();
      selection.addRange(range);

      act(() => {
        document.dispatchEvent(new Event("selectionchange"));
        vi.advanceTimersByTime(600);
      });

      const quoteBtn = document.querySelector<HTMLButtonElement>("[data-assistant-selection-toolbar]");
      expect(quoteBtn).not.toBeNull();
      expect(document.activeElement).not.toBe(quoteBtn);

      act(() => {
        document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
      });
      expect(document.querySelector("[data-assistant-selection-toolbar]")).toBeNull();
      expect(windowKeyDown).not.toHaveBeenCalled();
    } finally {
      window.removeEventListener("keydown", windowKeyDown);
      vi.useRealTimers();
      Range.prototype.getBoundingClientRect = origGetBoundingClientRect;
      Range.prototype.getClientRects = origGetClientRects;
    }
  });

  it("reactively updates memoized useReplyToResponseAvailable when composer publishes after mount and puts quote on new line", () => {
    const envId = EnvironmentId.make("goat2-local");
    let latestAvailable = false;
    const MemoConsumer = memo(function MemoConsumer() {
      latestAvailable = useReplyToResponseAvailable(envId);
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

    const inserted: string[] = [];
    let withdraw: (() => void) | null = null;
    try {
      act(() => {
        withdraw = publishMainComposer("t-late-publish", {
          blocked: null,
          send: async () => true,
          insert: (text) => inserted.push(text),
        });
      });
      expect(latestAvailable).toBe(true);
    } finally {
      act(() => {
        withdraw?.();
      });
    }
    expect(latestAvailable).toBe(false);

    // Quote insertion into non-empty draft starts on a new paragraph line
    expect(formatQuotedReplyInsert("hello", "")).toBe("> hello\n\n");
    expect(formatQuotedReplyInsert("hello", "Existing draft")).toBe("\n\n> hello\n\n");
    expect(formatQuotedReplyInsert("hello", "Existing draft\n")).toBe("\n> hello\n\n");
    expect(formatQuotedReplyInsert("hello", "Existing draft\n\n")).toBe("> hello\n\n");

    const draftInserts: string[] = [];
    const handle = createMainComposerHandle(
      { blocked: null, send: async () => true, insert: (t) => draftInserts.push(t) },
      { readDraft: () => "Please check" },
    );
    expect(handle.replyToResponse({ text: "Quoted text" })).toBe(true);
    expect(draftInserts[0]).toBe("\n\n> Quoted text\n\n");
  });

  it("enforces workspace containment and capture-phase drag interception in V1FilesSurface", async () => {
    // P1-4: strict containment validation
    expect(resolveContainedWorkspaceFilePath("/repo/app", "src/App.tsx")).toBe("/repo/app/src/App.tsx");
    expect(resolveContainedWorkspaceFilePath("/repo/app", "../etc/passwd")).toBeNull();
    expect(resolveContainedWorkspaceFilePath("/repo/app", "src/../../etc/passwd")).toBeNull();
    expect(resolveContainedWorkspaceFilePath("/repo/app", "/etc/passwd")).toBeNull();
    expect(resolveContainedWorkspaceFilePath("/repo/app", "~/secret")).toBeNull();
    expect(resolveContainedWorkspaceFilePath("/repo/app", "src/")).toBeNull();
    expect(resolveContainedWorkspaceFilePath("relative/cwd", "src/App.tsx")).toBeNull();
    expect(resolveContainedWorkspaceFilePath("", "src/App.tsx")).toBeNull();

    // P1-3: capture-phase drag interception stops propagation BEFORE child capture listener runs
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
      // P3-F git colours: the tree asks for the workspace's git status too.
      workspaceGitStatus: vi.fn().mockResolvedValue({ ok: true, value: { workspaceGitStatus: { entries: [], truncated: false } } }),
      setDocumentHidden: () => {},
    } as unknown as HostClient;

    const host = render(
      createElement(
        HostProvider,
        { value: { client: fakeClient, now: () => new Date(), desktop: true, build: null } } as Parameters<typeof HostProvider>[0],
        createElement(
          V1Boundary,
          null,
          createElement(V1FilesSurface, {
            cwd: "/repo/app",
            surfaceId: "s-drag",
            threadRef: scopeThreadRef(EnvironmentId.make("goat2-local"), ThreadId.make("t-drag")),
          }),
        ),
      ),
    );
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });

    const aside = host.querySelector<HTMLElement>("[data-files-tree]");
    expect(aside).not.toBeNull();

    // Simulate FileBrowserPanel's child capture listener + draggable file row
    const childPanel = document.createElement("div");
    const fileRow = document.createElement("div");
    fileRow.setAttribute("data-item-path", "src/index.ts");
    childPanel.appendChild(fileRow);
    aside!.appendChild(childPanel);

    const childCaptureListener = vi.fn();
    childPanel.addEventListener("dragstart", childCaptureListener, true);

    const validDrag = new Event("dragstart", { bubbles: true, cancelable: true });
    act(() => {
      fileRow.dispatchEvent(validDrag);
    });
    expect(validDrag.defaultPrevented).toBe(true);
    expect(startFileDrag).toHaveBeenCalledWith("/repo/app/src/index.ts");
    expect(childCaptureListener).not.toHaveBeenCalled();

    // Traversal item must NOT trigger startFileDrag or preventDefault
    startFileDrag.mockClear();
    const evilRow = document.createElement("div");
    evilRow.setAttribute("data-item-path", "../../etc/passwd");
    childPanel.appendChild(evilRow);
    const evilDrag = new Event("dragstart", { bubbles: true, cancelable: true });
    act(() => {
      evilRow.dispatchEvent(evilDrag);
    });
    expect(startFileDrag).not.toHaveBeenCalled();
    expect(evilDrag.defaultPrevented).toBe(false);
  });

  it("enforces remoteOpen URL scheme allowlist and tablePng toDataURL guards", async () => {
    expect(isAllowedRemoteEditorUrl("vscode://file/repo/a.ts")).toBe(true);
    expect(isAllowedRemoteEditorUrl("cursor://file/repo/a.ts")).toBe(true);
    expect(isAllowedRemoteEditorUrl("https://example.com/path")).toBe(true);
    expect(isAllowedRemoteEditorUrl("javascript:alert(1)")).toBe(false);
    expect(isAllowedRemoteEditorUrl("data:text/html,<script>1</script>")).toBe(false);
    expect(isAllowedRemoteEditorUrl("file:///etc/passwd")).toBe(false);

    const openSpy = vi.spyOn(window, "open").mockReturnValue(null);
    expect(await openRemoteEditorUrl("javascript:alert(1)")).toBe(false);
    expect(openSpy).not.toHaveBeenCalled();
    expect(await openRemoteEditorUrl("cursor://file/repo/a.ts")).toBe(true);
    expect(openSpy).toHaveBeenCalledTimes(1);

    // tablePng guards SecurityError and empty "data:," fallback
    const fakeCtx = {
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
      measureText: vi.fn(() => ({ width: 10, fontBoundingBoxAscent: 10, fontBoundingBoxDescent: 2 })),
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
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(fakeCtx as unknown as GPUCanvasContext);
    const origToBlob = HTMLCanvasElement.prototype.toBlob;
    // @ts-expect-error testing toDataURL fallback path when toBlob is absent
    HTMLCanvasElement.prototype.toBlob = undefined;
    const toDataUrlSpy = vi.spyOn(HTMLCanvasElement.prototype, "toDataURL").mockReturnValue("data:,");
    const table = document.createElement("table");
    document.body.appendChild(table);
    table.getBoundingClientRect = () =>
      ({ left: 0, top: 0, width: 100, height: 40, right: 100, bottom: 40, x: 0, y: 0, toJSON: () => ({}) }) as DOMRect;
    try {
      await expect(renderTablePng(table)).rejects.toThrow("could not be encoded");
      toDataUrlSpy.mockImplementation(() => {
        throw new DOMException("Tainted canvas", "SecurityError");
      });
      await expect(renderTablePng(table)).rejects.toThrow("could not be encoded");
    } finally {
      HTMLCanvasElement.prototype.toBlob = origToBlob;
      table.remove();
    }
  });
});

describe("Wave 3-3 tablePng and openTerminalLinkInPreview", () => {
  it("renders a connected HTMLTableElement into a PNG Blob via Canvas 2D without throwing", async () => {
    const fakeCtx = {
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
      measureText: vi.fn(() => ({
        width: 40,
        fontBoundingBoxAscent: 11,
        fontBoundingBoxDescent: 3,
      })),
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

    const fakeBlob = new Blob([new Uint8Array([137, 80, 78, 71])], { type: "image/png" });
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(fakeCtx as unknown as GPUCanvasContext);
    vi.spyOn(HTMLCanvasElement.prototype, "toBlob").mockImplementation((cb) => cb(fakeBlob));

    const table = document.createElement("table");
    const row = document.createElement("tr");
    const cell = document.createElement("td");
    cell.textContent = "Metric";
    row.appendChild(cell);
    table.appendChild(row);
    document.body.appendChild(table);

    table.getBoundingClientRect = () =>
      ({ left: 10, top: 10, width: 200, height: 60, right: 210, bottom: 70, x: 10, y: 10, toJSON: () => ({}) }) as DOMRect;
    cell.getBoundingClientRect = () =>
      ({ left: 12, top: 12, width: 100, height: 24, right: 112, bottom: 36, x: 12, y: 12, toJSON: () => ({}) }) as DOMRect;

    const blob = await renderTablePng(table);
    expect(blob).toBe(fakeBlob);
    expect(blob.type).toBe("image/png");
    expect(fakeCtx.fillText).toHaveBeenCalledWith("Metric", expect.any(Number), expect.any(Number));

    table.remove();
    await expect(renderTablePng(table)).rejects.toThrow("left the page");
  });

  it("routes HTTP(S) terminal links to built-in desktop preview and falls back for non-web or forceBrowser", async () => {
    const threadRef = scopeThreadRef(EnvironmentId.make("goat2-local"), ThreadId.make("t-term-link"));
    await updateClientSettings({ browserLinkTarget: "app" });

    // Without desktop preview bridge -> fallback
    const fallbackNoDesktop = vi.fn();
    await openTerminalLinkInPreview({
      url: "https://example.com/docs",
      threadRef,
      fallbackToBrowser: fallbackNoDesktop,
      forceBrowser: false,
    });
    expect(fallbackNoDesktop).toHaveBeenCalledTimes(1);

    // With desktop preview bridge -> opens right-panel Browser tab
    (window as { goat2Desktop?: unknown }).goat2Desktop = {
      platform: "darwin",
      preview: {},
    };
    const fallbackWithDesktop = vi.fn();
    await openTerminalLinkInPreview({
      url: "https://example.com/docs",
      threadRef,
      fallbackToBrowser: fallbackWithDesktop,
      forceBrowser: false,
    });
    expect(fallbackWithDesktop).not.toHaveBeenCalled();
    const panelState = selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, threadRef);
    expect(panelState.isOpen).toBe(true);
    expect(panelState.surfaces.some((s) => s.kind === "preview")).toBe(true);

    // Non-web scheme rejected by isWebUrl -> fallback
    const fallbackBadScheme = vi.fn();
    await openTerminalLinkInPreview({
      url: "javascript:alert(1)",
      threadRef,
      fallbackToBrowser: fallbackBadScheme,
      forceBrowser: false,
    });
    expect(fallbackBadScheme).toHaveBeenCalledTimes(1);

    // forceBrowser -> always external fallback
    const fallbackForced = vi.fn();
    await openTerminalLinkInPreview({
      url: "https://example.com/docs",
      threadRef,
      fallbackToBrowser: fallbackForced,
      forceBrowser: true,
    });
    expect(fallbackForced).toHaveBeenCalledTimes(1);
  });
});
