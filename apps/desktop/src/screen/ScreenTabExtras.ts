// Extracted S2-01 (fetch, fill_secret, fill_login, fill_card), S2-06 (select_tab), S2-07 (read_page),
// and S2-08 (screenshot) handlers for ScreenTabOps.ts so every module stays well below 950 lines.
import { createHash } from "node:crypto";
import type { AgentTabRef, AutomationPort } from "../preview/automation/AutomationPort.ts";
import type { Observation } from "../preview/automation/Observation.ts";
import { zoomedViewport } from "../preview/screencastCrop.ts";
import { formatInlinePdfFallback, isLikelyPdfUrl, isPdfContentType } from "./InlinePdfRead.ts";
import { PDF_TEXT_LIMITS } from "./PdfText.ts";
import { runCredentialFillWithDiagnostics } from "./ScreenTabAuthFill.ts";

/** tab.read() of a PDF tab asks for the whole extracted text, then pages it like any page text. */
const PDF_READ_MAX_CHARS = PDF_TEXT_LIMITS.maxTextChars;
import {
  attachVerification,
  captureActionSnapshot,
  classifyBrowserActionOutcome,
  isRefusal,
  receiptToOutcome,
  recordScreenshotScale,
  refused,
  type ScreenTabOutcome,
} from "./ScreenTabVerify.ts";

export interface ExtraOpInput {
  readonly port: AutomationPort;
  readonly id: string;
  readonly tabRef: AgentTabRef;
  readonly request: Record<string, unknown>;
  readonly deadline: number;
  readonly now: () => number;
  readonly maxReplyBytes: number;
}

/** Handles tabless ops (`list_tabs`, `select_tab`, claims of the person's tabs). Returns null if op requires a `tabRef`. */
export async function serveTablessOp(
  port: AutomationPort,
  op: string,
  request: Record<string, unknown>,
  maxReplyBytes: number,
  call?: { readonly id: string; readonly deadline: number },
): Promise<ScreenTabOutcome | null> {
  if (op === "claim_external_tab") {
    const { engine, tabId, mentionId, expectedOrigin, expectedUrl } = request;
    const optional = [mentionId, expectedOrigin, expectedUrl];
    if (engine !== "builtin" || !port.claimPersonTab || !call) return refused("unsupported_op");
    if (typeof tabId !== "string" || optional.some((value) => value !== undefined && typeof value !== "string")) return refused("params_not_allowed");
    const claimed = await port.claimPersonTab(call.id, {
      tabId,
      mentioned: mentionId !== undefined,
      ...(typeof expectedOrigin === "string" ? { expectedOrigin } : {}),
      ...(typeof expectedUrl === "string" ? { expectedUrl } : {}),
      deadlineAt: call.deadline,
    });
    if (isRefusal(claimed)) return refused(claimed.reason);
    return { kind: "ok", tabRef: claimed.tabRef, value: { owner: claimed.owner, url: claimed.url, title: claimed.title } };
  }
  if (op === "release_claimed_tabs") {
    const through = request["through"];
    if (!port.releaseClaimedTabs) return refused("unsupported_op");
    return typeof through === "string" && port.releaseClaimedTabs(through) ? { kind: "ok" } : refused("params_not_allowed");
  }
  if (op === "list_tabs") {
    const listed = await port.listTabs();
    if (isRefusal(listed)) return refused(listed.reason);
    const value = { tabs: [...listed.tabs, ...(listed.unclaimed ?? [])] };
    return Buffer.byteLength(JSON.stringify(value), "utf8") <= maxReplyBytes ? { kind: "ok", value } : refused("unavailable");
  }
  if (op === "select_tab") {
    const tabId = request["tabId"];
    const url = request["url"];
    const mentionId = request["mentionId"];
    const identity = request["identity"];
    if (
      (tabId !== undefined && typeof tabId !== "string") ||
      (url !== undefined && typeof url !== "string") ||
      (mentionId !== undefined && typeof mentionId !== "string") ||
      (identity !== undefined && typeof identity !== "string")
    ) {
      return refused("params_not_allowed");
    }
    const selected = await port.selectTab({
      ...(typeof tabId === "string" ? { tabId } : {}),
      ...(typeof url === "string" ? { url } : {}),
      ...(typeof mentionId === "string" ? { mentionId } : {}),
      ...(typeof identity === "string" ? { identity } : {}),
    });
    if (isRefusal(selected)) return refused(selected.reason);
    return {
      kind: "ok",
      tabRef: selected.tabRef,
      value: { owner: selected.owner, url: selected.url, title: selected.title },
    };
  }
  return null;
}

