// Fakes for the preview manager tests (lane P3-B): GOAT v1 apps/desktop/src/preview/Manager.testkit.ts @ 916b5ccc1b2
// (makeTestPreviewWebContents, makeFaviconWebContents, makeSourcePng, makeChangeSignal, flushMicrotasks,
// makeAttachingGuest) on node:test's mock instead of vitest, plus a manual clock and the injected port that stands
// in for electron (tests never import electron).
import { mock } from "node:test";
import { createPreviewManager } from "../preview/Manager.ts";
import type { PreviewPort } from "../preview/previewPort.ts";

export type Fn = ReturnType<typeof mock.fn>;

/** A manual clock: timers fire only when a test advances time. */
export const makeClock = (start = Date.UTC(2026, 10, 29)) => {
  let now = start;
  let nextId = 1;
  const timers = new Map<number, { readonly at: number; readonly callback: () => void }>();
  return {
    now: () => now,
    setTimeout: (callback: () => void, delayMs: number): unknown => {
      const id = nextId++;
      timers.set(id, { at: now + Math.max(0, delayMs), callback });
      return id;
    },
    clearTimeout: (handle: unknown) => {
      timers.delete(handle as number);
    },
    advance: (ms: number) => {
      const target = now + ms;
      for (;;) {
        let due: [number, { readonly at: number; readonly callback: () => void }] | undefined;
        for (const entry of timers) if (entry[1].at <= target && (!due || entry[1].at < due[1].at)) due = entry;
        if (!due) break;
        timers.delete(due[0]);
        now = due[1].at;
        due[1].callback();
      }
      now = target;
    },
  };
};

export const makeTestPort = (platform: NodeJS.Platform = "darwin") => {
  const clock = makeClock();
  const logs: string[] = [];
  let fromId: (id: number) => unknown = () => null;
  const port: PreviewPort = {
    fromId: (id) => fromId(id) as Electron.WebContents | null,
    platform,
    now: clock.now,
    setTimeout: clock.setTimeout,
    clearTimeout: clock.clearTimeout,
    log: (line) => logs.push(line),
  };
  return {
    port,
    clock,
    logs,
    setFromId: (next: (id: number) => unknown) => {
      fromId = next;
    },
  };
};

export const makeTestManager = (platform: NodeJS.Platform = "darwin") => {
  const kit = makeTestPort(platform);
  return { ...kit, manager: createPreviewManager(kit.port) };
};

/** v1 flushMicrotasks: detached promise chains get a fixed number of turns. */
export const flush = async (turns = 30) => {
  for (let turn = 0; turn < turns; turn++) await Promise.resolve();
};

export const makeTestHostWebContents = () => ({
  id: 7,
  mainFrame: { frameTreeNodeId: 7 },
  isDestroyed: () => false,
  send: mock.fn(),
  focus: mock.fn(),
});

const makeDebugger = () => ({
  isAttached: () => false,
  attach: mock.fn(),
  detach: mock.fn(),
  sendCommand: mock.fn(async (method: string, _params?: unknown): Promise<unknown> =>
    method === "DOM.getDocument" ? { root: { nodeId: 1 } } : undefined,
  ),
  on: mock.fn(),
  off: mock.fn(),
});

export const makeTestPreviewWebContents = (id = 42, hostWebContents: unknown = makeTestHostWebContents()) => ({
  id,
  mainFrame: { routingId: id },
  hostWebContents,
  isDestroyed: () => false,
  getType: () => "webview",
  getURL: () => "https://example.com",
  getTitle: () => "Example",
  isLoadingMainFrame: () => false,
  isDevToolsOpened: () => false,
  reload: mock.fn(),
  reloadIgnoringCache: mock.fn(),
  stop: mock.fn(),
  loadURL: mock.fn(async (_url: string) => undefined),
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
  navigationHistory: { canGoBack: () => false, canGoForward: () => false, goBack: mock.fn(), goForward: mock.fn() },
  setIgnoreMenuShortcuts: mock.fn(),
  setWindowOpenHandler: mock.fn(),
  openDevTools: mock.fn(),
  debugger: makeDebugger(),
});

