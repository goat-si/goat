// Browser element picker & page annotation capture manager (S2-15).
// Coordinates guest picker lifecycle per tab, validates and redacts element/annotation payloads,
// captures redacted cropped or viewport PNG screenshots via CaptureRedaction + capturePage,
// and cleans up picker state automatically on tab close, navigation, or webContents destruction.
import { isSensitiveField, REDACTION_REPLACEMENT, redactText } from "@goat2/secret-redaction";
import type { CaptureExemption } from "./captureRedactionPolicy.ts";
import { prepareCaptureRedaction, type RedactionDebuggee } from "./CaptureRedaction.ts";
import { captureWithExponentialBackoff } from "./captureBackoff.ts";
import { confirmPreviewPaint } from "./confirmPreviewPaint.ts";
import type { ControlSessions } from "./ControlSession.ts";
import {
  ANNOTATION_CAPTURED_CHANNEL,
  ANNOTATION_SEND_ENABLED_CHANNEL,
  ANNOTATION_THEME_CHANNEL,
  CANCEL_PICK_CHANNEL,
  ELEMENT_PICKED_CHANNEL,
  START_PICK_CHANNEL,
} from "./GuestProtocol.ts";
import { attempt, PreviewWebContentsNotFoundError } from "./ManagerErrors.ts";
import type {
  DesktopPreviewAnnotationCapturedEvent,
  DesktopPreviewAnnotationElementTarget,
  DesktopPreviewAnnotationPayload,
  DesktopPreviewAnnotationRect,
  DesktopPreviewAnnotationScreenshot,
  DesktopPreviewAnnotationStartOptions,
  DesktopPreviewAnnotationSubmission,
  DesktopPreviewAnnotationThemeMode,
  DesktopPreviewPickedElementPayload,
  DesktopPreviewPickedElementStackFrame,
  DesktopPreviewPickStateEvent,
} from "./previewContracts.ts";
import type { PreviewPort } from "./previewPort.ts";
import type { Screencast } from "./Screencast.ts";
import type { TabStore } from "./TabLife.ts";

const MAX_URL_LENGTH = 2048;
const MAX_PAGE_TITLE_LENGTH = 512;
const MAX_TAG_NAME_LENGTH = 64;
const MAX_SELECTOR_LENGTH = 512;
const MAX_HTML_PREVIEW_LENGTH = 4000;
const MAX_STYLES_LENGTH = 4000;
const MAX_COMMENT_LENGTH = 4000;
const MAX_COMPONENT_NAME_LENGTH = 160;
const MAX_RECT_BOUND = 16_384;
const MAX_ELEMENTS_COUNT = 24;
const CAPTURE_TIMEOUT_MS = 1_500;
const CROP_PADDING_PX = 16;

interface ActivePickState {
  readonly tabId: string;
  readonly webContentsId: number;
  theme: DesktopPreviewAnnotationThemeMode;
  sendEnabled: boolean;
}

interface GuestAttachment {
  readonly webContentsId: number;
  readonly dispose: () => void;
}

interface CapturedImageLike {
  toPNG(): Uint8Array;
  getSize?(): { readonly width: number; readonly height: number };
}

export interface AnnotationCaptureDeps {
  readonly port: PreviewPort;
  readonly store: TabStore;
  readonly control: Pick<ControlSessions, "get">;
  readonly screencast: Pick<Screencast, "withCaptureLock" | "startFrameCapture" | "stopFrameCapture">;
  readonly requireWebContents: (tabId: string) => Electron.WebContents;
  readonly isClosing: (tabId: string) => boolean;
  readonly captureExemption?: (tabId: string) => CaptureExemption;
}

export interface DirectAnnotationCaptureOptions {
  readonly rect?: DesktopPreviewAnnotationRect | undefined;
  readonly comment?: string | undefined;
  readonly submission?: DesktopPreviewAnnotationSubmission | undefined;
  readonly element?: Partial<DesktopPreviewPickedElementPayload> | undefined;
}

export type AnnotationCapture = ReturnType<typeof createAnnotationCapture>;

const isRecord = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);

