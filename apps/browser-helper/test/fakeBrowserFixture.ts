import type { AgentTabRef, LogKind, ObservedDialog } from "../src/observation.ts";
import type {
  BrowserContextLike,
  BrowserLauncher,
  BrowserLike,
  PageDialogHandle,
  PageLike,
  PageRequestFailedInfo,
} from "../src/pageAdapter.ts";
import { TabManager } from "../src/tabManager.ts";

/** The agent browser policy every protocol tab_request carries (Track 6A-2): access on, nothing blocked. */
export const OPEN_POLICY = { generation: 0, agentAccess: true, blockedBrowserHosts: [] as string[] };

/** One in-page fill call as the page received it: the target object, the function source and the typed arguments. */
export interface FakeFillCall {
  readonly objectId: string;
  readonly functionDeclaration: string;
  readonly args: ReadonlyArray<unknown>;
}

export class FakePage implements PageLike {
  currentUrl = "about:blank";
  currentTitle = "Fake Page";
  closed = false;
  readonly actions: string[] = [];
  mouseClickHook: ((x: number, y: number) => Promise<void> | void) | null = null;
  getElementCenterHook: ((id: number) => Promise<void> | void) | null = null;
  goBackHook: (() => Promise<boolean> | boolean) | null = null;
  evaluateHook:
    | ((
        expression: string,
        timeoutMs: number,
      ) => Promise<{ readonly ok: true; readonly value: unknown } | { readonly ok: false; readonly reason: "expired" | "unavailable" }>)
    | null = null;
  liveFrameHook:
    | ((
        timeoutMs: number,
        options: { readonly maxWidth: number; readonly quality: number; readonly maxBytes: number },
      ) => Promise<{ readonly jpeg: Buffer; readonly width: number; readonly height: number }>)
    | null = null;
  private consoleHandlers: Array<(kind: LogKind, text: string) => void> = [];
  private errorHandlers: Array<(msg: string) => void> = [];
  private failHandlers: Array<(info: PageRequestFailedInfo) => void> = [];
  private dialogHandlers: Array<(dialog: PageDialogHandle) => void> = [];
  private navHandlers: Array<(url: string) => void> = [];
  private closeHandlers: Array<() => void> = [];
  private navStack: string[] = ["about:blank"];
  private navIdx = 0;
  /** CDP identity of the committed document: a new loaderId per cross-document load, one id per history entry. */
  private docSeq = 1;
  private entrySeq = 1;
  private entryIds: number[] = [1];
  /** The in-page fill function's return value for one Runtime.callFunctionOn (throw to fail the CDP call). */
  fillHook: ((call: FakeFillCall) => unknown) | null = null;
  readonly fillCalls: FakeFillCall[] = [];

  get loaderId(): string {
    return `fake-loader-${this.docSeq}`;
  }

  get historyEntryId(): number {
    return this.entryIds[this.navIdx] ?? 0;
  }

  url(): string {
    return this.currentUrl;
  }

  async title(): Promise<string> {
    return this.currentTitle;
  }

  async goto(url: string): Promise<void> {
    this.actions.push(`goto:${url}`);
    if (url.split("#")[0] !== this.currentUrl.split("#")[0]) this.docSeq += 1;
    this.currentUrl = url;
    this.currentTitle = `Title ${url}`;
    this.navStack = this.navStack.slice(0, this.navIdx + 1);
    this.entryIds = this.entryIds.slice(0, this.navIdx + 1);
    this.navStack.push(url);
    this.entrySeq += 1;
    this.entryIds.push(this.entrySeq);
    this.navIdx = this.navStack.length - 1;
  }

  async goBack(): Promise<boolean> {
    if (this.goBackHook) return this.goBackHook();
    if (this.navIdx <= 0) return false;
    this.navIdx -= 1;
    this.docSeq += 1;
    this.currentUrl = this.navStack[this.navIdx] ?? "about:blank";
    this.currentTitle = `Title ${this.currentUrl}`;
    this.actions.push(`back:${this.currentUrl}`);
    return true;
  }