/** A guest whose listeners are kept by event name (last one wins, as v1's fixture). */
export const makeListenedWebContents = (id = 42) => {
  const listeners = new Map<string, (...args: never[]) => void>();
  const ipcListeners = new Map<string, (...args: never[]) => void>();
  const addListener = (event: string, listener: (...args: never[]) => void) => {
    const previous = listeners.get(event);
    listeners.set(event, (...args) => {
      previous?.(...args);
      listener(...args);
    });
  };
  const webContents = Object.assign(makeTestPreviewWebContents(id), {
    on: mock.fn((event: string, listener: (...args: never[]) => void) => {
      addListener(event, listener);
    }),
    once: mock.fn((event: string, listener: (...args: never[]) => void) => {
      addListener(event, listener);
    }),
    ipc: {
      on: mock.fn((channel: string, listener: (...args: never[]) => void) => {
        ipcListeners.set(channel, listener);
      }),
      off: mock.fn(),
    },
  });
  return { listeners, ipcListeners, webContents };
};

export const makeSourcePng = (width = 1, height = 1): Buffer => {
  const buffer = Buffer.alloc(24);
  Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]).copy(buffer);
  buffer.writeUInt32BE(width, 16);
  buffer.writeUInt32BE(height, 20);
  return buffer;
};

const TEST_FAVICON = "data:image/png;base64,cG5n";

// Electron mocks and state subscribers call `notify`, so a wait re-checks its
// predicate exactly when the state it reads changes.
export const makeChangeSignal = () => {
  const waiters = new Set<() => void>();
  return {
    notify: () => {
      for (const wake of [...waiters]) wake();
    },
    until: (predicate: () => boolean) =>
      new Promise<void>((resolve) => {
        if (predicate()) return resolve();
        const wake = () => {
          if (!predicate()) return;
          waiters.delete(wake);
          resolve();
        };
        waiters.add(wake);
      }),
  };
};
type ChangeSignal = ReturnType<typeof makeChangeSignal>;

export const makeFaviconWebContents = (options?: {
  readonly changes?: ChangeSignal;
  readonly fetch?: (url: string, init?: RequestInit) => Promise<Response>;
  readonly id?: number;
  readonly url?: string;
  readonly host?: unknown;
}) => {
  const sourcePng = makeSourcePng();
  const listeners = new Map<string, (...args: never[]) => void>();
  let currentUrl = options?.url ?? "http://localhost:3200/";
  let destroyed = false;
  let loading = false;
  const fetchImpl =
    options?.fetch ??
    (async () => new Response(new Uint8Array(sourcePng), { headers: { "content-type": "image/png" } }));
  const fetch = mock.fn((url: string, init?: RequestInit) => {
    const response = fetchImpl(url, init);
    options?.changes?.notify();
    return response;
  });
  const executeJavaScriptInIsolatedWorld = mock.fn(() => {
    options?.changes?.notify();
    return Promise.resolve(TEST_FAVICON);
  });
  const off = mock.fn();
  const debuggerOff = mock.fn();
  const webContents = {
    id: options?.id ?? 42,
    mainFrame: { routingId: options?.id ?? 42 },
    hostWebContents: options?.host,
    isDestroyed: () => destroyed,
    getType: () => "webview",
    getURL: () => currentUrl,
    getTitle: () => "Preview",
    isLoadingMainFrame: () => loading,
    isDevToolsOpened: () => false,
    getZoomFactor: () => 1,
    setZoomFactor: mock.fn(),
    setAudioMuted: mock.fn(),
    isCurrentlyAudible: () => false,
    reload: mock.fn(),
    reloadIgnoringCache: mock.fn(),
    loadURL: mock.fn(async (url: string) => {
      currentUrl = url;
    }),
    on: mock.fn((event: string, listener: (...args: never[]) => void) => {
      listeners.set(event, listener);
    }),
    once: mock.fn((event: string, listener: (...args: never[]) => void) => {
      listeners.set(event, listener);
    }),
    off,
    ipc: { on: mock.fn(), off: mock.fn() },
    send: mock.fn(),
    session: { fetch, on: mock.fn(), off: mock.fn() },
    navigationHistory: { canGoBack: () => false, canGoForward: () => false },
    isFocused: mock.fn(() => true),
    focusedFrame: {} as object | null,
    setIgnoreMenuShortcuts: mock.fn(),
    setWindowOpenHandler: mock.fn(),
    executeJavaScriptInIsolatedWorld,
    debugger: {
      isAttached: () => false,
      attach: mock.fn(),
      sendCommand: mock.fn(async () => undefined),
      on: mock.fn(),
      off: debuggerOff,
    },
  };
  return {
    executeJavaScriptInIsolatedWorld,
    fetch,
    debuggerOff,
    listeners,
    off,
    setDestroyed: (value: boolean) => {
      destroyed = value;
    },
    setLoading: (value: boolean) => {
      loading = value;
    },
    setUrl: (url: string) => {
      currentUrl = url;
    },
    webContents,
  };
};