function renderObservedPage(obs: Observation, format: "markdown" | "text"): string {
  const lines: string[] = [];
  for (const el of obs.elements) {
    if (el.omitted !== undefined) continue;
    const piece = el.text?.trim() || (el.role !== "text" ? el.name?.trim() : "") || "";
    if (format === "text") {
      if (piece) lines.push(piece);
      continue;
    }
    if (el.role === "heading" && piece) {
      const level = typeof el.level === "number" && el.level >= 1 && el.level <= 6 ? el.level : 1;
      lines.push(`${"#".repeat(level)} ${piece}`);
    } else if (el.role === "link" && el.href) {
      const label = piece || el.href;
      lines.push(`[${label}](${el.href})`);
    } else if (el.role === "listitem" && piece) {
      lines.push(`- ${piece}`);
    } else if (el.role === "code" && piece) {
      lines.push(`\`${piece}\``);
    } else if (piece) {
      lines.push(piece);
    }
  }
  return lines.join("\n");
}

function isUtf8Continuation(byte: number | undefined): boolean {
  return byte !== undefined && (byte & 0xc0) === 0x80;
}

function sliceUtf8Safe(
  fullBuf: Buffer,
  requestedOffset: number,
  maxBytes: number | undefined,
  maxChars: number | undefined,
): { readonly startByte: number; readonly endByte: number; readonly text: string } {
  const totalBytes = fullBuf.byteLength;
  let startByte = Math.min(Math.max(0, requestedOffset), totalBytes);
  while (startByte < totalBytes && isUtf8Continuation(fullBuf[startByte])) {
    startByte += 1;
  }
  let endByte = maxBytes !== undefined ? Math.min(totalBytes, startByte + maxBytes) : totalBytes;
  if (endByte < totalBytes) {
    while (endByte > startByte && isUtf8Continuation(fullBuf[endByte])) {
      endByte -= 1;
    }
  }
  let text = fullBuf.subarray(startByte, endByte).toString("utf8");
  if (maxChars !== undefined && text.length > maxChars) {
    let charCap = maxChars;
    if (charCap > 0) {
      const code = text.charCodeAt(charCap - 1);
      if (code >= 0xd800 && code <= 0xdbff) charCap -= 1;
    }
    text = text.slice(0, charCap);
    endByte = startByte + Buffer.byteLength(text, "utf8");
  }
  return { startByte, endByte, text };
}