  async goForward(): Promise<boolean> {
    if (this.navIdx >= this.navStack.length - 1) return false;
    this.navIdx += 1;
    this.docSeq += 1;
    this.currentUrl = this.navStack[this.navIdx] ?? "about:blank";
    this.currentTitle = `Title ${this.currentUrl}`;
    this.actions.push(`forward:${this.currentUrl}`);
    return true;
  }

  async reload(_timeoutMs?: number, _signal?: AbortSignal, options?: { readonly ignoreCache?: boolean }): Promise<void> {
    this.actions.push(options?.ignoreCache === true ? "reload:ignoreCache" : "reload");
    this.docSeq += 1;
  }

  async close(): Promise<void> {
    if (this.closed) return;
    this.closed = true;
    for (const h of this.closeHandlers) h();
  }

  isClosed(): boolean {
    return this.closed;
  }

  viewportSize(): { readonly width: number; readonly height: number } {
    return { width: 1440, height: 900 };
  }

  onConsole(handler: (kind: LogKind, text: string) => void): void {
    this.consoleHandlers.push(handler);
  }
  onPageError(handler: (message: string) => void): void {
    this.errorHandlers.push(handler);
  }
  onRequestFailed(handler: (info: PageRequestFailedInfo) => void): void {
    this.failHandlers.push(handler);
  }
  onDialog(handler: (dialog: PageDialogHandle) => void): void {
    this.dialogHandlers.push(handler);
  }
  onMainFrameNavigated(handler: (url: string) => void): void {
    this.navHandlers.push(handler);
  }
  onClose(handler: () => void): void {
    this.closeHandlers.push(handler);
  }

  emitConsole(kind: LogKind, text: string): void {
    for (const h of this.consoleHandlers) h(kind, text);
  }
  emitDialog(dialog: PageDialogHandle): void {
    for (const h of this.dialogHandlers) h(dialog);
  }
  emitNav(url: string): void {
    this.currentUrl = url;
    for (const h of this.navHandlers) h(url);
  }

  async collectObservationDraft(input: {
    readonly ref: AgentTabRef;
    readonly surfaceGeneration: number;
    readonly maxElements: number;
    readonly dialog?: ObservedDialog;
  }) {
    return {
      ref: input.ref,
      surfaceGeneration: input.surfaceGeneration,
      url: this.currentUrl,
      title: this.currentTitle,
      ...(input.dialog ? { dialog: input.dialog } : {}),
      frames: [{ frameId: "main", parentFrameId: null, url: this.currentUrl }],
      elements: [
        {
          frameId: "main",
          backendNodeId: 1,
          parentBackendNodeId: null,
          role: "button",
          name: "Submit",
          bounds: { x: 10, y: 10, width: 80, height: 30 },
        },
        {
          frameId: "main",
          backendNodeId: 2,
          parentBackendNodeId: null,
          role: "textbox",
          name: "Password",
          field: { kind: "password" as const, filled: true, required: true },
          sensitive: true,
          bounds: { x: 10, y: 50, width: 120, height: 30 },
        },
        {
          frameId: "main",
          backendNodeId: 3,
          parentBackendNodeId: null,
          role: "paragraph",
          text: "Token Bearer supersecret1234567890 and key sk-proj-abcdefghijklmnopqrstuv",
          bounds: { x: 10, y: 90, width: 300, height: 20 },
        },
      ],
    };
  }

  async querySelectorBackendId(selector: string): Promise<number | null> {
    if (selector === "#submit") return 1;
    if (selector === "#missing") return null;
    return 1;
  }

  async getElementCenterByBackendId(id: number): Promise<{ readonly x: number; readonly y: number } | null> {
    if (this.getElementCenterHook) await this.getElementCenterHook(id);
    return id === 1 ? { x: 50, y: 25 } : null;
  }

  async getElementCenterBySelector(selector: string): Promise<{ readonly x: number; readonly y: number } | null> {
    return selector === "#submit" ? { x: 50, y: 25 } : null;
  }