export const makeAttachingGuest = (id: number) => {
  const listeners = new Map<string, () => void>();
  let attachCount = 0;
  let detachCount = 0;
  let chromiumDetaches = 0;
  const attach = mock.fn(() => {
    attachCount += 1;
  });
  const detach = mock.fn(() => {
    detachCount += 1;
  });
  const sendCommand = mock.fn(async (_method: string, _params?: unknown): Promise<unknown> => undefined);
  const detachListeners = new Set<() => void>();
  let destroyed = false;
  const wc = {
    id,
    isDestroyed: () => destroyed,
    isDevToolsOpened: () => {
      if (destroyed) throw new TypeError("Object has been destroyed");
      return false;
    },
    getType: () => "webview",
    getURL: () => "http://localhost:5173/README.md",
    getTitle: () => "README.md",
    isLoadingMainFrame: () => true,
    getZoomFactor: () => 1,
    setZoomFactor: mock.fn(),
    setAudioMuted: mock.fn(),
    isCurrentlyAudible: () => false,
    on: mock.fn(),
    off: mock.fn(),
    once: (event: string, listener: () => void) => {
      listeners.set(event, listener);
    },
    session: { on: mock.fn(), off: mock.fn() },
    ipc: { on: mock.fn(), off: mock.fn() },
    send: mock.fn(),
    navigationHistory: { canGoBack: () => false, canGoForward: () => false },
    setIgnoreMenuShortcuts: mock.fn(),
    setWindowOpenHandler: mock.fn(),
    debugger: {
      isAttached: () => attachCount > detachCount + chromiumDetaches,
      attach,
      detach,
      sendCommand,
      on: (event: string, listener: () => void) => {
        if (event === "detach") detachListeners.add(listener);
      },
      off: (event: string, listener: () => void) => {
        if (event === "detach") detachListeners.delete(listener);
      },
    },
  };
  return {
    wc,
    attach,
    detach,
    sendCommand,
    /** Chromium dropping the debugger without a detach() call. */
    chromiumDetach: () => {
      chromiumDetaches += 1;
      // Snapshot like an EventEmitter, so a listener added during emit waits for the next one.
      for (const listener of Array.from(detachListeners)) listener();
    },
    destroy: () => {
      destroyed = true;
      listeners.get("destroyed")?.();
    },
  };
};

/** Arguments of every call of a node:test mock. */
export const calls = (fn: unknown): unknown[][] =>
  (fn as Fn).mock.calls.map((call) => call.arguments as unknown[]);