export async function serveReadPageOp(input: ExtraOpInput): Promise<ScreenTabOutcome> {
  const { port, tabRef, request, deadline, now, maxReplyBytes } = input;
  const format = request["format"] ?? "markdown";
  const offset = request["offset"] ?? 0;
  const revision = request["revision"];
  const maxBytes = request["maxBytes"];
  const maxChars = request["maxChars"];
  const settleMs = request["settleMs"];
  const timeoutMs = request["timeoutMs"];
  const scope = request["scope"];
  if (
    (format !== "markdown" && format !== "text") ||
    !Number.isSafeInteger(offset) ||
    (offset as number) < 0 ||
    (revision !== undefined && typeof revision !== "string") ||
    (maxBytes !== undefined && (!Number.isSafeInteger(maxBytes) || (maxBytes as number) < 1)) ||
    (maxChars !== undefined && (!Number.isSafeInteger(maxChars) || (maxChars as number) < 1)) ||
    (settleMs !== undefined && (!Number.isSafeInteger(settleMs) || (settleMs as number) < 0)) ||
    (timeoutMs !== undefined && (!Number.isSafeInteger(timeoutMs) || (timeoutMs as number) < 0)) ||
    (scope !== undefined && (typeof scope !== "string" || scope.length === 0 || scope.length > 2_048))
  ) {
    return refused("params_not_allowed");
  }
  const effectiveDeadline = typeof timeoutMs === "number" ? Math.min(deadline, now() + timeoutMs) : deadline;
  if (now() >= effectiveDeadline) return refused("expired");
  if (typeof settleMs === "number" && settleMs > 0) {
    const waitMs = Math.min(settleMs, Math.max(0, effectiveDeadline - now()));
    if (waitMs > 0) await new Promise((resolve) => setTimeout(resolve, waitMs));
    if (now() >= effectiveDeadline) return refused("expired");
  }
  const cap = typeof maxChars === "number" ? maxChars : undefined;
  const byteCap = typeof maxBytes === "number" ? maxBytes : undefined;
  const offsetNum = offset as number;
  // Leave headroom in observe()'s budget when reading from offset 0 with only maxChars; preserve full budget for pagination.
  const observeOpts = {
    ...(offsetNum === 0 && cap !== undefined && byteCap === undefined ? { limits: { maxTextChars: cap + 16_384 } } : {}),
    ...(typeof scope === "string" ? { scope } : {}),
  };
  const obs = await port.observe(tabRef, Object.keys(observeOpts).length > 0 ? observeOpts : undefined);
  if (isRefusal(obs)) return refused(obs.reason);
  let fullText = renderObservedPage(obs, format);
  let detectedContentType: string | undefined;
  let pdfTruncated = false;

  // BT-K09: Chromium renders an inline PDF in a viewer whose DOM/AX text is empty or only stub chrome (rules, page
  // counters). A PDF tab is read from the document itself: its extracted text, else structured PDF metadata with the
  // reason no text came out. A .pdf URL whose page shows no words is checked the same way.
  const obsIsPdf = isPdfContentType(obs.contentType);
  if (obsIsPdf || (isLikelyPdfUrl(obs.url) && !/[\p{L}\p{N}]/u.test(fullText))) {
    let confirmedPdf = obsIsPdf;
    let pdfByteSize: number | undefined;
    let extractedPdfText: string | null = null;
    let pdfNote: string | undefined;
    if (typeof port.fetchInTab === "function" && /^https?:\/\//i.test(obs.url)) {
      const fetched = await port.fetchInTab(tabRef, obs.url, { format: "text", maxChars: PDF_READ_MAX_CHARS, deadlineAt: effectiveDeadline }).catch(() => null);
      if (fetched && isRefusal(fetched)) {
        // The masking refused or lost its history: the read refuses the same way (nothing may be guessed).
        if (fetched.reason === "redaction_refused" || fetched.reason === "redaction_history_lost") return refused(fetched.reason);
      } else if (fetched) {
        if (fetched.pdf !== undefined) {
          confirmedPdf = true;
          pdfByteSize = fetched.byteLength;
          pdfTruncated = fetched.truncated;
          extractedPdfText = fetched.pdf.status === "text" && fetched.text.trim().length > 0 ? fetched.text : null;
          pdfNote = fetched.pdf.note;
        } else if (fetched.ok && fetched.contentType.trim().length > 0) {
          confirmedPdf = false;
        }
      }
    }
    // A page that only embeds a PDF (the fetch answered it as another type) keeps its own text; without an answer a
    // PDF tab whose page shows no words gets the PDF fallback.
    if (confirmedPdf && (pdfByteSize !== undefined || extractedPdfText !== null || pdfNote !== undefined || !/[\p{L}\p{N}]/u.test(fullText))) {
      detectedContentType = "application/pdf";
      fullText =
        extractedPdfText ??
        formatInlinePdfFallback({
          url: obs.url,
          title: obs.title,
          format,
          ...(pdfByteSize !== undefined ? { byteSize: pdfByteSize } : {}),
          ...(pdfTruncated ? { truncated: true } : {}),
          ...(pdfNote !== undefined ? { note: pdfNote } : {}),
        });
    }
  }

  const fullBuf = Buffer.from(fullText, "utf8");
  const totalBytes = fullBuf.byteLength;
  const hash = createHash("sha256").update(fullBuf).digest("hex").slice(0, 12);
  const currentRevision = `r-${obs.surfaceGeneration}-${hash}`;
  if (typeof revision === "string" && revision !== currentRevision) {
    return refused("stale_generation");
  }
  const { startByte, endByte, text } = sliceUtf8Safe(fullBuf, offsetNum, byteCap, cap);
  const nextOffset = endByte < totalBytes ? endByte : undefined;
  const truncated = obs.truncated || pdfTruncated || endByte < totalBytes;
  const value = {
    url: obs.url,
    title: obs.title,
    text,
    ...(detectedContentType !== undefined ? { contentType: detectedContentType } : {}),
    format,
    offset: startByte,
    ...(nextOffset !== undefined ? { nextOffset } : {}),
    totalBytes,
    revision: currentRevision,
    truncated,
    omitted: obs.omitted,
  };
  return Buffer.byteLength(JSON.stringify(value), "utf8") <= maxReplyBytes ? { kind: "ok", value } : refused("unavailable");
}