  async mouseMove(x: number, y: number): Promise<void> {
    this.actions.push(`move:${x},${y}`);
  }
  async mouseClick(x: number, y: number): Promise<void> {
    this.actions.push(`click:${x},${y}`);
    if (this.mouseClickHook) await this.mouseClickHook(x, y);
  }
  public scrollOffsetsHook:
    | ((x: number, y: number) => Promise<{ readonly windowX: number; readonly windowY: number; readonly innerLeft: number; readonly innerTop: number } | null>)
    | null = null;
  public scrollAtPointHook: ((x: number, y: number, dx: number, dy: number) => Promise<boolean>) | null = null;

  async mouseWheel(x: number, y: number, dx: number, dy: number): Promise<void> {
    this.actions.push(`wheel:${x},${y},${dx},${dy}`);
  }
  async scrollOffsetsAtPoint(
    x: number,
    y: number,
  ): Promise<{ readonly windowX: number; readonly windowY: number; readonly innerLeft: number; readonly innerTop: number } | null> {
    if (this.scrollOffsetsHook) return this.scrollOffsetsHook(x, y);
    return null;
  }
  async scrollAtPoint(x: number, y: number, dx: number, dy: number): Promise<boolean> {
    this.actions.push(`scrollBy:${x},${y},${dx},${dy}`);
    if (this.scrollAtPointHook) return this.scrollAtPointHook(x, y, dx, dy);
    return true;
  }
  async mouseDrag(from: { readonly x: number; readonly y: number }, to: { readonly x: number; readonly y: number }): Promise<void> {
    this.actions.push(`drag:${from.x},${from.y}->${to.x},${to.y}`);
  }
  async insertText(text: string): Promise<void> {
    this.actions.push(`insert:${text}`);
  }
  async pressKey(key: string): Promise<void> {
    this.actions.push(`key:${key}`);
  }
  async setValueByBackendId(id: number, text: string): Promise<"ok" | "not_found" | "not_editable"> {
    this.actions.push(`setValue:${id}:${text}`);
    return "ok";
  }
  async selectOptionByBackendId(id: number, opts: { readonly value?: string; readonly label?: string }): Promise<"ok" | "field_mismatch" | "not_found"> {
    this.actions.push(`select:${id}:${opts.value ?? opts.label ?? ""}`);
    return "ok";
  }
  async selectTextByBackendId(id: number): Promise<"ok" | "not_found"> {
    this.actions.push(`selectText:${id}`);
    return "ok";
  }
  async uploadFilesByBackendId(id: number, files: ReadonlyArray<string>): Promise<"ok" | "field_mismatch" | "params_not_allowed"> {
    this.actions.push(`upload:${id}:${files.join(",")}`);
    return "ok";
  }
  cdpCalls: Array<{ readonly method: string; readonly params?: Readonly<Record<string, unknown>> }> = [];
  probeEditableHook?: (x: number, y: number) => boolean;
  async sendCdp(method: string, params?: Readonly<Record<string, unknown>>): Promise<unknown> {
    this.cdpCalls.push({ method, ...(params ? { params } : {}) });
    switch (method) {
      case "Page.getFrameTree":
        return { frameTree: { frame: { loaderId: this.loaderId } } };
      case "Page.getNavigationHistory":
        return { currentIndex: this.navIdx, entries: this.navStack.map((url, i) => ({ id: this.entryIds[i], url })) };
      case "Runtime.evaluate":
        return params?.["expression"] === "document" ? { result: { objectId: "fake-document" } } : {};
      case "DOM.resolveNode":
        return { object: { objectId: `fake-node-${String(params?.["backendNodeId"])}` } };
      case "Runtime.callFunctionOn": {
        const rawArgs = Array.isArray(params?.["arguments"]) ? (params["arguments"] as ReadonlyArray<{ value?: unknown }>) : [];
        const call: FakeFillCall = {
          objectId: String(params?.["objectId"]),
          functionDeclaration: String(params?.["functionDeclaration"]),
          args: rawArgs.map((arg) => arg.value),
        };
        this.fillCalls.push(call);
        if (this.fillHook) return { result: { value: await this.fillHook(call) } };
        const payload = call.args[1];
        return {
          result: {
            value: {
              status: "ok",
              delivery: "complete",
              ...(payload !== null && typeof payload === "object" ? { filledFields: Object.keys(payload) } : {}),
            },
          },
        };
      }
      default:
        return {};
    }
  }
  async probeEditableAtPoint(x: number, y: number): Promise<boolean> {
    return this.probeEditableHook ? this.probeEditableHook(x, y) : false;
  }
  async screenshotPng(): Promise<{ readonly png: Buffer; readonly width: number; readonly height: number }> {
    return { png: Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]), width: 1440, height: 900 };
  }
  async screenshotLiveFrame(
    timeoutMs: number,
    options: { readonly maxWidth: number; readonly quality: number; readonly maxBytes: number },
  ): Promise<{ readonly jpeg: Buffer; readonly width: number; readonly height: number }> {
    if (this.liveFrameHook) return this.liveFrameHook(timeoutMs, options);
    const width = Math.min(options.maxWidth, 960);
    const height = Math.max(1, Math.round((width * 900) / 1440));
    return { jpeg: Buffer.from([0xff, 0xd8, 0xff, 0xe0, 0x00, 0x10, 0xff, 0xd9]), width, height };
  }
  async evaluateExpression(
    expression: string,
    timeoutMs: number,
  ): Promise<
    | { readonly ok: true; readonly value: unknown }
    | { readonly ok: false; readonly reason: "expired" | "unavailable" }
  > {
    this.actions.push(`eval:${expression}`);
    if (this.evaluateHook) return this.evaluateHook(expression, timeoutMs);
    return { ok: true, value: expression === "undef" ? undefined : { ok: true } };
  }
}

