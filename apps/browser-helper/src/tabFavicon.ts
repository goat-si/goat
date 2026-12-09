// Best-effort same-origin, non-credentialed page favicon capture for headless browser-helper.
// Emits a bounded (<= 12 KiB) side-channel NDJSON `{ t: "tabFavicon", tabId, origin, dataUrl }`
// frame recognized by `crates/goat2-host-screen/src/screen/browser_helper/io.rs`.
import type { PageLike } from "./pageAdapter.ts";

export const MAX_HELPER_FAVICON_DATA_URL_LEN = 12_288;
const CAPTURE_TIMEOUT_MS = 1_200;

export type TabFaviconEmitter = (frame: {
  readonly t: "tabFavicon";
  readonly tabId: string;
  readonly origin: string;
  readonly dataUrl: string;
}) => void;

let activeEmitter: TabFaviconEmitter | null = null;
const sentOriginByTab = new Map<string, string>();

export function setTabFaviconEmitter(emitter: TabFaviconEmitter | null): void {
  activeEmitter = emitter;
  if (emitter === null) sentOriginByTab.clear();
}

function safeHttpOrigin(rawUrl: string): string | null {
  try {
    const parsed = new URL(rawUrl);
    return parsed.protocol === "http:" || parsed.protocol === "https:" ? parsed.origin : null;
  } catch {
    return null;
  }
}

function buildCaptureExpression(expectedOrigin: string): string {
  const originJson = JSON.stringify(expectedOrigin);
  return `(async () => {
    try {
      const expectedOrigin = ${originJson};
      if (location.origin !== expectedOrigin) return null;
      const links = Array.from(document.querySelectorAll('link[rel*="icon" i]'));
      const candidates = [];
      for (const link of links) {
        const href = typeof link.href === "string" ? link.href.trim() : "";
        if (!href) continue;
        if (href.startsWith("data:image/png;base64,")) {
          candidates.push(href);
          continue;
        }
        try {
          const parsed = new URL(href, location.href);
          if (parsed.origin === expectedOrigin) candidates.push(parsed.href);
        } catch {}
        if (candidates.length >= 4) break;
      }
      const fallbackUrl = expectedOrigin + "/favicon.ico";
      if (!candidates.includes(fallbackUrl)) candidates.push(fallbackUrl);
      for (const candidate of candidates) {
        try {
          let blob;
          if (candidate.startsWith("data:image/png;base64,")) {
            if (candidate.length <= 12288) return candidate;
            const resp = await fetch(candidate);
            blob = await resp.blob();
          } else {
            const resp = await fetch(candidate, { credentials: "omit", redirect: "error" });
            if (!resp.ok) continue;
            const ct = (resp.headers.get("content-type") || "").toLowerCase();
            if (ct.includes("svg")) continue;
            blob = await resp.blob();
          }
          if (blob.size === 0 || blob.size > 100000) continue;
          const bitmap = await createImageBitmap(blob);
          try {
            if (bitmap.width <= 0 || bitmap.height <= 0 || bitmap.width * bitmap.height > 1048576) continue;
            const scale = Math.min(32 / bitmap.width, 32 / bitmap.height);
            const w = Math.max(1, Math.round(bitmap.width * scale));
            const h = Math.max(1, Math.round(bitmap.height * scale));
            const canvas = new OffscreenCanvas(32, 32);
            const ctx = canvas.getContext("2d");
            if (!ctx) continue;
            ctx.drawImage(bitmap, (32 - w) / 2, (32 - h) / 2, w, h);
            const pngBlob = await canvas.convertToBlob({ type: "image/png" });
            const buf = new Uint8Array(await pngBlob.arrayBuffer());
            let binary = "";
            for (const b of buf) binary += String.fromCharCode(b);
            const encoded = "data:image/png;base64," + btoa(binary);
            if (encoded.length <= 12288) return encoded;
          } finally {
            bitmap.close();
          }
        } catch {}
      }
      return null;
    } catch {
      return null;
    }
  })()`;
}

export async function maybeEmitTabFavicon(tabId: string, page: PageLike): Promise<void> {
  const emit = activeEmitter;
  if (!emit || page.isClosed()) return;
  const origin = safeHttpOrigin(page.url());
  if (!origin) return;
  if (sentOriginByTab.get(tabId) === origin) return;

  try {
    const res = await page.evaluateExpression(buildCaptureExpression(origin), CAPTURE_TIMEOUT_MS);
    if (
      res.ok &&
      typeof res.value === "string" &&
      res.value.startsWith("data:image/png;base64,") &&
      res.value.length <= MAX_HELPER_FAVICON_DATA_URL_LEN
    ) {
      if (sentOriginByTab.size >= 256) sentOriginByTab.clear();
      sentOriginByTab.set(tabId, origin);
      emit({ t: "tabFavicon", tabId, origin, dataUrl: res.value });
    }
  } catch {
    // Best-effort only; never disrupt tab operations.
  }
}