function parseRegion(raw: unknown): { readonly x: number; readonly y: number; readonly width: number; readonly height: number } | null {
  if (raw === null || typeof raw !== "object" || Array.isArray(raw)) return null;
  const obj = raw as Record<string, unknown>;
  const { x, y, width, height } = obj;
  if (
    typeof x !== "number" ||
    !Number.isFinite(x) ||
    x < 0 ||
    typeof y !== "number" ||
    !Number.isFinite(y) ||
    y < 0 ||
    typeof width !== "number" ||
    !Number.isFinite(width) ||
    width <= 0 ||
    typeof height !== "number" ||
    !Number.isFinite(height) ||
    height <= 0
  ) {
    return null;
  }
  return { x, y, width, height };
}

export async function serveScreenshotOp(input: ExtraOpInput): Promise<ScreenTabOutcome> {
  const { port, tabRef, request, deadline, maxReplyBytes } = input;
  const fullPage = request["fullPage"];
  const nativePixels = request["nativePixels"];
  const rawRegion = request["region"];
  const region = rawRegion === undefined ? undefined : parseRegion(rawRegion);
  const format = request["format"];
  const quality = request["quality"];
  if (
    (fullPage !== undefined && typeof fullPage !== "boolean") ||
    (nativePixels !== undefined && typeof nativePixels !== "boolean") ||
    (fullPage && region) ||
    (rawRegion !== undefined && !region) ||
    (format !== undefined && format !== "png" && format !== "jpeg") ||
    (quality !== undefined && (typeof quality !== "number" || !Number.isFinite(quality) || quality < 1 || quality > 100))
  ) {
    return refused("params_not_allowed");
  }
  const captured = await port.capturePng(tabRef, {
    deadlineAt: deadline,
    ...(fullPage ? { fullPage: true } : {}),
    ...(nativePixels ? { nativePixels: true } : {}),
    ...(region ? { region } : {}),
    ...(format !== undefined ? { format } : {}),
    ...(typeof quality === "number" ? { quality } : {}),
  });
  if (isRefusal(captured)) return refused(captured.reason, captured.diagnostic);
  // A region without its place keeps the last whole capture's scale: the host then places it by its rectangle.
  const { source, visualViewport } = captured;
  const whole = source ?? (region === undefined ? captured : undefined);
  if (whole && !fullPage) recordScreenshotScale(port, tabRef, whole.width, whole.height, whole.cssWidth, whole.cssHeight, visualViewport);
  const pixelWidth = captured.width;
  const pixelHeight = captured.height;
  const cssWidth = captured.cssWidth ?? pixelWidth;
  const cssHeight = captured.cssHeight ?? pixelHeight;
  const effectiveCssWidth =
    captured.visualViewport &&
    captured.visualViewport.scale > 0 &&
    captured.visualViewport.scale !== 1 &&
    captured.visualViewport.width > 0
      ? captured.visualViewport.width
      : cssWidth;
  const scale = effectiveCssWidth > 0 ? Math.round((pixelWidth / effectiveCssWidth) * 1000) / 1000 : 1;
  const dpr = captured.dpr ?? scale;
  const pageScaleFactor = captured.pageScaleFactor ?? 1;
  const value = {
    ...(captured.fullPage ? { fullPage: true } : {}),
    ...(captured.nativePixels ? { nativePixels: true } : {}),
    ...(captured.emulatedViewport ? { emulatedViewport: true } : {}),
    mimeType: captured.mimeType,
    base64: Buffer.from(captured.png).toString("base64"),
    width: pixelWidth,
    height: pixelHeight,
    pixelWidth,
    pixelHeight,
    cssWidth,
    cssHeight,
    scale,
    dpr,
    pageScaleFactor,
    ...(captured.visualViewport !== undefined ? { visualViewport: captured.visualViewport } : {}),
    ...(source !== undefined
      ? {
          sourceWidth: source.width,
          sourceHeight: source.height,
          sourceCssWidth: zoomedViewport(visualViewport)?.width ?? source.cssWidth,
          sourceCssHeight: zoomedViewport(visualViewport)?.height ?? source.cssHeight,
          cropX: source.cropX,
          cropY: source.cropY,
        }
      : {}),
  };
  return Buffer.byteLength(JSON.stringify(value), "utf8") <= maxReplyBytes ? { kind: "ok", value } : refused("image_too_large");
}

