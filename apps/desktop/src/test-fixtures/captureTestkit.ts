// Fakes for the slice-2a capture and 2b recording tests (lane P3-B): a fake CDP backend for CaptureRedaction.ts and
// RecordingRedaction.ts (flattened sessions, frame trees, isolated worlds, new-document scripts, bindings, the
// in-page helper's calls answered from a scripted page and main-world calls recorded) and a guest that can be
// captured. Tests never import electron and never run the in-page helper (the Electron smoke does).
import { mock } from "node:test";
import type { AdoptResult, FrameVerification, LiveCandidates } from "../preview/captureRedactionPage.ts";
import { makeTestHostWebContents } from "./previewTestkit.ts";

export interface FakeField {
  readonly type?: string | null;
  readonly autocomplete?: string | null;
  readonly name?: string | null;
  readonly id?: string | null;
  readonly value: string;
}

export interface FakeFrame {
  readonly frameId: string;
  readonly parentId?: string;
  readonly url?: string;
  /** window.origin of its document, as collect() reports it. */
  readonly origin?: string;
  /** The flattened session the frame lives in; undefined = the tab's own session. */
  readonly sessionId?: string;
  readonly fields?: ReadonlyArray<FakeField>;
  readonly texts?: ReadonlyArray<string>;
  /** The element hosting this frame in its parent (DOM.getFrameOwner). */
  readonly ownerBackendNodeId?: number;
  /** Shadow roots in this frame's document (backend node ids). */
  readonly shadowRoots?: ReadonlyArray<number>;
  readonly failInstall?: boolean;
  /** Answers of successive verify calls (the last one repeats). */
  readonly verify?: ReadonlyArray<FrameVerification>;
  /** Answers of successive liveCandidates calls (the last one repeats; default none). */
  readonly liveCandidates?: ReadonlyArray<LiveCandidates>;
  /** What adopt() answers for this frame's shadow roots (default "kept"). */
  readonly adopt?: AdoptResult;
}

export interface FakeChildSession {
  readonly sessionId: string;
  readonly parentSessionId?: string;
  readonly targetId: string;
  readonly parentFrameId: string;
}

export interface HelperCall {
  readonly frameId: string;
  readonly method: string;
  readonly args: ReadonlyArray<unknown>;
}

type MessageListener = (event: unknown, method: string, params: unknown, sessionId?: string) => void;

