import { chromium, type Browser, type BrowserContext, type CDPSession, type Dialog, type Page } from "playwright-core";
import {
  evaluateExpressionWithTermination,
  isCenterPoint,
  isHiddenAfterScroll,
  isStaleContextError,
  mapConsoleKind,
  mapDialogType,
  normalizePlaywrightKey,
  parseJpegDimensions,
  parsePngDimensions,
  reloadIgnoringCache,
} from "./pageAdapterUtils.ts";
export { evaluateExpressionWithTermination, parseJpegDimensions, parsePngDimensions };
import {
  createGuardedPlaywrightContext,
  type GuardedContextHandle,
} from "./contextEgressGuard.ts";
import {
  DOM_COLLECT_SENSITIVE_VALUES_SCRIPT,
  type DynamicCookieEntry,
  type DynamicSecretsSnapshot,
} from "./dynamicSecrets.ts";
import { DOM_CENTER_BY_ID_SCRIPT, DOM_CENTER_BY_SELECTOR_SCRIPT, DOM_CHECK_FILE_INPUT_BY_ID_SCRIPT, DOM_FOCUS_EDITABLE_BY_ID_SCRIPT, DOM_GET_ELEMENT_BY_ID_SCRIPT, DOM_OBSERVE_SCRIPT, DOM_QUERY_SELECTOR_SCRIPT, type DomObserveQuery, DOM_SELECT_OPTION_BY_ID_SCRIPT, DOM_SELECT_TEXT_BY_ID_SCRIPT } from "./domScripts.ts";
import type { AgentTabRef, LogKind, ObservationDraft, ObservationDraftElement, ObservedDialog, ObservedFrame } from "./observation.ts";
import { createChildFrameTracker, type RawObserveResult } from "./pageFrames.ts";
import { buildShadowScrollAtPointExpression, buildShadowScrollOffsetsExpression, parseShadowScrollOffsets } from "./shadowScroll.ts";
import { EDITABLE_AT_POINT_SCRIPT } from "./liveControl.ts";
import { prepareScreenshotRedaction, runWithSubframeSettleRetry } from "./screenshotRedaction.ts";
import { createPageWitnessMethods } from "./pageWitness.ts";
import type { PageActionWitness, PageWaitArgs, PageWaitResult, PageWitnessArgs } from "@goat2/secret-redaction";

export type ModifierKey = "alt" | "ctrl" | "meta" | "shift";

export interface PageDialogHandle {
  readonly type: "alert" | "confirm" | "prompt" | "beforeunload";
  readonly message: string;
  accept(promptText?: string): Promise<void>;
  dismiss(): Promise<void>;
}

export interface PageRequestFailedInfo {
  readonly method: string;
  readonly url: string;
  readonly failureText: string;
  readonly status?: number;
}

export interface PageLike {
  url(): string;
  title(): Promise<string>;
  goto(url: string, timeoutMs: number, signal?: AbortSignal): Promise<void>;
  goBack(timeoutMs: number, signal?: AbortSignal): Promise<boolean>;
  goForward(timeoutMs: number, signal?: AbortSignal): Promise<boolean>;
  reload(timeoutMs: number, signal?: AbortSignal, options?: { readonly ignoreCache?: boolean }): Promise<void>;
  close(): Promise<void>;
  isClosed(): boolean;
  viewportSize(): { readonly width: number; readonly height: number };

  onConsole(handler: (kind: LogKind, text: string) => void): void;
  onPageError(handler: (message: string) => void): void;
  onRequestFailed(handler: (info: PageRequestFailedInfo) => void): void;
  onDialog(handler: (dialog: PageDialogHandle) => void): void;
  onMainFrameNavigated(handler: (url: string) => void): void;
  onDocumentReplaced?(handler: () => void): void;
  onClose(handler: () => void): void;

  collectObservationDraft(input: {
    readonly ref: AgentTabRef;
    readonly surfaceGeneration: number;
    readonly maxElements: number;
    readonly dialog?: ObservedDialog;
    readonly query?: DomObserveQuery;
  }): Promise<ObservationDraft>;
  querySelectorBackendId(selector: string): Promise<number | null>;
  getElementCenterByBackendId(backendNodeId: number): Promise<{ readonly x: number; readonly y: number } | null>;
  getElementCenterBySelector(selector: string): Promise<{ readonly x: number; readonly y: number } | null>;