const LIVE_FRAME_MAX_WIDTH = 960;
/** The widest frame of a viewer that sent a frameCap (its fields are checked in AutomationLiveFrameAction.ts). */
const LIVE_FRAME_HD_MAX_WIDTH = 1920;
const LIVE_FRAME_MIN_WIDTH = 16;
const LIVE_FRAME_DEFAULT_QUALITY = 70;
const LIVE_FRAME_MAX_BYTES = 256 * 1024;

export async function serveLiveFrameOp(input: ExtraOpInput): Promise<ScreenTabOutcome> {
  const { port, tabRef, request, deadline, maxReplyBytes } = input;
  const maxWidth = request["maxWidth"];
  const quality = request["quality"];
  const allowHumanOwner = request["allowHumanOwner"];
  const frameCap = request["frameCap"];
  const widthLimit = frameCap === undefined ? LIVE_FRAME_MAX_WIDTH : LIVE_FRAME_HD_MAX_WIDTH;
  if (
    (frameCap !== undefined && (typeof frameCap !== "object" || frameCap === null || Array.isArray(frameCap))) ||
    (maxWidth !== undefined && (!Number.isSafeInteger(maxWidth) || (maxWidth as number) < LIVE_FRAME_MIN_WIDTH || (maxWidth as number) > widthLimit)) ||
    (quality !== undefined && (!Number.isSafeInteger(quality) || (quality as number) < 1 || (quality as number) > 100)) ||
    (allowHumanOwner !== undefined && typeof allowHumanOwner !== "boolean")
  ) {
    return refused("params_not_allowed");
  }
  if (typeof port.captureLiveFrame !== "function") {
    return refused("unsupported_op");
  }
  // Wall-clock Unix epoch ms recorded before pixels are read (matches preview_frames.rs:63).
  const capturedAt = Date.now();
  const captured = await port.captureLiveFrame(tabRef, {
    deadlineAt: deadline,
    ...(typeof maxWidth === "number" ? { maxWidth } : frameCap === undefined ? { maxWidth: LIVE_FRAME_MAX_WIDTH } : {}),
    quality: typeof quality === "number" ? quality : LIVE_FRAME_DEFAULT_QUALITY,
    maxBytes: LIVE_FRAME_MAX_BYTES,
    allowHumanOwner: allowHumanOwner === true,
    ...(frameCap !== undefined ? { frameCap } : {}),
  });
  if (isRefusal(captured)) return refused(captured.reason);
  if (
    captured.mimeType !== "image/jpeg" ||
    captured.png.byteLength < 2 ||
    captured.png[0] !== 0xff ||
    captured.png[1] !== 0xd8
  ) {
    return refused("unavailable");
  }
  if (captured.png.byteLength > LIVE_FRAME_MAX_BYTES) {
    return refused("image_too_large");
  }
  const value = {
    mimeType: "image/jpeg",
    base64: Buffer.from(captured.png).toString("base64"),
    width: captured.width,
    height: captured.height,
    ...(captured.cssWidth !== undefined ? { viewportWidth: Math.round(captured.cssWidth) } : {}),
    ...(captured.cssHeight !== undefined ? { viewportHeight: Math.round(captured.cssHeight) } : {}),
    capturedAt,
  };
  return Buffer.byteLength(JSON.stringify(value), "utf8") <= maxReplyBytes ? { kind: "ok", value } : refused("image_too_large");
}

const DISALLOWED_LIVE_CONTROL_CHAR = /[\u0000-\u0008\u000B\u000C\u000E-\u001F\u007F-\u009F]/u;

function isValidLiveInputText(value: unknown): value is string {
  if (typeof value !== "string" || value.length === 0) return false;
  if (DISALLOWED_LIVE_CONTROL_CHAR.test(value)) return false;
  let scalars = 0;
  for (const _ of value) {
    scalars += 1;
    if (scalars > 10_000) return false;
  }
  return true;
}