const clampString = (value: string, max: number): string => {
  if (value.length <= max) return value;
  const cut = Math.max(0, max - 1);
  const last = value.charCodeAt(cut - 1);
  const end = last >= 0xd800 && last <= 0xdbff ? cut - 1 : cut;
  return `${value.slice(0, end)}…`;
};

const readAttribute = (tag: string, name: string): string | null => {
  const doubleQuoted = new RegExp(`\\b${name}\\s*=\\s*"([^"]*)"`, "iu").exec(tag);
  if (doubleQuoted) return doubleQuoted[1] ?? null;
  const singleQuoted = new RegExp(`\\b${name}\\s*=\\s*'([^']*)'`, "iu").exec(tag);
  if (singleQuoted) return singleQuoted[1] ?? null;
  const unquoted = new RegExp(`\\b${name}\\s*=\\s*([^\\s"'=<>` + "`" + `]+)`, "iu").exec(tag);
  return unquoted?.[1] ?? null;
};

/** Masks sensitive form control values inside raw HTML previews before redacting general secret patterns. */
export const sanitizeHtmlPreview = (raw: string): string => {
  const scrubbedInputs = raw.replace(/<(input|textarea)\b[^>]*>/giu, (tag) => {
    const attrs = {
      type: readAttribute(tag, "type"),
      autocomplete: readAttribute(tag, "autocomplete"),
      name: readAttribute(tag, "name"),
      id: readAttribute(tag, "id"),
    };
    if (!isSensitiveField(attrs)) return tag;
    return tag
      .replace(/(\bvalue\s*=\s*")[^"]*(")/giu, `$1${REDACTION_REPLACEMENT}$2`)
      .replace(/(\bvalue\s*=\s*')[^']*(')/giu, `$1${REDACTION_REPLACEMENT}$2`)
      .replace(/(\bvalue\s*=\s*)([^\s"'=<>`]+)/giu, `$1"${REDACTION_REPLACEMENT}"`);
  });
  return clampString(redactText(scrubbedInputs), MAX_HTML_PREVIEW_LENGTH);
};

const sanitizeTextField = (value: unknown, max: number): string => {
  if (typeof value !== "string") return "";
  return clampString(redactText(value.replace(/\r\n/gu, "\n")), max);
};

const sanitizeNullableTextField = (value: unknown, max: number): string | null => {
  if (typeof value !== "string") return null;
  const trimmed = redactText(value).trim();
  if (trimmed.length === 0) return null;
  return clampString(trimmed, max);
};

const sanitizeRect = (raw: unknown): DesktopPreviewAnnotationRect => {
  if (!isRecord(raw)) return { x: 0, y: 0, width: 0, height: 0 };
  const clampCoord = (value: unknown, allowNegative: boolean): number => {
    if (typeof value !== "number" || !Number.isFinite(value)) return 0;
    const min = allowNegative ? -MAX_RECT_BOUND : 0;
    return Math.round(Math.min(MAX_RECT_BOUND, Math.max(min, value)));
  };
  return {
    x: clampCoord(raw["x"], true),
    y: clampCoord(raw["y"], true),
    width: clampCoord(raw["width"], false),
    height: clampCoord(raw["height"], false),
  };
};

const sanitizeStackFrame = (raw: unknown): DesktopPreviewPickedElementStackFrame | null => {
  if (!isRecord(raw)) return null;
  const lineNumber = raw["lineNumber"];
  const columnNumber = raw["columnNumber"];
  return {
    functionName: sanitizeNullableTextField(raw["functionName"], 256),
    fileName: sanitizeNullableTextField(raw["fileName"], 512),
    lineNumber: typeof lineNumber === "number" && Number.isFinite(lineNumber) ? lineNumber : null,
    columnNumber: typeof columnNumber === "number" && Number.isFinite(columnNumber) ? columnNumber : null,
  };
};

const SENSITIVE_URL_PARAM_RE =
  /(?:^|[_-])(?:token|access_token|refresh_token|id_token|secret|password|passwd|pwd|auth|authorization|apikey|api_key|key|sig|signature|session|session_id|jwt|code|credential)$/iu;

const sanitizeAnnotationPageUrl = (rawUrl: string): string => {
  const trimmed = rawUrl.trim();
  if (trimmed.length === 0) return "";
  let sanitized = trimmed;
  try {
    const parsed = new URL(trimmed);
    if (parsed.username.length > 0 || parsed.password.length > 0) {
      parsed.username = "";
      parsed.password = "";
    }
    const keys = [...parsed.searchParams.keys()];
    for (const key of keys) {
      if (SENSITIVE_URL_PARAM_RE.test(key)) {
        parsed.searchParams.set(key, "[REDACTED]");
      }
    }
    if (parsed.hash.length > 1) {
      const hashBody = parsed.hash.slice(1);
      if (/[=&]/u.test(hashBody)) {
        const hashParams = new URLSearchParams(hashBody);
        let touched = false;
        for (const key of [...hashParams.keys()]) {
          if (SENSITIVE_URL_PARAM_RE.test(key)) {
            hashParams.set(key, "[REDACTED]");
            touched = true;
          }
        }
        if (touched) parsed.hash = `#${hashParams.toString()}`;
      }
    }
    sanitized = parsed.toString();
  } catch {
    // Non-URL strings still pass through redactText below.
  }
  return clampString(redactText(sanitized), MAX_URL_LENGTH);
};

const sanitizePickedElement = (
  raw: unknown,
  fallback: { readonly pageUrl: string; readonly pageTitle: string | null; readonly pickedAt: string },
): DesktopPreviewPickedElementPayload | null => {
  if (!isRecord(raw)) return null;
  const rawTag = typeof raw["tagName"] === "string" ? raw["tagName"].trim().toLowerCase() : "";
  const tagName = clampString(rawTag.replace(/[^a-z0-9:_-]/gu, ""), MAX_TAG_NAME_LENGTH);
  if (tagName.length === 0) return null;
  // Prefer the authoritative main-process URL over guest-reported location.href.
  const rawUrl =
    fallback.pageUrl.length > 0
      ? fallback.pageUrl
      : typeof raw["pageUrl"] === "string"
        ? raw["pageUrl"]
        : "";
  const pageUrl = sanitizeAnnotationPageUrl(rawUrl);
  if (pageUrl.length === 0) return null;
  const pageTitle = sanitizeNullableTextField(raw["pageTitle"], MAX_PAGE_TITLE_LENGTH) ?? fallback.pageTitle;
  const selector = sanitizeNullableTextField(raw["selector"], MAX_SELECTOR_LENGTH);
  const htmlPreview = typeof raw["htmlPreview"] === "string" ? sanitizeHtmlPreview(raw["htmlPreview"]) : "";
  const styles = sanitizeTextField(raw["styles"], MAX_STYLES_LENGTH);
  const componentName = sanitizeNullableTextField(raw["componentName"], MAX_COMPONENT_NAME_LENGTH);
  const source = sanitizeStackFrame(raw["source"]);
  const rawStack = Array.isArray(raw["stack"]) ? raw["stack"] : [];
  const stack: DesktopPreviewPickedElementStackFrame[] = [];
  for (const entry of rawStack.slice(0, 12)) {
    const frame = sanitizeStackFrame(entry);
    if (frame !== null) stack.push(frame);
  }
  const pickedAt =
    typeof raw["pickedAt"] === "string" && raw["pickedAt"].trim().length > 0
      ? raw["pickedAt"].trim().slice(0, 64)
      : fallback.pickedAt;
  return {
    pageUrl,
    pageTitle,
    tagName,
    selector,
    htmlPreview,
    componentName,
    source,
    stack,
    styles,
    pickedAt,
  };
};

const readPngDimensions = (png: Uint8Array): { readonly width: number; readonly height: number } | null => {
  if (png.byteLength < 24) return null;
  if (
    png[0] !== 0x89 ||
    png[1] !== 0x50 ||
    png[2] !== 0x4e ||
    png[3] !== 0x47 ||
    png[4] !== 0x0d ||
    png[5] !== 0x0a ||
    png[6] !== 0x1a ||
    png[7] !== 0x0a
  ) {
    return null;
  }
  const view = new DataView(png.buffer, png.byteOffset, png.byteLength);
  return { width: view.getUint32(16, false), height: view.getUint32(20, false) };
};

const unionRects = (rects: ReadonlyArray<DesktopPreviewAnnotationRect>): DesktopPreviewAnnotationRect | null => {
  const valid = rects.filter((rect) => rect.width > 0 && rect.height > 0);
  if (valid.length === 0) return null;
  let minX = Number.POSITIVE_INFINITY;
  let minY = Number.POSITIVE_INFINITY;
  let maxX = Number.NEGATIVE_INFINITY;
  let maxY = Number.NEGATIVE_INFINITY;
  for (const rect of valid) {
    minX = Math.min(minX, rect.x);
    minY = Math.min(minY, rect.y);
    maxX = Math.max(maxX, rect.x + rect.width);
    maxY = Math.max(maxY, rect.y + rect.height);
  }
  const x = Math.max(0, Math.floor(minX - CROP_PADDING_PX));
  const y = Math.max(0, Math.floor(minY - CROP_PADDING_PX));
  const width = Math.max(1, Math.min(MAX_RECT_BOUND, Math.ceil(maxX + CROP_PADDING_PX) - x));
  const height = Math.max(1, Math.min(MAX_RECT_BOUND, Math.ceil(maxY + CROP_PADDING_PX) - y));
  return { x, y, width, height };
};

export const createAnnotationCapture = (deps: AnnotationCaptureDeps) => {
  const { port, store, control, screencast } = deps;
  const activePicks = new Map<string, ActivePickState>();
  const attachments = new Map<string, GuestAttachment>();
  const capturedListeners = new Set<(event: DesktopPreviewAnnotationCapturedEvent) => void>();
  const pickStateListeners = new Set<(event: DesktopPreviewPickStateEvent) => void>();
  let nextAnnotationSeq = 1;

  const nextId = (prefix: string): string => {
    const seq = nextAnnotationSeq++;
    return `${prefix}-${port.now().toString(36)}-${seq}`;
  };

  const emitPickState = (tabId: string, active: boolean): void => {
    const event: DesktopPreviewPickStateEvent = { tabId, active };
    for (const listener of [...pickStateListeners]) {
      try {
        listener(event);
      } catch (cause) {
        port.log(`Desktop preview event listener failed. eventKind=pick-state tabId=${tabId} cause=${String(cause)}`);
      }
    }
  };

  const emitCaptured = (event: DesktopPreviewAnnotationCapturedEvent): void => {
    for (const listener of [...capturedListeners]) {
      try {
        listener(event);
      } catch (cause) {
        port.log(`Desktop preview event listener failed. eventKind=annotation-captured tabId=${event.tabId} cause=${String(cause)}`);
      }
    }
  };

  const clearPickState = (tabId: string, notifyGuest: boolean): void => {
    const existing = activePicks.get(tabId);
    detachGuest(tabId);
    if (!existing) return;
    activePicks.delete(tabId);
    if (notifyGuest) {
      const wc = port.fromId(existing.webContentsId);
      if (wc && !wc.isDestroyed()) {
        try {
          wc.send(CANCEL_PICK_CHANNEL);
        } catch {
          // Guest may already be closing or detached.
        }
      }
    }
    emitPickState(tabId, false);
  };

  const captureRedactedCrop = async (
    tabId: string,
    wc: Electron.WebContents,
    cropRect: DesktopPreviewAnnotationRect | null,
  ): Promise<{ readonly screenshot: DesktopPreviewAnnotationScreenshot | null; readonly failed: boolean }> => {
    try {
      return await screencast.withCaptureLock(tabId, async () => {
        if (wc.isDestroyed() || store.get().get(tabId)?.webContentsId !== wc.id) {
          return { screenshot: null, failed: true };
        }
        const session = control.get(wc.id);
        // Fail closed: never capture unredacted pixels when the control session is unavailable (e.g., DevTools open).
        if (!session) {
          port.log(`Annotation screenshot refused: no control session for redaction. tabId=${tabId} webContentsId=${wc.id}`);
          return { screenshot: null, failed: true };
        }
        const consumer = Symbol("annotation-capture");
        await screencast.startFrameCapture(tabId, consumer);
        try {
          const redaction = await prepareCaptureRedaction({
            debuggee: session.debugger as unknown as RedactionDebuggee,
            tabId,
            webContentsId: wc.id,
            log: port.log,
            exemption: deps.captureExemption?.(tabId),
          });
          try {
            await confirmPreviewPaint(session.debugger, port).catch(() => false);
            await redaction.verify();
            const captureRect =
              cropRect && cropRect.width > 0 && cropRect.height > 0
                ? { x: cropRect.x, y: cropRect.y, width: cropRect.width, height: cropRect.height }
                : undefined;
            const image = await captureWithExponentialBackoff(
              () => {
                let timer: unknown;
                return new Promise<CapturedImageLike>((resolve, reject) => {
                  timer = port.setTimeout(
                    () => reject(new Error(`Annotation capturePage timed out after ${CAPTURE_TIMEOUT_MS}ms`)),
                    CAPTURE_TIMEOUT_MS,
                  );
                  const captureCall = captureRect ? wc.capturePage(captureRect) : wc.capturePage();
                  Promise.resolve(captureCall).then(resolve, reject);
                }).finally(() => port.clearTimeout(timer));
              },
              {
                maxAttempts: 2,
                baseDelayMs: 60,
                maxDelayMs: 240,
                shouldRetry: () => !wc.isDestroyed(),
                sleep: (ms) => new Promise((resolve) => { port.setTimeout(resolve, ms); }),
              },
            );
            await redaction.verify();
            if (wc.isDestroyed() || store.get().get(tabId)?.webContentsId !== wc.id) {
              return { screenshot: null, failed: true };
            }
            const rawPng = image.toPNG();
            if (rawPng.byteLength === 0) return { screenshot: null, failed: true };
            const png = redaction.redactPng(rawPng, captureRect ? { cropRect: captureRect } : undefined);
            const size = readPngDimensions(png) ?? image.getSize?.() ?? {
              width: captureRect?.width ?? 0,
              height: captureRect?.height ?? 0,
            };
            if (size.width <= 0 || size.height <= 0) return { screenshot: null, failed: true };
            const dataUrl = `data:image/png;base64,${Buffer.from(png).toString("base64")}`;
            const finalRect: DesktopPreviewAnnotationRect = captureRect ?? {
              x: 0,
              y: 0,
              width: size.width,
              height: size.height,
            };
            return {
              screenshot: { dataUrl, width: size.width, height: size.height, cropRect: finalRect },
              failed: false,
            };
          } finally {
            await redaction.cleanup();
          }
        } finally {
          await screencast.stopFrameCapture(tabId, consumer);
        }
      });
    } catch (cause) {
      port.log(`Annotation screenshot capture failed cleanly. tabId=${tabId} cause=${String(cause)}`);
      return { screenshot: null, failed: true };
    }
  };

  const buildAnnotationFromGuestPayload = (
    wc: Electron.WebContents,
    raw: unknown,
    fromElementChannel: boolean,
    sendEnabled: boolean,
  ): {
    readonly annotation: DesktopPreviewAnnotationPayload;
    readonly submission: DesktopPreviewAnnotationSubmission;
    readonly cropRect: DesktopPreviewAnnotationRect | null;
  } | null => {
    if (!isRecord(raw)) return null;
    const nowIso = store.nowIso();
    const fallbackUrl = wc.isDestroyed() ? "" : sanitizeAnnotationPageUrl(wc.getURL());
    const fallbackTitle = wc.isDestroyed() ? null : sanitizeNullableTextField(wc.getTitle(), MAX_PAGE_TITLE_LENGTH);
    const fallback = { pageUrl: fallbackUrl, pageTitle: fallbackTitle, pickedAt: nowIso };
    const submission: DesktopPreviewAnnotationSubmission =
      raw["submission"] === "send" && sendEnabled ? "send" : "attach";
    const elements: DesktopPreviewAnnotationElementTarget[] = [];

    if (fromElementChannel) {
      const element = sanitizePickedElement(raw["element"] ?? raw, fallback);
      if (!element) return null;
      const rect = sanitizeRect(raw["rect"]);
      elements.push({ id: nextId("el"), element, rect });
      const annotation: DesktopPreviewAnnotationPayload = {
        id: nextId("ann"),
        pageUrl: element.pageUrl,
        pageTitle: element.pageTitle,
        comment: sanitizeTextField(raw["comment"], MAX_COMMENT_LENGTH).trim(),
        elements,
        regions: [],
        strokes: [],
        styleChanges: [],
        screenshot: null,
        createdAt: nowIso,
      };
      return { annotation, submission, cropRect: unionRects([rect]) };
    }

    const source = isRecord(raw["annotation"]) ? raw["annotation"] : raw;
    const rawElements = Array.isArray(source["elements"]) ? source["elements"] : [];
    for (const entry of rawElements.slice(0, MAX_ELEMENTS_COUNT)) {
      if (!isRecord(entry)) continue;
      const element = sanitizePickedElement(entry["element"] ?? entry, fallback);
      if (!element) continue;
      const rect = sanitizeRect(entry["rect"]);
      const targetId =
        typeof entry["id"] === "string" && entry["id"].trim().length > 0
          ? clampString(entry["id"].trim(), 128)
          : nextId("el");
      elements.push({ id: targetId, element, rect });
    }

    // Also support flat `{ element, rect, comment, submission }` payloads from the guest overlay.
    if (elements.length === 0 && source["element"] !== undefined) {
      const element = sanitizePickedElement(source["element"], fallback);
      if (element) {
        elements.push({ id: nextId("el"), element, rect: sanitizeRect(source["rect"]) });
      }
    }

    const comment = sanitizeTextField(source["comment"] ?? raw["comment"], MAX_COMMENT_LENGTH).trim();
    // Prefer authoritative webContents URL (already redacted), falling back to sanitized payload URL.
    const pageUrl =
      fallbackUrl.length > 0
        ? fallbackUrl
        : elements[0]?.element.pageUrl ||
          (typeof source["pageUrl"] === "string" ? sanitizeAnnotationPageUrl(source["pageUrl"]) : "");
    if (pageUrl.length === 0 && elements.length === 0 && comment.length === 0) return null;
    const pageTitle =
      sanitizeNullableTextField(source["pageTitle"], MAX_PAGE_TITLE_LENGTH) ??
      elements[0]?.element.pageTitle ??
      fallbackTitle;
    const annotationId =
      typeof source["id"] === "string" && source["id"].trim().length > 0
        ? clampString(source["id"].trim(), 128)
        : nextId("ann");

    const annotation: DesktopPreviewAnnotationPayload = {
      id: annotationId,
      pageUrl,
      pageTitle,
      comment,
      elements,
      regions: [],
      strokes: [],
      styleChanges: [],
      screenshot: null,
      createdAt: nowIso,
    };
    return {
      annotation,
      submission,
      cropRect: unionRects(elements.map((entry) => entry.rect)),
    };
  };

  const handleGuestCapture = async (
    tabId: string,
    wc: Electron.WebContents,
    event: Electron.IpcMainEvent | undefined,
    raw: unknown,
    fromElementChannel: boolean,
  ): Promise<void> => {
    if (event?.senderFrame !== undefined && event.senderFrame !== wc.mainFrame) return;
    const active = activePicks.get(tabId);
    if (!active || active.webContentsId !== wc.id) return;
    if (store.get().get(tabId)?.webContentsId !== wc.id) return;

    const parsed = buildAnnotationFromGuestPayload(wc, raw, fromElementChannel, active.sendEnabled);
    // Picking ends as soon as the guest submits; clear state and detach listeners before awaiting screenshot capture.
    activePicks.delete(tabId);
    detachGuest(tabId);
    emitPickState(tabId, false);
    if (!parsed) return;

    const capture = await captureRedactedCrop(tabId, wc, parsed.cropRect);
    const annotation: DesktopPreviewAnnotationPayload = {
      ...parsed.annotation,
      screenshot: capture.screenshot,
    };
    emitCaptured({
      tabId,
      annotation,
      submission: parsed.submission,
      ...(capture.failed ? { screenshotFailed: true } : {}),
    });
  };

  const detachGuest = (tabId: string): void => {
    const existing = attachments.get(tabId);
    if (!existing) return;
    attachments.delete(tabId);
    existing.dispose();
  };

  const attachGuest = (tabId: string, wc: Electron.WebContents): void => {
    const existing = attachments.get(tabId);
    if (existing?.webContentsId === wc.id) return;
    detachGuest(tabId);
    const webContentsId = wc.id;

    const onElementPicked = (event: Electron.IpcMainEvent, payload: unknown): void => {
      void handleGuestCapture(tabId, wc, event, payload, true);
    };
    const onAnnotationCaptured = (event: Electron.IpcMainEvent, payload: unknown): void => {
      void handleGuestCapture(tabId, wc, event, payload, false);
    };
    const onGuestCancel = (event: Electron.IpcMainEvent): void => {
      if (event?.senderFrame !== undefined && event.senderFrame !== wc.mainFrame) return;
      if (activePicks.get(tabId)?.webContentsId !== webContentsId) return;
      clearPickState(tabId, false);
    };
    const onStartNavigation = (
      event: Electron.Event<Electron.WebContentsDidStartNavigationEventParams>,
    ): void => {
      if (event.isMainFrame && !event.isSameDocument) {
        clearPickState(tabId, true);
      }
    };
    const onDidNavigate = (): void => {
      clearPickState(tabId, true);
    };
    const onDestroyed = (): void => {
      clearPickState(tabId, false);
      detachGuest(tabId);
    };

    wc.ipc.on(ELEMENT_PICKED_CHANNEL, onElementPicked);
    wc.ipc.on(ANNOTATION_CAPTURED_CHANNEL, onAnnotationCaptured);
    wc.ipc.on(CANCEL_PICK_CHANNEL, onGuestCancel);
    wc.on("did-start-navigation", onStartNavigation);
    wc.on("did-navigate", onDidNavigate);
    wc.on("render-process-gone", onDestroyed);
    wc.once("destroyed", onDestroyed);

    attachments.set(tabId, {
      webContentsId,
      dispose: () => {
        try {
          wc.ipc.off(ELEMENT_PICKED_CHANNEL, onElementPicked);
          wc.ipc.off(ANNOTATION_CAPTURED_CHANNEL, onAnnotationCaptured);
          wc.ipc.off(CANCEL_PICK_CHANNEL, onGuestCancel);
          wc.off("did-start-navigation", onStartNavigation);
          wc.off("did-navigate", onDidNavigate);
          wc.off("render-process-gone", onDestroyed);
          wc.off("destroyed", onDestroyed);
        } catch {
          // Ignore errors detaching from an already destroyed WebContents.
        }
      },
    });
  };

  const unsubscribeStore = store.subscribe((changedTabId, state) => {
    const attached = attachments.get(changedTabId);
    if (attached && state.webContentsId !== attached.webContentsId) {
      clearPickState(changedTabId, false);
      detachGuest(changedTabId);
    }
  });

  const startPick = async (tabId: string, options?: DesktopPreviewAnnotationStartOptions): Promise<void> => {
    if (deps.isClosing(tabId)) {
      throw new PreviewWebContentsNotFoundError({ tabId, webContentsId: -1 });
    }
    const wc = deps.requireWebContents(tabId);
    if (wc.isDestroyed()) {
      throw new PreviewWebContentsNotFoundError({ tabId, webContentsId: wc.id });
    }
    attachGuest(tabId, wc);
    const theme: DesktopPreviewAnnotationThemeMode = options?.theme === "dark" ? "dark" : "light";
    const sendEnabled = options?.sendEnabled === true;
    const wasActive = activePicks.has(tabId);
    activePicks.set(tabId, { tabId, webContentsId: wc.id, theme, sendEnabled });
    attempt({ operation: "startPick", tabId, webContentsId: wc.id }, () => {
      wc.send(ANNOTATION_THEME_CHANNEL, theme);
      wc.send(ANNOTATION_SEND_ENABLED_CHANNEL, sendEnabled);
      wc.send(START_PICK_CHANNEL, { theme, sendEnabled });
    });
    if (!wasActive) emitPickState(tabId, true);
  };

  const cancelPick = async (tabId: string): Promise<void> => {
    const existing = activePicks.get(tabId);
    if (existing) {
      clearPickState(tabId, true);
      return;
    }
    const tab = store.get().get(tabId);
    if (tab?.webContentsId != null) {
      const wc = port.fromId(tab.webContentsId);
      if (wc && !wc.isDestroyed()) {
        try {
          wc.send(CANCEL_PICK_CHANNEL);
        } catch {
          // Ignore best-effort cancel on idle tab.
        }
      }
    }
  };

  const setAnnotationTheme = async (
    tabId: string,
    theme: DesktopPreviewAnnotationThemeMode,
  ): Promise<void> => {
    const active = activePicks.get(tabId);
    if (active) active.theme = theme;
    const tab = store.get().get(tabId);
    if (tab?.webContentsId == null) return;
    const wc = port.fromId(tab.webContentsId);
    if (!wc || wc.isDestroyed()) return;
    attempt({ operation: "setAnnotationTheme", tabId, webContentsId: wc.id }, () => {
      wc.send(ANNOTATION_THEME_CHANNEL, theme);
    });
  };

  const setAnnotationSendEnabled = async (tabId: string, enabled: boolean): Promise<void> => {
    const active = activePicks.get(tabId);
    if (active) active.sendEnabled = enabled;
    const tab = store.get().get(tabId);
    if (tab?.webContentsId == null) return;
    const wc = port.fromId(tab.webContentsId);
    if (!wc || wc.isDestroyed()) return;
    attempt({ operation: "setAnnotationSendEnabled", tabId, webContentsId: wc.id }, () => {
      wc.send(ANNOTATION_SEND_ENABLED_CHANNEL, enabled);
    });
  };

  const captureElementAnnotation = async (
    tabId: string,
    options?: DirectAnnotationCaptureOptions,
  ): Promise<DesktopPreviewAnnotationCapturedEvent> => {
    const wc = deps.requireWebContents(tabId);
    if (wc.isDestroyed()) {
      throw new PreviewWebContentsNotFoundError({ tabId, webContentsId: wc.id });
    }
    const nowIso = store.nowIso();
    const pageUrl = sanitizeAnnotationPageUrl(wc.getURL());
    const pageTitle = sanitizeNullableTextField(wc.getTitle(), MAX_PAGE_TITLE_LENGTH);
    const rect = options?.rect ? sanitizeRect(options.rect) : null;
    const elements: DesktopPreviewAnnotationElementTarget[] = [];
    if (options?.element) {
      const sanitized = sanitizePickedElement(options.element, { pageUrl, pageTitle, pickedAt: nowIso });
      if (sanitized) {
        elements.push({ id: nextId("el"), element: sanitized, rect: rect ?? { x: 0, y: 0, width: 0, height: 0 } });
      }
    }
    const capture = await captureRedactedCrop(tabId, wc, rect && rect.width > 0 && rect.height > 0 ? rect : null);
    const annotation: DesktopPreviewAnnotationPayload = {
      id: nextId("ann"),
      pageUrl,
      pageTitle,
      comment: sanitizeTextField(options?.comment, MAX_COMMENT_LENGTH).trim(),
      elements,
      regions: rect && elements.length === 0 ? [{ id: nextId("reg"), rect }] : [],
      strokes: [],
      styleChanges: [],
      screenshot: capture.screenshot,
      createdAt: nowIso,
    };
    const event: DesktopPreviewAnnotationCapturedEvent = {
      tabId,
      annotation,
      submission: options?.submission === "send" ? "send" : "attach",
      ...(capture.failed ? { screenshotFailed: true } : {}),
    };
    emitCaptured(event);
    return event;
  };

  const tabClosed = (tabId: string): void => {
    clearPickState(tabId, true);
    detachGuest(tabId);
  };

  const destroy = (): void => {
    unsubscribeStore();
    for (const tabId of [...activePicks.keys()]) clearPickState(tabId, true);
    for (const tabId of [...attachments.keys()]) detachGuest(tabId);
    capturedListeners.clear();
    pickStateListeners.clear();
  };

  return {
    attachGuest,
    startPick,
    cancelPick,
    setAnnotationTheme,
    setAnnotationSendEnabled,
    captureElementAnnotation,
    isPicking: (tabId: string): boolean => activePicks.has(tabId),
    subscribeCaptured: (listener: (event: DesktopPreviewAnnotationCapturedEvent) => void): (() => void) => {
      capturedListeners.add(listener);
      return () => {
        capturedListeners.delete(listener);
      };
    },
    subscribePickState: (listener: (event: DesktopPreviewPickStateEvent) => void): (() => void) => {
      pickStateListeners.add(listener);
      return () => {
        pickStateListeners.delete(listener);
      };
    },
    tabClosed,
    destroy,
  };
};