  mouseMove(x: number, y: number): Promise<void>;
  mouseClick(
    x: number,
    y: number,
    options: {
      readonly button: "left" | "right";
      readonly clickCount: number;
      readonly modifiers: ReadonlyArray<ModifierKey>;
    },
  ): Promise<void>;
  mouseWheel(x: number, y: number, deltaX: number, deltaY: number): Promise<void>;
  scrollOffsetsAtPoint?(
    x: number,
    y: number,
  ): Promise<{ readonly windowX: number; readonly windowY: number; readonly innerLeft: number; readonly innerTop: number } | null>;
  scrollAtPoint?(x: number, y: number, deltaX: number, deltaY: number): Promise<boolean>;
  mouseDrag(
    from: { readonly x: number; readonly y: number },
    to: { readonly x: number; readonly y: number },
  ): Promise<void>;
  /** Presses at the first point, moves through the rest in steps each, releases at the last; "stopped" released early. */
  mouseDragPath?(points: ReadonlyArray<{ readonly x: number; readonly y: number }>, opts: { readonly steps: number; readonly shouldStop: () => boolean }): Promise<"done" | "stopped">;
  insertText(text: string): Promise<void>;
  pressKey(key: string, modifiers: ReadonlyArray<ModifierKey>): Promise<void>;
  setValueByBackendId(backendNodeId: number, text: string, signal?: AbortSignal): Promise<"ok" | "not_found" | "not_editable">;
  selectOptionByBackendId(
    backendNodeId: number,
    options: { readonly value?: string; readonly label?: string },
  ): Promise<"ok" | "field_mismatch" | "not_found">;
  selectTextByBackendId(
    backendNodeId: number,
    options: {
      readonly text: string;
      readonly occurrence: number;
      readonly prefix: string;
      readonly suffix: string;
      readonly selection: "text" | "cursor_before" | "cursor_after";
    },
  ): Promise<"ok" | "not_found">;
  uploadFilesByBackendId(
    backendNodeId: number,
    files: ReadonlyArray<string>,
  ): Promise<"ok" | "field_mismatch" | "params_not_allowed">;
  screenshotPng(
    timeoutMs: number,
    options?: { readonly filledSecrets?: ReadonlyArray<string>; readonly signal?: AbortSignal },
  ): Promise<{ readonly png: Buffer; readonly width: number; readonly height: number }>;
  screenshotLiveFrame?(
    timeoutMs: number,
    options: { readonly maxWidth: number; readonly quality: number; readonly maxBytes: number },
  ): Promise<{ readonly jpeg: Buffer; readonly width: number; readonly height: number }>;
  sendCdp?(method: string, params?: Readonly<Record<string, unknown>>): Promise<unknown>;
  /** In-page DOM wait and action witness (isolated world); null when the run failed or the document went away. */
  waitConditionInPage?(args: PageWaitArgs): Promise<PageWaitResult | null>;
  actionWitness?(args: PageWitnessArgs): Promise<PageActionWitness | null>;
  probeEditableAtPoint?(x: number, y: number): Promise<boolean>;
  collectCookies?(): Promise<ReadonlyArray<DynamicCookieEntry>>;
  collectDynamicSecrets?(): Promise<DynamicSecretsSnapshot>;
  evaluateExpression(
    expression: string,
    timeoutMs: number,
    signal?: AbortSignal,
  ): Promise<
    | { readonly ok: true; readonly value: unknown }
    | { readonly ok: false; readonly reason: "expired" | "unavailable" }
  >;
}

export interface BrowserContextLike {
  newPage(): Promise<PageLike>;
  onPopup?(handler: (popup: PageLike, opener?: PageLike | null) => void): void;
  close(): Promise<void>;
}

export interface BrowserLike {
  newContext(options: {
    readonly viewport: { readonly width: number; readonly height: number };
    readonly allowLoopbackEgress?: boolean;
  }): Promise<BrowserContextLike>;
  close(): Promise<void>;
  isConnected(): boolean;
  onDisconnected(handler: () => void): void;
}

export type BrowserLauncher = (options: {
  readonly executablePath: string;
  readonly args: ReadonlyArray<string>;
  readonly chromiumSandbox: boolean;
  readonly timeoutMs?: number;
}) => Promise<BrowserLike>;

const PLAYWRIGHT_MODIFIER_MAP: Readonly<Record<ModifierKey, string>> = {
  alt: "Alt",
  ctrl: "Control",
  meta: "Meta",
  shift: "Shift",
};