function parseLiveViewInputEvent(
  raw: unknown,
): import("../preview/automation/AutomationLiveControl.ts").LiveViewInputEventPayload | null {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return null;
  const obj = raw as Record<string, unknown>;
  const inRange = (v: unknown, min: number, max: number): v is number =>
    typeof v === "number" && Number.isSafeInteger(v) && v >= min && v <= max;
  switch (obj["type"]) {
    case "mouse": {
      const action = obj["action"];
      const button = obj["button"];
      if (
        (action !== "move" && action !== "down" && action !== "up") ||
        (button !== "none" && button !== "left" && button !== "middle" && button !== "right") ||
        !inRange(obj["x"], 0, 16_384) ||
        !inRange(obj["y"], 0, 16_384) ||
        !inRange(obj["buttons"], 0, 7) ||
        !inRange(obj["clickCount"], 0, 10) ||
        !inRange(obj["modifiers"], 0, 15)
      ) {
        return null;
      }
      return {
        type: "mouse",
        action,
        x: obj["x"],
        y: obj["y"],
        button,
        buttons: obj["buttons"],
        clickCount: obj["clickCount"],
        modifiers: obj["modifiers"],
      };
    }
    case "wheel":
      if (
        !inRange(obj["x"], 0, 16_384) ||
        !inRange(obj["y"], 0, 16_384) ||
        !inRange(obj["deltaX"], -32_768, 32_768) ||
        !inRange(obj["deltaY"], -32_768, 32_768) ||
        !inRange(obj["modifiers"], 0, 15)
      ) {
        return null;
      }
      return {
        type: "wheel",
        x: obj["x"],
        y: obj["y"],
        deltaX: obj["deltaX"],
        deltaY: obj["deltaY"],
        modifiers: obj["modifiers"],
      };
    case "key": {
      const action = obj["action"];
      const key = obj["key"];
      const code = obj["code"];
      const keyCode = obj["keyCode"];
      const text = obj["text"];
      if (
        (action !== "down" && action !== "up") ||
        typeof key !== "string" ||
        key.length === 0 ||
        key.length > 64 ||
        typeof code !== "string" ||
        code.length > 64 ||
        (keyCode !== undefined && !inRange(keyCode, 0, 65_535)) ||
        (text !== undefined && !isValidLiveInputText(text)) ||
        !inRange(obj["modifiers"], 0, 15)
      ) {
        return null;
      }
      return {
        type: "key",
        action,
        key,
        code,
        ...(keyCode !== undefined ? { keyCode } : {}),
        ...(text !== undefined ? { text } : {}),
        modifiers: obj["modifiers"],
      };
    }
    case "text":
      if (!isValidLiveInputText(obj["text"])) {
        return null;
      }
      return { type: "text", text: obj["text"] };
    case "probe":
      if (!inRange(obj["x"], 0, 16_384) || !inRange(obj["y"], 0, 16_384)) return null;
      return { type: "probe", x: obj["x"], y: obj["y"] };
    case "history":
      if (obj["direction"] !== "back" && obj["direction"] !== "forward") return null;
      return { type: "history", direction: obj["direction"] };
    case "reload":
      if (obj["ignoreCache"] !== undefined && typeof obj["ignoreCache"] !== "boolean") return null;
      return { type: "reload", ...(obj["ignoreCache"] !== undefined ? { ignoreCache: obj["ignoreCache"] } : {}) };
    default:
      return null;
  }
}

export async function serveHumanTakeControlOp(input: ExtraOpInput): Promise<ScreenTabOutcome> {
  if (typeof input.port.humanTakeControl !== "function") return refused("unsupported_op");
  const res = await input.port.humanTakeControl(input.tabRef);
  if (isRefusal(res)) return refused(res.reason);
  return { kind: "ok", value: res };
}

export async function serveHumanReleaseControlOp(input: ExtraOpInput): Promise<ScreenTabOutcome> {
  if (typeof input.port.humanReleaseControl !== "function") return refused("unsupported_op");
  const res = await input.port.humanReleaseControl(input.tabRef);
  if (isRefusal(res)) return refused(res.reason);
  return { kind: "ok", value: res };
}