export const makeFakeCdp = (page: {
  readonly frames: ReadonlyArray<FakeFrame>;
  readonly childSessions?: ReadonlyArray<FakeChildSession>;
  /** Sessions whose new-document scripts are refused. */
  readonly failScripts?: ReadonlySet<string | undefined>;
  /** Commands that never answer (method@sessionId, sessionId empty for the tab's own session). */
  readonly hang?: ReadonlySet<string>;
  /** Report each child session once, as Chromium does while auto-attach stays on (default: on every enable). */
  readonly attachOnce?: boolean;
  /** Optional base64 PNG answer (or thunk) for Page.captureScreenshot fallback tests. */
  readonly layoutMetrics?: Record<string, unknown>;
  readonly captureScreenshot?: () => Promise<{ readonly data?: string }> | { readonly data?: string };
}) => {
  const listeners = new Set<MessageListener>();
  const commands: Array<{ readonly method: string; readonly params: Record<string, unknown>; readonly sessionId?: string }> = [];
  const helperCalls: HelperCall[] = [];
  const nodeCalls: Array<{ readonly frameId: string; readonly method: string; readonly backendNodeId: number }> = [];
  const mainWorldCalls: Array<{ readonly sessionId: string | undefined; readonly backendNodeId: number; readonly kind: "install" | "uninstall" | "other" }> = [];
  const contexts = new Map<number, FakeFrame>();
  const verifyCounts = new Map<string, number>();
  const candidateCounts = new Map<string, number>();
  const adopted = new Set<string>();
  const reported = new Set<string>();
  const lostFrames = new Set<string>();
  let nextScript = 1;
  let nextContextId = 100;
  let attached = false;
  const frameOf = (frameId: string) => page.frames.find((frame) => frame.frameId === frameId);
  const emit = (method: string, params: unknown, sessionId?: string) => {
    for (const listener of [...listeners]) listener({}, method, params, sessionId);
  };
  const tree = (sessionId: string | undefined, frame: FakeFrame): object => ({
    frame: {
      id: frame.frameId,
      ...(frame.parentId === undefined ? {} : { parentId: frame.parentId }),
      ...(frame.url === undefined ? {} : { url: frame.url }),
    },
    childFrames: page.frames
      .filter((child) => child.parentId === frame.frameId && child.sessionId === sessionId)
      .map((child) => tree(sessionId, child)),
  });
  const helper = (frame: FakeFrame, method: string, args: ReadonlyArray<unknown>): unknown => {
    helperCalls.push({ frameId: frame.frameId, method, args });
    switch (method) {
      case "collect": {
        const texts = frame.texts ?? [];
        return {
          fields: (frame.fields ?? []).map((field, index) => ({
            index,
            type: field.type ?? "text",
            autocomplete: field.autocomplete ?? null,
            name: field.name ?? null,
            id: field.id ?? null,
            value: field.value,
          })),
          texts: texts.map((text, index) => ({ index, text })),
          used: texts.reduce((sum, text) => sum + Buffer.byteLength(text), 0),
          overflow: false,
          ...(frame.origin !== undefined ? { origin: frame.origin } : {}),
        };
      }
      case "verify": {
        const count = verifyCounts.get(frame.frameId) ?? 0;
        verifyCounts.set(frame.frameId, count + 1);
        const answers = verifyAnswers.get(frame.frameId) ?? frame.verify ?? [{ ok: true, forced: 0, failures: 0 }];
        return answers[Math.min(count, answers.length - 1)];
      }
      case "sheets":
        return { mask: "mask-css", pending: "pending-css" };
      case "liveCandidates": {
        const count = candidateCounts.get(frame.frameId) ?? 0;
        candidateCounts.set(frame.frameId, count + 1);
        const answers = frame.liveCandidates ?? [{ fields: [], texts: [] }];
        return answers[Math.min(count, answers.length - 1)];
      }
      default:
        return true;
    }
  };
  const verifyAnswers = new Map<string, ReadonlyArray<FrameVerification>>();
  const sendCommand = mock.fn(async (method: string, params: Record<string, unknown> = {}, sessionId?: string): Promise<unknown> => {
    commands.push(sessionId === undefined ? { method, params } : { method, params, sessionId });
    if (page.hang?.has(`${method}@${sessionId ?? ""}`)) return new Promise(() => undefined);
    switch (method) {
      case "Target.setAutoAttach":
        if (params["autoAttach"] === true)
          for (const child of page.childSessions ?? [])
            if (child.parentSessionId === sessionId && !(page.attachOnce && reported.has(child.sessionId)) && reported.add(child.sessionId))
              emit(
                "Target.attachedToTarget",
                {
                  sessionId: child.sessionId,
                  targetInfo: { type: "iframe", targetId: child.targetId, parentFrameId: child.parentFrameId },
                  waitingForDebugger: false,
                },
                sessionId,
              );
        return {};
      case "Page.addScriptToEvaluateOnNewDocument":
        if (page.failScripts?.has(sessionId)) throw new Error("scripts refused");
        return { identifier: String(nextScript++) };
      case "Page.getFrameTree": {
        const root =
          sessionId === undefined
            ? page.frames.find((frame) => frame.parentId === undefined)
            : page.frames.find((frame) => frame.frameId === page.childSessions?.find((child) => child.sessionId === sessionId)?.targetId);
        if (!root) throw new Error("no such session");
        return { frameTree: tree(sessionId, root) };
      }
      case "Page.createIsolatedWorld": {
        const frame = frameOf(String(params["frameId"]));
        if (!frame) throw new Error("no frame");
        if (frame.failInstall) throw new Error("cannot script this frame");
        const contextId = nextContextId++;
        contexts.set(contextId, frame);
        return { executionContextId: contextId };
      }
      case "Runtime.evaluate": {
        const expression = String(params["expression"]);
        if (expression.startsWith("new Promise")) return { result: { value: true } };
        const frame = contexts.get(Number(params["contextId"]));
        if (!frame || lostFrames.has(frame.frameId)) throw new Error("Cannot find context with specified id");
        if (expression.startsWith("(function captureRedactionPage")) return { result: { value: true } };
        const call = /^globalThis\["[^"]+"\]\.(\w+)\(\.\.\.(.*)\)$/su.exec(expression);
        if (!call) throw new Error(`unexpected expression ${expression.slice(0, 60)}`);
        const method = call[1];
        const argsJson = call[2];
        if (method === undefined || argsJson === undefined) throw new Error(`unexpected expression ${expression.slice(0, 60)}`);
        return { result: { value: helper(frame, method, JSON.parse(argsJson) as unknown[]) } };
      }
      case "DOM.getDocument": {
        const root =
          sessionId === undefined
            ? page.frames.find((frame) => frame.parentId === undefined)
            : frameOf(page.childSessions?.find((child) => child.sessionId === sessionId)?.targetId ?? "");
        const documentOf = (frame: FakeFrame): object => ({
          nodeId: 1,
          backendNodeId: 1,
          shadowRoots: (frame.shadowRoots ?? []).map((backendNodeId) => ({ backendNodeId })),
          children: page.frames
            .filter((child) => child.parentId === frame.frameId && child.sessionId === sessionId)
            .map((child) => ({ backendNodeId: child.ownerBackendNodeId ?? 0, frameId: child.frameId, contentDocument: documentOf(child) })),
        });
        return { root: root ? documentOf(root) : undefined };
      }
      case "DOM.resolveNode":
        return { object: { objectId: `node-${String(params["backendNodeId"])}@${String(params["executionContextId"])}` } };
      case "Runtime.callFunctionOn": {
        const idParts = String(params["objectId"]).slice(5).split("@");
        const backendNodeId = Number(idParts[0] ?? "");
        const contextId = idParts[1] === undefined ? undefined : Number(idParts[1]);
        const declaration = String(params["functionDeclaration"]);
        if (typeof contextId !== "number" || !Number.isFinite(contextId)) {
          // DOM.resolveNode without a context: the frame's main world.
          const kind = declaration.includes("recordingMainWorldHook") ? "install" : declaration.includes("Main\"]") ? "uninstall" : "other";
          mainWorldCalls.push({ sessionId, backendNodeId, kind });
          return { result: { value: true } };
        }
        const frame = contexts.get(contextId);
        const declared = /\.(\w+)\(this\)/u.exec(declaration)?.[1] ?? "?";
        nodeCalls.push({ frameId: frame?.frameId ?? "?", method: declared, backendNodeId });
        helperCalls.push({ frameId: frame?.frameId ?? "?", method: declared, args: [backendNodeId] });
        // Like the page: a root is new (frame.adopt) once, then known; addRoot makes it known too.
        const rootKey = `${frame?.frameId}:${backendNodeId}`;
        if (declared === "addRoot") adopted.add(rootKey);
        if (declared !== "adopt") return { result: { value: true } };
        const known = adopted.has(rootKey);
        adopted.add(rootKey);
        return { result: { value: known ? "kept" : (frame?.adopt ?? "kept") } };
      }
      case "DOM.getFrameOwner": {
        const frame = frameOf(String(params["frameId"]));
        if (frame?.ownerBackendNodeId === undefined) throw new Error("no owner");
        return { backendNodeId: frame.ownerBackendNodeId };
      }
      case "Page.getLayoutMetrics": return page.layoutMetrics ?? {};
      case "Page.captureScreenshot": {
        if (page.captureScreenshot) return await page.captureScreenshot();
        return {};
      }
      default:
        return {};
    }
  });
  const debuggee = {
    isAttached: () => attached,
    attach: mock.fn(() => {
      attached = true;
    }),
    detach: mock.fn(() => {
      attached = false;
    }),
    sendCommand,
    on: mock.fn((event: string, listener: MessageListener) => {
      if (event === "message") listeners.add(listener);
    }),
    off: mock.fn((event: string, listener: MessageListener) => {
      if (event === "message") listeners.delete(listener);
    }),
  };
  return {
    debuggee,
    commands,
    helperCalls,
    nodeCalls,
    mainWorldCalls,
    /** An event from the browser (Target.attachedToTarget, Page.frameNavigated, ...). */
    emit,
    /** From now on the frame's verify calls answer these (the last one repeats). */
    setVerify: (frameId: string, answers: ReadonlyArray<FrameVerification>) => {
      verifyAnswers.set(frameId, answers);
      verifyCounts.set(frameId, 0);
    },
    methods: () => commands.map((command) => command.method),
    autoAttachCalls: () =>
      commands
        .filter((command) => command.method === "Target.setAutoAttach")
        .map((command) => ({ autoAttach: command.params["autoAttach"], sessionId: command.sessionId })),
    listenerCount: () => listeners.size,
    /** The frame navigated: its isolated world is gone. */
    loseContext: (frameId: string) => {
      lostFrames.add(frameId);
    },
  };
};