function wrapPlaywrightPage(
  page: Page,
  context: BrowserContext,
  defaultViewport: { readonly width: number; readonly height: number },
  guarded: GuardedContextHandle,
): PageLike {
  let cdpSession: CDPSession | null = null;
  let cdpSessionPromise: Promise<CDPSession> | null = null;
  let isolatedContextId: number | null = null;
  let isolatedWorldPromise: Promise<number> | null = null;
  // Monotonic per-tab world generation counter: each freshly created isolated world seeds its
  // element registry at `worldEpoch * WORLD_ID_STRIDE + 1` so stale element refs from an earlier
  // document/world NEVER collide with elements on a newly loaded page (and stay far below
  // MAX_SAFE_WIRE_INTEGER = 9_007_199_254_740_991).
  const WORLD_ID_STRIDE = 1_000_000;
  let nextWorldEpoch = 1;
  const childFrames = createChildFrameTracker(WORLD_ID_STRIDE, () => nextWorldEpoch++);

  page.on("close", () => {
    cdpSession = null;
    isolatedContextId = null;
    childFrames.clear();
  });

  async function ensureCdpSession(): Promise<CDPSession> {
    if (cdpSession !== null) return cdpSession;
    if (cdpSessionPromise === null) {
      cdpSessionPromise = context
        .newCDPSession(page)
        .then(async (session) => {
          session.on("Runtime.executionContextsCleared", () => {
            isolatedContextId = null;
          });
          session.on("Runtime.executionContextDestroyed", (payload) => {
            if (payload.executionContextId === isolatedContextId) {
              isolatedContextId = null;
            }
          });
          await session.send("Runtime.enable");
          cdpSession = session;
          return session;
        })
        .finally(() => {
          cdpSessionPromise = null;
        });
    }
    return cdpSessionPromise;
  }

  async function ensureIsolatedContextId(session: CDPSession): Promise<number> {
    if (isolatedContextId !== null) return isolatedContextId;
    if (isolatedWorldPromise === null) {
      isolatedWorldPromise = (async () => {
        const { frameTree } = await session.send("Page.getFrameTree");
        const { executionContextId } = await session.send("Page.createIsolatedWorld", {
          frameId: frameTree.frame.id,
          worldName: "goat2-browser-helper",
        });
        const worldEpoch = nextWorldEpoch;
        nextWorldEpoch += 1;
        const seedId = worldEpoch * WORLD_ID_STRIDE + 1;
        // domScripts uses numeric IDs and removes collected or disconnected entries on lookup.
        // Require WeakRef so its compatibility fallback cannot retain strong DOM references.
        const seeded = await session.send("Runtime.evaluate", {
          expression: `if (typeof WeakRef !== "function") throw new Error("WeakRef unavailable"); globalThis["__goat2_isolated_reg__"] = { elToId: new WeakMap(), idToEl: new Map(), nextId: ${seedId} };`,
          contextId: executionContextId,
          returnByValue: true,
        });
        if (seeded.exceptionDetails) {
          const text = seeded.exceptionDetails.exception?.description ?? seeded.exceptionDetails.text;
          throw new Error(`Isolated world seed failed: ${text}`);
        }
        isolatedContextId = executionContextId;
        return executionContextId;
      })().finally(() => {
        isolatedWorldPromise = null;
      });
    }
    return isolatedWorldPromise;
  }

  async function runInIsolatedWorld(
    expression: string,
    returnByValue: boolean,
    awaitPromise = false,
  ): Promise<{ readonly session: CDPSession; readonly value?: unknown; readonly objectId?: string }> {
    const session = await ensureCdpSession();
    for (let attempt = 0; attempt < 2; attempt += 1) {
      const contextId = await ensureIsolatedContextId(session);
      try {
        const evaluated = await session.send("Runtime.evaluate", {
          expression,
          contextId,
          returnByValue,
          ...(awaitPromise ? { awaitPromise: true } : {}),
        });
        if (evaluated.exceptionDetails) {
          const text = evaluated.exceptionDetails.exception?.description ?? evaluated.exceptionDetails.text;
          throw new Error(`Isolated world evaluation failed: ${text}`);
        }
        return {
          session,
          ...(evaluated.result.value !== undefined ? { value: evaluated.result.value } : {}),
          ...(evaluated.result.objectId !== undefined ? { objectId: evaluated.result.objectId } : {}),
        };
      } catch (err) {
        if (attempt === 0 && isStaleContextError(err)) {
          isolatedContextId = null;
          continue;
        }
        throw err;
      }
    }
    throw new Error("Isolated world evaluation failed after retry");
  }

  async function runNavigationWithAbort<T>(work: () => Promise<T>, signal?: AbortSignal): Promise<T> {
    if (signal?.aborted) {
      throw new Error("navigation_aborted");
    }
    const pending = work();
    if (!signal) {
      return pending;
    }
    let onAbort: (() => void) | undefined;
    try {
      return await Promise.race([
        pending,
        new Promise<never>((_, reject) => {
          onAbort = () => {
            const active = cdpSession;
            if (active) {
              void active.send("Page.stopLoading").catch(() => undefined);
            } else {
              void ensureCdpSession()
                .then((session) => session.send("Page.stopLoading"))
                .catch(() => undefined);
            }
            reject(new Error("navigation_aborted"));
          };
          if (signal.aborted) {
            onAbort();
          } else {
            signal.addEventListener("abort", onAbort, { once: true });
          }
        }),
      ]);
    } finally {
      if (onAbort) {
        signal.removeEventListener("abort", onAbort);
      }
      void pending.catch(() => undefined);
    }
  }

  return {
    ...createPageWitnessMethods(async (expression) => (await runInIsolatedWorld(expression, true, true)).value),
    url: () => page.url(),
    title: () => page.title(),
    async goto(url, timeoutMs, signal) {
      const endNav = guarded.beginAgentNavigation(page, url);
      try {
        await runNavigationWithAbort(
          () => page.goto(url, { waitUntil: "domcontentloaded", timeout: Math.max(100, timeoutMs) }),
          signal,
        );
      } finally {
        endNav();
      }
    },
    async goBack(timeoutMs, signal) {
      const endNav = guarded.beginAgentNavigation(page);
      try {
        const response = await runNavigationWithAbort(
          () => page.goBack({ waitUntil: "domcontentloaded", timeout: Math.max(100, timeoutMs) }),
          signal,
        );
        return response !== null;
      } finally {
        endNav();
      }
    },
    async goForward(timeoutMs, signal) {
      const endNav = guarded.beginAgentNavigation(page);
      try {
        const response = await runNavigationWithAbort(
          () => page.goForward({ waitUntil: "domcontentloaded", timeout: Math.max(100, timeoutMs) }),
          signal,
        );
        return response !== null;
      } finally {
        endNav();
      }
    },
    async reload(timeoutMs, signal, options) {
      const endNav = guarded.beginAgentNavigation(page, page.url());
      const timeout = Math.max(100, timeoutMs);
      try {
        await runNavigationWithAbort<unknown>(
          () => (options?.ignoreCache === true ? ensureCdpSession().then((cdp) => reloadIgnoringCache(cdp, timeout)) : page.reload({ waitUntil: "domcontentloaded", timeout })),
          signal,
        );
      } finally {
        endNav();
      }
    },
    async close() {
      const session = cdpSession ?? await cdpSessionPromise?.catch(() => null);
      if (session) await session.detach().catch(() => undefined);
      cdpSession = null;
      if (!page.isClosed()) await page.close();
    },
    isClosed: () => page.isClosed(),
    viewportSize() {
      const vp = page.viewportSize();
      return vp ? { width: vp.width, height: vp.height } : defaultViewport;
    },

    onConsole(handler) {
      page.on("console", (msg) => {
        handler(mapConsoleKind(msg), msg.text());
      });
    },
    onPageError(handler) {
      page.on("pageerror", (error) => {
        handler(error.message || String(error));
      });
    },
    onRequestFailed(handler) {
      page.on("requestfailed", (req) => {
        handler({
          method: req.method(),
          url: req.url(),
          failureText: req.failure()?.errorText ?? "request_failed",
        });
      });
      page.on("response", (res) => {
        if (res.status() >= 400) {
          handler({
            method: res.request().method(),
            url: res.url(),
            failureText: `HTTP ${res.status()}`,
            status: res.status(),
          });
        }
      });
    },
    onDialog(handler) {
      page.on("dialog", (dialog: Dialog) => {
        handler({
          type: mapDialogType(dialog.type()),
          message: dialog.message(),
          accept: (promptText?: string) => dialog.accept(promptText),
          dismiss: () => dialog.dismiss(),
        });
      });
    },
    onMainFrameNavigated(handler) {
      page.on("framenavigated", (frame) => {
        if (frame === page.mainFrame()) {
          handler(frame.url());
        }
      });
    },
    onDocumentReplaced(handler) {
      // domcontentloaded fires strictly on cross-document loads/reloads, never on #hash or pushState.
      page.on("domcontentloaded", handler);
    },
    onClose(handler) {
      page.on("close", handler);
    },

    async collectObservationDraft(input) {
      const expr = `${DOM_OBSERVE_SCRIPT}(${JSON.stringify({ maxElements: input.maxElements, frameId: "main", skipInlineIframes: true, query: input.query })})`;
      const { value } = await runInIsolatedWorld(expr, true);
      const raw = (value ?? {}) as RawObserveResult;
      const topUrl = typeof raw.url === "string" ? raw.url : page.url();
      const frames: ObservedFrame[] = Array.isArray(raw.frames) && raw.frames.length > 0
        ? [...raw.frames]
        : [{ frameId: "main", parentFrameId: null, url: topUrl }];
      const elements: ObservationDraftElement[] = Array.isArray(raw.elements) ? [...raw.elements] : [];
      const baseOmitted = typeof raw.omittedCap === "number" && raw.omittedCap > 0 ? raw.omittedCap : 0;
      const omittedCap = baseOmitted + (await childFrames.collectChildFrames({ page, topUrl, maxElements: input.maxElements, frames, elements, query: input.query }));
      return {
        ref: input.ref, surfaceGeneration: input.surfaceGeneration, url: topUrl, title: typeof raw.title === "string" ? raw.title : "",
        ...(raw.contentType === "application/pdf" ? { contentType: "application/pdf" as const } : {}),
        ...(input.dialog ? { dialog: input.dialog } : {}),
        frames, elements, ...(omittedCap > 0 ? { omittedCap } : {}),
      };
    },

    async querySelectorBackendId(selector) {
      const expr = `${DOM_QUERY_SELECTOR_SCRIPT}(${JSON.stringify(selector)})`;
      const { value: result } = await runInIsolatedWorld(expr, true);
      return typeof result === "number" && Number.isSafeInteger(result) && result > 0 ? result : null;
    },

    async getElementCenterByBackendId(backendNodeId) {
      const child = childFrames.childFrameForBackendId(backendNodeId);
      if (child) {
        const result = await child.frame.evaluate(`${DOM_CENTER_BY_ID_SCRIPT}(${JSON.stringify(backendNodeId)})`);
        if (isHiddenAfterScroll(result)) {
          throw new Error("element_hidden_after_scroll");
        }
        if (!isCenterPoint(result)) return null;
        const box = await childFrames.frameViewportOffset(child.frame);
        return { x: result.x + (box?.x ?? 0), y: result.y + (box?.y ?? 0) };
      }
      const expr = `${DOM_CENTER_BY_ID_SCRIPT}(${JSON.stringify(backendNodeId)})`;
      const { value: result } = await runInIsolatedWorld(expr, true);
      if (isHiddenAfterScroll(result)) {
        throw new Error("element_hidden_after_scroll");
      }
      return isCenterPoint(result) ? result : null;
    },

    async getElementCenterBySelector(selector) {
      const expr = `${DOM_CENTER_BY_SELECTOR_SCRIPT}(${JSON.stringify(selector)})`;
      const { value: result } = await runInIsolatedWorld(expr, true);
      if (isHiddenAfterScroll(result)) {
        throw new Error("element_hidden_after_scroll");
      }
      return isCenterPoint(result) ? result : null;
    },

    async mouseMove(x, y) {
      await page.mouse.move(x, y);
    },

    async mouseClick(x, y, options) {
      const held: string[] = [];
      try {
        for (const mod of options.modifiers) {
          const pwMod = PLAYWRIGHT_MODIFIER_MAP[mod];
          await page.keyboard.down(pwMod);
          held.push(pwMod);
        }
        await raceWithDialog(
          page,
          page.mouse.click(x, y, {
            button: options.button,
            clickCount: options.clickCount,
          }),
        );
      } finally {
        for (let i = held.length - 1; i >= 0; i -= 1) {
          const mod = held[i];
          if (mod) await page.keyboard.up(mod).catch(() => undefined);
        }
      }
    },

    async mouseWheel(x, y, deltaX, deltaY) {
      await page.mouse.move(x, y);
      await page.mouse.wheel(deltaX, deltaY);
    },

    async scrollOffsetsAtPoint(x, y) {
      try {
        const res = await runInIsolatedWorld(buildShadowScrollOffsetsExpression(x, y), true);
        return parseShadowScrollOffsets(res.value);
      } catch {
        return null;
      }
    },

    async scrollAtPoint(x, y, deltaX, deltaY) {
      try {
        const res = await runInIsolatedWorld(buildShadowScrollAtPointExpression(x, y, deltaX, deltaY), true);
        return res.value === true;
      } catch {
        return false;
      }
    },

    async mouseDrag(from, to) {
      await page.mouse.move(from.x, from.y);
      await page.mouse.down({ button: "left" });
      await page.mouse.move(to.x, to.y, { steps: 4 });
      await page.mouse.up({ button: "left" });
    },

    async mouseDragPath(points, opts) {
      const [first, ...rest] = points;
      if (!first) return "done";
      await page.mouse.move(first.x, first.y);
      await page.mouse.down({ button: "left" });
      try {
        for (const pt of rest) {
          if (opts.shouldStop()) return "stopped";
          await page.mouse.move(pt.x, pt.y, { steps: opts.steps });
        }
      } finally {
        await page.mouse.up({ button: "left" });
      }
      return "done";
    },

    async insertText(text) {
      await page.keyboard.insertText(text);
    },

    async pressKey(key, modifiers) {
      const normalized = normalizePlaywrightKey(key);
      const combo =
        modifiers.length > 0
          ? `${modifiers.map((m) => PLAYWRIGHT_MODIFIER_MAP[m]).join("+")}+${normalized}`
          : normalized;
      await raceWithDialog(page, page.keyboard.press(combo));
    },

    async setValueByBackendId(backendNodeId, text, signal) {
      if (signal?.aborted) throw new Error("aborted");
      const expr = `${DOM_FOCUS_EDITABLE_BY_ID_SCRIPT}(${JSON.stringify(backendNodeId)})`;
      const child = childFrames.childFrameForBackendId(backendNodeId);
      const status = child ? await child.frame.evaluate(expr) : (await runInIsolatedWorld(expr, true)).value;
      if (status !== "ok") {
        return status === "not_editable" ? "not_editable" : "not_found";
      }
      if (signal?.aborted) throw new Error("aborted");
      const selectAllKey = process.platform === "darwin" ? "Meta+a" : "Control+a";
      await page.keyboard.press(selectAllKey);
      if (signal?.aborted) throw new Error("aborted");
      await page.keyboard.press("Backspace");
      if (text.length > 0) {
        if (signal?.aborted) throw new Error("aborted");
        await page.keyboard.insertText(text);
      }
      return "ok";
    },

    async selectOptionByBackendId(backendNodeId, options) {
      const expr = `${DOM_SELECT_OPTION_BY_ID_SCRIPT}(${JSON.stringify({
        backendNodeId,
        value: options.value ?? null,
        label: options.label ?? null,
      })})`;
      const child = childFrames.childFrameForBackendId(backendNodeId);
      const status = child ? await child.frame.evaluate(expr) : (await runInIsolatedWorld(expr, true)).value;
      if (status === "ok") return "ok";
      if (status === "field_mismatch") return "field_mismatch";
      return "not_found";
    },

    async selectTextByBackendId(backendNodeId, options) {
      const expr = `${DOM_SELECT_TEXT_BY_ID_SCRIPT}(${JSON.stringify({
        backendNodeId,
        text: options.text,
        occurrence: options.occurrence,
        prefix: options.prefix,
        suffix: options.suffix,
        selection: options.selection,
      })})`;
      const child = childFrames.childFrameForBackendId(backendNodeId);
      const status = child ? await child.frame.evaluate(expr) : (await runInIsolatedWorld(expr, true)).value;
      return status === "ok" ? "ok" : "not_found";
    },

    async uploadFilesByBackendId(backendNodeId, files) {
      const checkExpr = `${DOM_CHECK_FILE_INPUT_BY_ID_SCRIPT}(${JSON.stringify({
        backendNodeId,
        fileCount: files.length,
      })})`;
      const { value: checkStatus } = await runInIsolatedWorld(checkExpr, true);
      if (checkStatus === "params_not_allowed") return "params_not_allowed";
      if (checkStatus !== "ok") return "field_mismatch";

      const getExpr = `${DOM_GET_ELEMENT_BY_ID_SCRIPT}(${JSON.stringify(backendNodeId)})`;
      const { session, objectId } = await runInIsolatedWorld(getExpr, false);
      if (!objectId) return "field_mismatch";
      try {
        const { node } = await session.send("DOM.describeNode", { objectId });
        await session.send("DOM.setFileInputFiles", {
          backendNodeId: node.backendNodeId,
          files: [...files],
        });
        return "ok";
      } finally {
        await session.send("Runtime.releaseObject", { objectId }).catch(() => undefined);
      }
    },

    async screenshotPng(timeoutMs, options) {
      if (options?.signal?.aborted) {
        throw new Error("screenshot_aborted");
      }
      const mainSession = await ensureCdpSession();
      const filledSecrets = options?.filledSecrets;
      const allowRetry = !(filledSecrets && filledSecrets.length > 0);
      const deadlineAt = Date.now() + Math.max(100, timeoutMs);
      return runWithSubframeSettleRetry(async (keepHiddenFrameIds) => {
        if (options?.signal?.aborted) {
          throw new Error("screenshot_aborted");
        }
        const redaction = await prepareScreenshotRedaction({
          page,
          context,
          mainSession,
          ...(filledSecrets && filledSecrets.length > 0 ? { filledSecrets } : {}),
          ...(keepHiddenFrameIds ? { keepHiddenFrameIds } : {}),
        });
        try {
          await redaction.verify();
          if (options?.signal?.aborted) {
            throw new Error("screenshot_aborted");
          }
          const rawPng = await page.screenshot({ type: "png", caret: "initial", timeout: Math.max(100, deadlineAt - Date.now()) });
          await redaction.verify({ postCapture: true });
          const png = Buffer.from(redaction.redactPng(rawPng));
          const dims = parsePngDimensions(png, this.viewportSize());
          return { png, width: dims.width, height: dims.height };
        } finally {
          await redaction.cleanup();
        }
      }, { timeoutMs, allowRetry, ...(options?.signal ? { signal: options.signal } : {}) });
    },

    async screenshotLiveFrame(timeoutMs, options) {
      const mainSession = await ensureCdpSession();
      const redaction = await prepareScreenshotRedaction({
        page,
        context,
        mainSession,
        liveOverlay: true,
      });
      const deadlineAt = Date.now() + Math.max(100, timeoutMs);
      const withTimeout = async <T>(work: Promise<T>): Promise<T> => {
        const left = deadlineAt - Date.now();
        if (left <= 0) throw new Error("live_frame timeout");
        let timer: ReturnType<typeof setTimeout> | undefined;
        try {
          return await Promise.race([
            work,
            new Promise<never>((_, reject) => {
              timer = setTimeout(() => reject(new Error("live_frame timeout")), left);
            }),
          ]);
        } finally {
          if (timer !== undefined) clearTimeout(timer);
        }
      };
      try {
        await redaction.verify();
        const fallbackVp = this.viewportSize();
        const metrics = (await withTimeout(
          mainSession.send("Page.getLayoutMetrics", {}),
        ).catch(() => null)) as {
          readonly cssVisualViewport?: {
            readonly pageX?: number;
            readonly pageY?: number;
            readonly clientWidth?: number;
            readonly clientHeight?: number;
          };
          readonly layoutViewport?: {
            readonly pageX?: number;
            readonly pageY?: number;
            readonly clientWidth?: number;
            readonly clientHeight?: number;
          };
        } | null;
        const vp = metrics?.cssVisualViewport ?? metrics?.layoutViewport;
        const clipX = typeof vp?.pageX === "number" && Number.isFinite(vp.pageX) && vp.pageX >= 0 ? vp.pageX : 0;
        const clipY = typeof vp?.pageY === "number" && Number.isFinite(vp.pageY) && vp.pageY >= 0 ? vp.pageY : 0;
        const vw = Math.max(
          1,
          typeof vp?.clientWidth === "number" && Number.isFinite(vp.clientWidth) && vp.clientWidth > 0
            ? vp.clientWidth
            : fallbackVp.width,
        );
        const vh = Math.max(
          1,
          typeof vp?.clientHeight === "number" && Number.isFinite(vp.clientHeight) && vp.clientHeight > 0
            ? vp.clientHeight
            : fallbackVp.height,
        );
        const maxWidth = Math.max(16, Math.min(960, Math.round(options.maxWidth)));
        const maxBytes = Math.max(1024, Math.min(256 * 1024, Math.round(options.maxBytes)));
        let quality = Math.max(1, Math.min(100, Math.round(options.quality)));
        let scale = Math.min(1, maxWidth / vw);
        const captureScaled = async (s: number, q: number): Promise<Buffer> => {
          const result = (await withTimeout(
            mainSession.send("Page.captureScreenshot", {
              format: "jpeg",
              quality: q,
              fromSurface: true,
              clip: { x: clipX, y: clipY, width: vw, height: vh, scale: s },
            }),
          )) as { readonly data?: string };
          if (typeof result?.data !== "string" || result.data.length === 0) {
            throw new Error("empty live frame");
          }
          return Buffer.from(result.data, "base64");
        };
        let jpeg = await captureScaled(scale, quality);
        for (const q of [55, 40, 28]) {
          if (jpeg.byteLength <= maxBytes) break;
          if (q < quality) {
            quality = q;
            jpeg = await captureScaled(scale, quality);
          }
        }
        for (let step = 0; step < 4 && jpeg.byteLength > maxBytes; step += 1) {
          const nextScale = Math.max(16 / vw, scale * 0.75);
          if (nextScale >= scale) break;
          scale = nextScale;
          jpeg = await captureScaled(scale, quality);
        }
        await redaction.verify({ postCapture: true });
        const dims = parseJpegDimensions(jpeg) ?? {
          width: Math.max(1, Math.round(vw * scale)),
          height: Math.max(1, Math.round(vh * scale)),
        };
        return { jpeg, width: dims.width, height: dims.height };
      } finally {
        await redaction.cleanup();
      }
    },

    async sendCdp(method, params) {
      const session = await ensureCdpSession();
      return (session as unknown as { send(m: string, p?: Record<string, unknown>): Promise<unknown> }).send(
        method,
        params ? { ...params } : {},
      );
    },

    async probeEditableAtPoint(x, y) {
      const expr = `(${EDITABLE_AT_POINT_SCRIPT})(${Math.round(x)}, ${Math.round(y)})`;
      const { value } = await runInIsolatedWorld(expr, true);
      return value === true;
    },

    async collectCookies() {
      const currentUrl = page.url();
      const urls = currentUrl && /^https?:/i.test(currentUrl) ? [currentUrl] : [];
      const list = await context.cookies(urls).catch(() => []);
      return list
        .filter((c) => typeof c.name === "string" && typeof c.value === "string" && c.value.length > 0)
        .map((c) => ({ name: c.name, value: c.value, httpOnly: c.httpOnly }));
    },

    async collectDynamicSecrets() {
      const sensitiveValues: string[] = [];
      try {
        const { value } = await runInIsolatedWorld(`${DOM_COLLECT_SENSITIVE_VALUES_SCRIPT}()`, true);
        if (Array.isArray(value)) {
          for (const item of value) {
            if (typeof item === "string" && item.length > 0) sensitiveValues.push(item);
          }
        }
      } catch {
        // Best-effort DOM secret read; continue to cookie read.
      }
      const cookies: DynamicCookieEntry[] = [];
      const currentUrl = page.url();
      const urls = currentUrl && /^https?:/i.test(currentUrl) ? [currentUrl] : [];
      try {
        const session = await ensureCdpSession();
        const res = (await session.send(
          "Network.getCookies",
          urls.length > 0 ? { urls } : {},
        )) as { readonly cookies?: ReadonlyArray<{ readonly name?: unknown; readonly value?: unknown; readonly httpOnly?: unknown }> };
        if (Array.isArray(res?.cookies)) {
          for (const c of res.cookies) {
            if (typeof c?.name === "string" && typeof c?.value === "string" && c.value.length > 0) {
              cookies.push({
                name: c.name,
                value: c.value,
                ...(typeof c.httpOnly === "boolean" ? { httpOnly: c.httpOnly } : {}),
              });
            }
          }
        }
      } catch {
        const fallback = await context.cookies(urls).catch(() => []);
        for (const c of fallback) {
          if (typeof c.name === "string" && typeof c.value === "string" && c.value.length > 0) {
            cookies.push({ name: c.name, value: c.value, httpOnly: c.httpOnly });
          }
        }
      }
      return { sensitiveValues, cookies };
    },

    async evaluateExpression(expression, timeoutMs, signal) {
      if (signal?.aborted) {
        return { ok: false, reason: "expired" };
      }
      // Ensure CDP session is attached before running untrusted/potentially wedging JS so
      // Runtime.terminateExecution can interrupt an infinite loop on timeout or cancel.
      const session = await ensureCdpSession().catch(() => null);
      return evaluateExpressionWithTermination({
        evaluate: () => page.evaluate(expression),
        terminate: async () => {
          const active = session ?? cdpSession;
          if (active) {
            await active.send("Runtime.terminateExecution").catch(() => undefined);
          }
        },
        timeoutMs,
        ...(signal ? { signal } : {}),
      });
    },
  };
}