export async function serveHumanInputOp(input: ExtraOpInput): Promise<ScreenTabOutcome> {
  if (typeof input.port.humanInput !== "function") return refused("unsupported_op");
  const event = parseLiveViewInputEvent(input.request["event"]);
  if (!event) return refused("params_not_allowed");
  const res = await input.port.humanInput(input.tabRef, event);
  if (isRefusal(res)) return refused(res.reason);
  return { kind: "ok", value: res };
}

export async function serveHumanNavigateOp(input: ExtraOpInput): Promise<ScreenTabOutcome> {
  if (typeof input.port.humanNavigate !== "function") return refused("unsupported_op");
  const url = input.request["url"];
  if (typeof url !== "string" || url.length === 0) return refused("params_not_allowed");
  const res = await input.port.humanNavigate(input.tabRef, url, { deadlineAt: input.deadline });
  if (isRefusal(res)) return refused(res.reason);
  return { kind: "ok", value: res };
}

export async function serveFetchOp(input: ExtraOpInput): Promise<ScreenTabOutcome> {
  const { port, tabRef, request, deadline, maxReplyBytes } = input;
  const url = request["url"];
  const format = request["format"];
  const maxChars = request["maxChars"];
  if (
    typeof url !== "string" ||
    url.length === 0 ||
    (format !== undefined && format !== "markdown" && format !== "text") ||
    (maxChars !== undefined && (!Number.isSafeInteger(maxChars) || (maxChars as number) < 1))
  ) {
    return refused("params_not_allowed");
  }
  if (typeof port.fetchInTab !== "function") return refused("unavailable");
  const fetched = await port.fetchInTab(tabRef, url, {
    ...(format !== undefined ? { format } : {}),
    ...(typeof maxChars === "number" ? { maxChars } : {}),
    deadlineAt: deadline,
  });
  if (isRefusal(fetched)) return refused(fetched.reason);
  return Buffer.byteLength(JSON.stringify(fetched), "utf8") <= maxReplyBytes ? { kind: "ok", value: fetched } : refused("unavailable");
}

const snapshotTarget = (node: { readonly backendNodeId?: number; readonly frameId?: string }) => ({
  ...(node.backendNodeId !== undefined ? { targetBackendNodeId: node.backendNodeId } : {}),
  ...(node.frameId !== undefined ? { targetFrameId: node.frameId } : {}),
});

export async function serveFillSecretOp(input: ExtraOpInput): Promise<ScreenTabOutcome> {
  const { port, id, tabRef, request, deadline, now } = input;
  const origin = request["origin"];
  const value = request["value"];
  const fillKind = request["kind"];
  if (
    typeof origin !== "string" ||
    origin.length === 0 ||
    typeof value !== "string" ||
    value.length === 0 ||
    (fillKind !== undefined && fillKind !== "secret" && fillKind !== "one_time_code")
  ) {
    return refused("params_not_allowed");
  }
  return runCredentialFillWithDiagnostics({
    port,
    id,
    tabRef,
    origin,
    request,
    deadline,
    now,
    executeFill: async (node) => {
      const before = await captureActionSnapshot(port, tabRef, {
        ...snapshotTarget(node),
        deadline,
        now,
      });
      const receipt = await port.fillSecret(
        id,
        tabRef,
        {
          origin,
          ...node,
          ...(fillKind !== undefined ? { kind: fillKind } : {}),
          deadlineAt: deadline,
        },
        value,
      );
      const base = receiptToOutcome(receipt);
      if (base.kind !== "ok") return base;
      const after = before
        ? await captureActionSnapshot(port, tabRef, {
            ...snapshotTarget(node),
            deadline,
            now,
          })
        : null;
      const verification = classifyBrowserActionOutcome("fill_secret", before, after);
      return attachVerification({ ...base, value: { filled: true, delivery: "complete" } }, verification);
    },
  });
}

const optNonEmptyString = (raw: unknown): string | undefined | null => {
  if (raw === undefined) return undefined;
  if (typeof raw !== "string") return null;
  return raw.length > 0 ? raw : undefined;
};