export function createFakeBrowserHarness() {
  let launches = 0;
  let browserCloses = 0;
  const pages: FakePage[] = [];
  let activeDisconnect: (() => void) | null = null;
  let connected = false;

  const launcher: BrowserLauncher = async () => {
    launches += 1;
    connected = true;
    const browser: BrowserLike = {
      async newContext(): Promise<BrowserContextLike> {
        return {
          async newPage(): Promise<PageLike> {
            const p = new FakePage();
            pages.push(p);
            return p;
          },
          async close(): Promise<void> {
            return undefined;
          },
        };
      },
      async close(): Promise<void> {
        connected = false;
        browserCloses += 1;
      },
      isConnected: () => connected,
      onDisconnected(handler: () => void): void {
        activeDisconnect = handler;
      },
    };
    return browser;
  };

  return {
    launcher,
    pages,
    get launches() {
      return launches;
    },
    get browserCloses() {
      return browserCloses;
    },
    simulateCrash() {
      connected = false;
      activeDisconnect?.();
    },
  };
}

export function createManager(opts?: {
  maxTabsPerThread?: number;
  maxTabsTotal?: number;
  idleTimeoutMs?: number;
  maxKeptTtlMs?: number;
  wallNow?: () => number;
  monotonicNow?: () => number;
  available?: boolean;
}) {
  const harness = createFakeBrowserHarness();
  const available = opts?.available ?? true;
  const manager = new TabManager({
    maxTabsPerThread: opts?.maxTabsPerThread ?? 8,
    maxTabsTotal: opts?.maxTabsTotal ?? 32,
    ...(opts?.idleTimeoutMs !== undefined ? { idleTimeoutMs: opts.idleTimeoutMs } : {}),
    ...(opts?.maxKeptTtlMs !== undefined ? { maxKeptTtlMs: opts.maxKeptTtlMs } : {}),
    sweepIntervalMs: 0,
    discoveryOptions: {
      executablePath: available ? "/fake/chromium" : "/missing/chromium",
      existsSync: (p) => available && p === "/fake/chromium",
      playwrightExecutablePath: () => undefined,
    },
    browserLauncher: harness.launcher,
    ...(opts?.wallNow ? { wallNow: opts.wallNow } : {}),
    ...(opts?.monotonicNow ? { monotonicNow: opts.monotonicNow } : {}),
  });
  return { manager, harness };
}