function wrapPlaywrightContext(
  guarded: GuardedContextHandle,
  viewport: { readonly width: number; readonly height: number },
  popupHandlers: Set<(popup: PageLike, opener?: PageLike | null) => void>,
  wrappedPages: WeakMap<Page, PageLike>,
): BrowserContextLike {
  return {
    async newPage() {
      const page = await guarded.createHelperPage();
      const wrapped = wrapPlaywrightPage(page, guarded.context, viewport, guarded);
      wrappedPages.set(page, wrapped);
      return wrapped;
    },
    onPopup(handler) {
      popupHandlers.add(handler);
    },
    async close() {
      popupHandlers.clear();
      await guarded.close();
    },
  };
}

function wrapPlaywrightBrowser(browser: Browser): BrowserLike {
  return {
    async newContext(options) {
      const allowLoopback = options.allowLoopbackEgress ?? true;
      const popupHandlers = new Set<(popup: PageLike, opener?: PageLike | null) => void>();
      const wrappedPages = new WeakMap<Page, PageLike>();
      let guardedRef: GuardedContextHandle | null = null;
      const guarded = await createGuardedPlaywrightContext(browser, {
        viewport: options.viewport,
        allowLoopback,
        onPopupPage: (popup, opener) => {
          if (!guardedRef || popupHandlers.size === 0) return;
          const wrapped = wrapPlaywrightPage(popup, guardedRef.context, options.viewport, guardedRef);
          wrappedPages.set(popup, wrapped);
          const wrappedOpener = opener ? (wrappedPages.get(opener) ?? null) : null;
          for (const handler of [...popupHandlers]) {
            try {
              handler(wrapped, wrappedOpener);
            } catch {
              // Ignore listener errors so remaining handlers still see the popup.
            }
          }
        },
      });
      guardedRef = guarded;
      return wrapPlaywrightContext(guarded, options.viewport, popupHandlers, wrappedPages);
    },
    async close() {
      await browser.close();
    },
    isConnected: () => browser.isConnected(),
    onDisconnected(handler) {
      browser.on("disconnected", handler);
    },
  };
}

