import type { CDPSession, ConsoleMessage, Page } from "playwright-core";
import type { LogKind } from "./observation.ts";
import type { PageDialogHandle } from "./pageAdapter.ts";

/**
 * Reloads past the HTTP cache (Chromium sends Cache-Control: no-cache). Playwright's page.reload has no cache bypass,
 * so this sends CDP Page.reload { ignoreCache: true } and waits for the new document's DOMContentLoaded, the
 * milestone the plain reload waits for.
 */
export async function reloadIgnoringCache(
  page: Pick<Page, "waitForEvent">,
  session: () => Promise<Pick<CDPSession, "send">>,
  timeoutMs: number,
): Promise<void> {
  const loaded = page.waitForEvent("domcontentloaded", { timeout: timeoutMs });
  try {
    await (await session()).send("Page.reload", { ignoreCache: true });
  } catch (err) {
    void loaded.catch(() => undefined);
    throw err;
  }
  await loaded;
}

export function mapConsoleKind(msg: ConsoleMessage): LogKind {
  const type = msg.type();
  if (type === "warning") return "console.warn";
  if (type === "error") return "console.error";
  if (type === "info") return "console.info";
  if (type === "debug") return "console.debug";
  return "console.log";
}

export function mapDialogType(type: string): PageDialogHandle["type"] {
  if (type === "confirm" || type === "prompt" || type === "beforeunload") return type;
  return "alert";
}

export function normalizePlaywrightKey(key: string): string {
  if (key === "Esc") return "Escape";
  if (key === " ") return "Space";
  return key;
}

/** Reads pixel dimensions from a PNG buffer's IHDR chunk, falling back to viewport size. */
export function parsePngDimensions(
  png: Buffer,
  fallback: { readonly width: number; readonly height: number },
): { readonly width: number; readonly height: number } {
  if (
    png.length >= 24 &&
    png[0] === 0x89 &&
    png[1] === 0x50 &&
    png[2] === 0x4e &&
    png[3] === 0x47 &&
    png[4] === 0x0d &&
    png[5] === 0x0a &&
    png[6] === 0x1a &&
    png[7] === 0x0a
  ) {
    const width = png.readUInt32BE(16);
    const height = png.readUInt32BE(20);
    if (width > 0 && height > 0) return { width, height };
  }
  return fallback;
}

/** Reads width/height from a valid JPEG SOF marker, or null. */
export function parseJpegDimensions(jpeg: Buffer): { readonly width: number; readonly height: number } | null {
  if (jpeg.length < 4 || jpeg[0] !== 0xff || jpeg[1] !== 0xd8) return null;
  let offset = 2;
  while (offset + 4 <= jpeg.length) {
    if (jpeg[offset] !== 0xff) return null;
    while (offset < jpeg.length && jpeg[offset] === 0xff) offset += 1;
    if (offset >= jpeg.length) return null;
    const marker = jpeg[offset] ?? 0;
    offset += 1;
    if (marker === 0xd9 || marker === 0xda) return null;
    if (marker === 0x01 || (marker >= 0xd0 && marker <= 0xd8)) continue;
    if (offset + 2 > jpeg.length) return null;
    const segmentLen = jpeg.readUInt16BE(offset);
    if (segmentLen < 2 || offset + segmentLen > jpeg.length) return null;
    const isSof =
      marker >= 0xc0 &&
      marker <= 0xcf &&
      marker !== 0xc4 &&
      marker !== 0xc8 &&
      marker !== 0xcc;
    if (isSof) {
      if (offset + 7 > jpeg.length) return null;
      const height = jpeg.readUInt16BE(offset + 3);
      const width = jpeg.readUInt16BE(offset + 5);
      return width > 0 && height > 0 ? { width, height } : null;
    }
    offset += segmentLen;
  }
  return null;
}

export function isCenterPoint(value: unknown): value is { readonly x: number; readonly y: number } {
  if (value === null || typeof value !== "object") return false;
  const obj = value as Record<string, unknown>;
  return (
    typeof obj["x"] === "number" &&
    Number.isFinite(obj["x"]) &&
    typeof obj["y"] === "number" &&
    Number.isFinite(obj["y"])
  );
}

export function isHiddenAfterScroll(value: unknown): boolean {
  if (value === null || typeof value !== "object") return false;
  return (value as Record<string, unknown>)["hiddenAfterScroll"] === true;
}

export function isStaleContextError(err: unknown): boolean {
  const msg = err instanceof Error ? err.message : String(err);
  return (
    msg.includes("Cannot find context with specified id") ||
    msg.includes("Execution context was destroyed") ||
    msg.includes("Execution context with given id not found")
  );
}

/** Races an evaluation against a bounded timeout and optional AbortSignal, terminating runaway execution via CDP on expiry or cancel. */
export async function evaluateExpressionWithTermination(input: {
  readonly evaluate: () => Promise<unknown>;
  readonly terminate: () => Promise<void>;
  readonly timeoutMs: number;
  readonly signal?: AbortSignal;
}): Promise<
  | { readonly ok: true; readonly value: unknown }
  | { readonly ok: false; readonly reason: "expired" | "unavailable" }
> {
  if (input.signal?.aborted) {
    return { ok: false, reason: "expired" };
  }
  const boundedMs = Math.max(50, input.timeoutMs);
  let timer: ReturnType<typeof setTimeout> | undefined;
  let terminateTimer: ReturnType<typeof setTimeout> | undefined;
  let interrupted = false;
  let onAbort: (() => void) | undefined;
  try {
    const evalPromise = input.evaluate().then(
      (value): { readonly ok: true; readonly value: unknown } => ({ ok: true, value }),
      (): { readonly ok: false; readonly reason: "unavailable" } => ({ ok: false, reason: "unavailable" }),
    );
    const interruptPromise = new Promise<{ readonly ok: false; readonly reason: "expired" }>((resolve) => {
      const trigger = (): void => {
        if (interrupted) return;
        interrupted = true;
        resolve({ ok: false, reason: "expired" });
      };
      timer = setTimeout(trigger, boundedMs);
      if (input.signal) {
        onAbort = trigger;
        if (input.signal.aborted) {
          trigger();
        } else {
          input.signal.addEventListener("abort", onAbort, { once: true });
        }
      }
    });
    const outcome = await Promise.race([evalPromise, interruptPromise]);
    if (interrupted) {
      // Terminate runaway JS execution so an infinite loop does not wedge the Chromium renderer.
      await Promise.race([
        input.terminate().catch(() => undefined),
        new Promise<void>((resolve) => {
          terminateTimer = setTimeout(resolve, 250);
        }),
      ]);
    }
    return outcome;
  } finally {
    if (timer !== undefined) clearTimeout(timer);
    if (terminateTimer !== undefined) clearTimeout(terminateTimer);
    if (onAbort && input.signal) {
      input.signal.removeEventListener("abort", onAbort);
    }
  }
}