export async function serveFillLoginOp(input: ExtraOpInput): Promise<ScreenTabOutcome> {
  const { port, id, tabRef, request, deadline, now } = input;
  const origin = request["origin"];
  const nested =
    typeof request["credentials"] === "object" && request["credentials"] !== null && !Array.isArray(request["credentials"])
      ? (request["credentials"] as Record<string, unknown>)
      : undefined;
  const username = optNonEmptyString(request["username"] ?? nested?.["username"]);
  const password = optNonEmptyString(request["password"] ?? nested?.["password"]);
  if (
    typeof origin !== "string" ||
    origin.length === 0 ||
    username === null ||
    password === null ||
    (!username && !password)
  ) {
    return refused("params_not_allowed");
  }
  const fillLogin = port.fillLogin;
  if (typeof fillLogin !== "function") return refused("unavailable");
  return runCredentialFillWithDiagnostics({
    port,
    id,
    tabRef,
    origin,
    request,
    deadline,
    now,
    executeFill: async (node) => {
      const before = await captureActionSnapshot(port, tabRef, {
        ...snapshotTarget(node),
        deadline,
        now,
      });
      const res = await fillLogin.call(
        port,
        id,
        tabRef,
        { origin, ...node, deadlineAt: deadline },
        { ...(username !== undefined ? { username } : {}), ...(password !== undefined ? { password } : {}) },
      );
      const base = receiptToOutcome(res.receipt);
      if (base.kind !== "ok") return base;
      const delivery = res.delivery ?? "none";
      const filledFields = res.filledFields;
      const after = before
        ? await captureActionSnapshot(port, tabRef, {
            ...snapshotTarget(node),
            deadline,
            now,
          })
        : null;
      const verification = classifyBrowserActionOutcome("fill_login", before, after);
      return attachVerification(
        {
          ...base,
          value: {
            filled: delivery !== "none",
            delivery,
            ...(filledFields !== undefined ? { filledFields } : {}),
          },
        },
        verification,
      );
    },
  });
}

export async function serveFillCardOp(input: ExtraOpInput): Promise<ScreenTabOutcome> {
  const { port, id, tabRef, request, deadline, now } = input;
  const origin = request["origin"];
  const nested =
    typeof request["card"] === "object" && request["card"] !== null && !Array.isArray(request["card"])
      ? (request["card"] as Record<string, unknown>)
      : undefined;
  const number = optNonEmptyString(request["number"] ?? nested?.["number"]);
  const expMonth = optNonEmptyString(
    request["expiryMonth"] ?? request["expMonth"] ?? nested?.["expiryMonth"] ?? nested?.["expMonth"],
  );
  const expYear = optNonEmptyString(
    request["expiryYear"] ?? request["expYear"] ?? nested?.["expiryYear"] ?? nested?.["expYear"],
  );
  const cvc = optNonEmptyString(request["cvc"] ?? nested?.["cvc"]);
  const name = optNonEmptyString(request["name"] ?? nested?.["name"]);
  if (
    typeof origin !== "string" ||
    origin.length === 0 ||
    number === null ||
    expMonth === null ||
    expYear === null ||
    cvc === null ||
    name === null ||
    (!number && !expMonth && !expYear && !cvc && !name)
  ) {
    return refused("params_not_allowed");
  }
  const fillCard = port.fillCard;
  if (typeof fillCard !== "function") return refused("unavailable");
  return runCredentialFillWithDiagnostics({
    port,
    id,
    tabRef,
    origin,
    request,
    deadline,
    now,
    executeFill: async (node) => {
      const before = await captureActionSnapshot(port, tabRef, {
        ...snapshotTarget(node),
        deadline,
        now,
      });
      const res = await fillCard.call(
        port,
        id,
        tabRef,
        { origin, ...node, deadlineAt: deadline },
        {
          ...(number !== undefined ? { number } : {}),
          ...(expMonth !== undefined ? { expMonth } : {}),
          ...(expYear !== undefined ? { expYear } : {}),
          ...(cvc !== undefined ? { cvc } : {}),
          ...(name !== undefined ? { name } : {}),
        },
      );
      const base = receiptToOutcome(res.receipt);
      if (base.kind !== "ok") return base;
      const delivery = res.delivery ?? "none";
      const filledFields = res.filledFields;
      const after = before
        ? await captureActionSnapshot(port, tabRef, {
            ...snapshotTarget(node),
            deadline,
            now,
          })
        : null;
      const verification = classifyBrowserActionOutcome("fill_card", before, after);
      return attachVerification(
        {
          ...base,
          value: {
            filled: delivery !== "none",
            delivery,
            ...(filledFields !== undefined ? { filledFields } : {}),
          },
        },
        verification,
      );
    },
  });
}