export const TOP_FRAME: FakeFrame = { frameId: "top", fields: [{ value: "visible-text" }], texts: ["Hello"] };

export const pngImage = (png: Buffer) => ({ toPNG: () => png, isEmpty: () => false });

/** A registered-ready guest whose debugger is the fake CDP and whose capturePage the test scripts. */
export const makeCaptureGuest = (options: {
  readonly id?: number;
  readonly capturePage: () => Promise<{ toPNG(): Uint8Array }>;
  readonly cdp?: ReturnType<typeof makeFakeCdp>;
  readonly host?: unknown;
}) => {
  const cdp = options.cdp ?? makeFakeCdp({ frames: [TOP_FRAME] });
  const id = options.id ?? 42;
  const wc = {
    id,
    mainFrame: { routingId: id },
    hostWebContents: options.host ?? makeTestHostWebContents(),
    isDestroyed: () => false,
    getType: () => "webview",
    getURL: () => "https://example.com",
    getTitle: () => "Example",
    isLoadingMainFrame: () => false,
    isDevToolsOpened: () => false,
    getZoomFactor: () => 1,
    setZoomFactor: mock.fn(),
    setAudioMuted: mock.fn(),
    isCurrentlyAudible: () => false,
    isFocused: () => true,
    focusedFrame: {} as object | null,
    session: { on: mock.fn(), off: mock.fn() },
    on: mock.fn(),
    off: mock.fn(),
    once: mock.fn(),
    ipc: { on: mock.fn(), off: mock.fn() },
    send: mock.fn(),
    navigationHistory: { canGoBack: () => false, canGoForward: () => false },
    setIgnoreMenuShortcuts: mock.fn(),
    setWindowOpenHandler: mock.fn(),
    setBackgroundThrottling: mock.fn((_enabled: boolean) => undefined),
    capturePage: mock.fn(options.capturePage),
    debugger: cdp.debuggee,
  };
  return { wc, cdp };
};

/** The artifact port with an in-memory file system. */
export const makeArtifactPort = (directory = "/tmp/t3/dev/browser-artifacts") => {
  let uuid = 0;
  const writeFile = mock.fn(async (_path: string, _data: Uint8Array) => undefined);
  const makeDirectory = mock.fn(async (_directory: string) => undefined);
  const showItemInFolder = mock.fn((_path: string) => undefined);
  const writeClipboardPng = mock.fn(async (_png: Uint8Array) => undefined);
  const loadImage = mock.fn((_path: string): { isEmpty(): boolean; toPNG(): Uint8Array } => ({
    isEmpty: () => false,
    toPNG: () => Buffer.from("png"),
  }));
  return {
    directory,
    makeDirectory,
    writeFile,
    // v1's fixed test uuids differ in their first 8 characters.
    randomUUID: () => `${(++uuid).toString(16).padStart(8, "0")}-0000-4000-8000-000000000000`,
    showItemInFolder,
    loadImage,
    writeClipboardPng,
  };
};