/**
 * In Playwright, clicking or pressing a key that opens a synchronous JS dialog (`alert`/`confirm`/`prompt`)
 * blocks until the dialog is dismissed. Race the action against the `dialog` event so callers can
 * inspect and resolve the dialog via the `dialog` op instead of deadlocking.
 */
async function raceWithDialog(page: Page, action: Promise<void>): Promise<void> {
  let onDialog: (() => void) | undefined;
  const dialogPromise = new Promise<void>((resolve) => {
    onDialog = () => resolve();
    page.once("dialog", onDialog);
  });
  try {
    await Promise.race([action, dialogPromise]);
  } finally {
    if (onDialog) {
      page.off("dialog", onDialog);
    }
    void action.catch(() => undefined);
  }
}

/**
 * On POSIX systems, Chromium creates `$TMPDIR/com.google.Chrome.XXXXXX/SingletonSocket`.
 * Unix domain sockets fail with "Socket path too long" when `TMPDIR` exceeds ~55 chars
 * (the 104/108-byte `sun_path` limit). Fall back to `/tmp` for the Chromium child when needed.
 */
function chromiumLaunchEnv(): Record<string, string> | undefined {
  if (process.platform === "win32") return undefined;
  const tmpdir = process.env["TMPDIR"];
  if (!tmpdir || tmpdir.length <= 55) return undefined;
  const env: Record<string, string> = {};
  for (const [key, value] of Object.entries(process.env)) {
    if (value !== undefined) {
      env[key] = value;
    }
  }
  env["TMPDIR"] = "/tmp";
  return env;
}

/** Default Playwright Chromium launcher for headless server browsing. */
export const playwrightBrowserLauncher: BrowserLauncher = async ({
  executablePath,
  args,
  chromiumSandbox,
  timeoutMs,
}) => {
  const launchEnv = chromiumLaunchEnv();
  const browser = await chromium.launch({
    headless: true,
    executablePath,
    args: [...args],
    chromiumSandbox,
    ...(timeoutMs !== undefined ? { timeout: Math.max(100, timeoutMs) } : {}),
    ...(launchEnv ? { env: launchEnv } : {}),
  });
  return wrapPlaywrightBrowser(browser);
};
