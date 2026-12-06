// Safe same-context in-page GET fetch for @goat2/browser-helper (B-P1-3).
// Enforces URL egress policy + context CDP/SOCKS5 egress guard, caps body size and output length,
// converts HTML to clean markdown/text, and redacts dynamic secrets before returning to callers.
import { isAllowedNavigationUrl } from "./egressPolicy.ts";
import { extractInlinePdfText, isPdfContentType } from "./inlinePdf.ts";
import {
  createDynamicSecretRedactor,
  redactText,
  redactUrl,
  type ScreenTabOutcome,
} from "./observation.ts";
import type { PageLike } from "./pageAdapter.ts";

const MAX_FETCH_BODY_BYTES = 262_144;
const MAX_FETCH_TIMEOUT_MS = 15_000;
const DEFAULT_MAX_CHARS = 16_384;
const MAX_FETCH_CHARS = 131_072;

function classifyFetchError(message: string, crossOrigin: boolean): "cors" | "csp" | "dns" | "network" {
  const lower = message.toLowerCase();
  if (lower.includes("content security policy") || lower.includes("csp")) return "csp";
  if (lower.includes("err_name_not_resolved") || lower.includes("dns") || lower.includes("enotfound")) return "dns";
  if (lower.includes("cors") || (crossOrigin && lower.includes("failed to fetch"))) return "cors";
  return "network";
}

function decodeHtmlEntities(input: string): string {
  return input
    .replace(/&nbsp;/gi, " ")
    .replace(/&amp;/gi, "&")
    .replace(/&lt;/gi, "<")
    .replace(/&gt;/gi, ">")
    .replace(/&quot;/gi, "\"")
    .replace(/&#39;|&apos;/gi, "'");
}

function renderHtmlBody(html: string, format: "markdown" | "text"): string {
  let out = html
    .replace(/<(script|style|noscript|template|svg)\b[^>]*>[\s\S]*?<\/\1>/gi, " ")
    .replace(/<!--[\s\S]*?-->/g, " ");
  if (format === "markdown") {
    out = out
      .replace(/<h([1-6])\b[^>]*>([\s\S]*?)<\/h\1>/gi, (_m, level: string, inner: string) => {
        const prefix = "#".repeat(Math.max(1, Math.min(6, Number(level))));
        return `\n\n${prefix} ${inner.replace(/<[^>]+>/g, " ").replace(/\s+/g, " ").trim()}\n\n`;
      })
      .replace(/<a\b[^>]*href=["']([^"']+)["'][^>]*>([\s\S]*?)<\/a>/gi, (_m, href: string, inner: string) => {
        const label = inner.replace(/<[^>]+>/g, " ").replace(/\s+/g, " ").trim();
        return label ? `[${label}](${href})` : href;
      })
      .replace(/<li\b[^>]*>([\s\S]*?)<\/li>/gi, (_m, inner: string) => {
        const text = inner.replace(/<[^>]+>/g, " ").replace(/\s+/g, " ").trim();
        return text ? `\n- ${text}` : "";
      })
      .replace(/<(?:br|hr)\b[^>]*\/?>/gi, "\n")
      .replace(/<\/(?:p|div|section|article|tr|blockquote|pre)>/gi, "\n\n");
  } else {
    out = out
      .replace(/<(?:br|hr)\b[^>]*\/?>/gi, "\n")
      .replace(/<\/(?:p|div|section|article|li|tr|h[1-6]|blockquote|pre)>/gi, "\n");
  }
  return decodeHtmlEntities(out.replace(/<[^>]+>/g, " "))
    .replace(/[ \t]+\n/g, "\n")
    .replace(/\n{3,}/g, "\n\n")
    .replace(/[ \t]{2,}/g, " ")
    .trim();
}

export interface TabFetchContext {
  readonly page: PageLike;
  readonly allowLoopbackEgress: boolean;
  readonly remainingMs: () => number;
  readonly fitsValueBudget: (value: unknown) => boolean;
  readonly extraSecrets?: ReadonlyArray<string>;
  readonly extractPdf?: boolean;
}

export async function executeTabFetch(
  ctx: TabFetchContext,
  request: Readonly<Record<string, unknown>>,
): Promise<ScreenTabOutcome> {
  const rawUrl = request["url"];
  if (typeof rawUrl !== "string" || !isAllowedNavigationUrl(rawUrl, { allowLoopback: ctx.allowLoopbackEgress })) {
    return { kind: "refused", reason: "params_not_allowed" };
  }
  let parsedUrl: URL;
  try {
    parsedUrl = new URL(rawUrl);
  } catch {
    return { kind: "refused", reason: "params_not_allowed" };
  }
  if (parsedUrl.protocol !== "http:" && parsedUrl.protocol !== "https:") {
    return { kind: "refused", reason: "params_not_allowed" };
  }
  const rawFormat = request["format"];
  if (rawFormat !== undefined && rawFormat !== "markdown" && rawFormat !== "text") {
    return { kind: "refused", reason: "params_not_allowed" };
  }
  const format: "markdown" | "text" = rawFormat ?? "markdown";
  const rawMaxChars = request["maxChars"];
  if (
    rawMaxChars !== undefined &&
    (typeof rawMaxChars !== "number" || !Number.isSafeInteger(rawMaxChars) || rawMaxChars <= 0)
  ) {
    return { kind: "refused", reason: "params_not_allowed" };
  }
  const maxChars = Math.min(rawMaxChars ?? DEFAULT_MAX_CHARS, MAX_FETCH_CHARS);
  const leftMs = ctx.remainingMs();
  if (leftMs <= 0) return { kind: "refused", reason: "expired" };
  const timeoutMs = Math.max(100, Math.min(leftMs, MAX_FETCH_TIMEOUT_MS));

  const expr = `(async (targetUrl, maxBytes, ms) => {
    const controller = typeof AbortController === "function" ? new AbortController() : null;
    const timerId = setTimeout(() => { if (controller) controller.abort(); }, ms);
    let crossOrigin = false;
    try { crossOrigin = new URL(targetUrl, window.location.href).origin !== window.location.origin; } catch {}
    try {
      const res = await fetch(targetUrl, {
        method: "GET",
        credentials: "same-origin",
        redirect: "follow",
        ...(controller ? { signal: controller.signal } : {}),
      });
      const contentType = res.headers ? (res.headers.get("content-type") || "") : "";
      const rawContentLength = res.headers ? Number(res.headers.get("content-length") || "") : NaN;
      const isPdf = /^application\\/pdf(?:\\s*;|$)/i.test(contentType.trim());
      const decodeBytes = (bytes) => {
        if (!isPdf) return new TextDecoder("utf-8", { fatal: false }).decode(bytes);
        let out = "";
        for (let i = 0; i < bytes.byteLength; i += 8192) {
          out += String.fromCharCode(...bytes.subarray(i, Math.min(bytes.byteLength, i + 8192)));
        }
        return out;
      };
      let truncated = false;
      let rawText = "";
      let byteLength = 0;
      if (res.body && typeof res.body.getReader === "function") {
        const reader = res.body.getReader();
        const chunks = [];
        let total = 0;
        while (true) {
          const step = await reader.read();
          if (step.done) break;
          const chunk = step.value;
          if (total + chunk.byteLength > maxBytes) {
            chunks.push(chunk.subarray(0, Math.max(0, maxBytes - total)));
            truncated = true;
            try { await reader.cancel(); } catch {}
            break;
          }
          chunks.push(chunk);
          total += chunk.byteLength;
        }
        const merged = new Uint8Array(chunks.reduce((acc, c) => acc + c.byteLength, 0));
        let off = 0;
        for (const c of chunks) { merged.set(c, off); off += c.byteLength; }
        byteLength = Number.isFinite(rawContentLength) && rawContentLength > 0 ? rawContentLength : merged.byteLength;
        rawText = decodeBytes(merged);
      } else {
        const buf = new Uint8Array(await res.arrayBuffer());
        byteLength = Number.isFinite(rawContentLength) && rawContentLength > 0 ? rawContentLength : buf.byteLength;
        if (buf.byteLength > maxBytes) {
          truncated = true;
          rawText = decodeBytes(buf.subarray(0, maxBytes));
        } else {
          rawText = decodeBytes(buf);
        }
      }
      return { kind: "ok", url: res.url || targetUrl, status: res.status, ok: res.ok, contentType, body: rawText, byteLength, truncated };
    } catch (err) {
      return { kind: "err", message: String(err && err.message ? err.message : err), crossOrigin };
    } finally {
      clearTimeout(timerId);
    }
  })(${JSON.stringify(parsedUrl.toString())}, ${MAX_FETCH_BODY_BYTES}, ${timeoutMs})`;

  const evaluated = await ctx.page.evaluateExpression(expr, timeoutMs + 250);
  if (!evaluated.ok) {
    return { kind: "refused", reason: evaluated.reason };
  }
  const val = evaluated.value;
  if (!val || typeof val !== "object" || Array.isArray(val)) {
    return { kind: "refused", reason: "unavailable" };
  }
  const rec = val as Record<string, unknown>;
  const dynamicSecrets = (await ctx.page.collectDynamicSecrets?.().catch(() => undefined)) ?? undefined;
  const extraSecrets = ctx.extraSecrets ?? [];
  const mergedSnapshot =
    dynamicSecrets || extraSecrets.length > 0
      ? {
          cookies: dynamicSecrets?.cookies ?? [],
          sensitiveValues: [...(dynamicSecrets?.sensitiveValues ?? []), ...extraSecrets],
        }
      : undefined;
  const dynamicRedactor = mergedSnapshot ? createDynamicSecretRedactor(mergedSnapshot) : undefined;
  const scrubText = (s: string): string => redactText(s, dynamicRedactor);
  const scrubUrl = (s: string): string => redactUrl(s, dynamicRedactor);

  if (rec["kind"] === "err") {
    const msg = typeof rec["message"] === "string" ? rec["message"] : "";
    const detail = classifyFetchError(msg, rec["crossOrigin"] === true);
    return {
      kind: "ok",
      value: {
        url: scrubUrl(parsedUrl.toString()),
        status: 0,
        ok: false,
        contentType: "",
        format,
        text: "",
        truncated: false,
        detail,
      },
    };
  }

  const finalUrl = typeof rec["url"] === "string" && rec["url"].length > 0 ? rec["url"] : parsedUrl.toString();
  const status = typeof rec["status"] === "number" ? rec["status"] : 0;
  const ok = rec["ok"] === true;
  const contentType = typeof rec["contentType"] === "string" ? rec["contentType"] : "";
  const rawBody = typeof rec["body"] === "string" ? rec["body"] : "";
  const isHtml = contentType.toLowerCase().includes("html") || /^\s*<!doctype\s+html/i.test(rawBody) || /^\s*<html\b/i.test(rawBody);
  let rendered: string;
  let pdfExtracted: boolean | undefined;
  if (ctx.extractPdf === true && ok && (isPdfContentType(contentType) || rawBody.startsWith("%PDF-"))) {
    const extracted = extractInlinePdfText(rawBody);
    rendered = extracted ?? "";
    pdfExtracted = extracted !== null;
  } else {
    rendered = isHtml ? renderHtmlBody(rawBody, format) : rawBody;
  }
  const byteLength =
    typeof rec["byteLength"] === "number" && Number.isFinite(rec["byteLength"])
      ? rec["byteLength"]
      : pdfExtracted !== undefined
        ? Buffer.byteLength(rawBody, "latin1")
        : undefined;
  let text = scrubText(rendered);
  let truncated = rec["truncated"] === true;
  if (text.length > maxChars) {
    text = text.slice(0, maxChars);
    truncated = true;
  }
  const result = {
    url: scrubUrl(finalUrl),
    status,
    ok,
    contentType: scrubText(contentType).slice(0, 256),
    format,
    text,
    truncated,
    ...(byteLength !== undefined ? { byteLength } : {}),
    ...(pdfExtracted !== undefined ? { pdfExtracted } : {}),
  };
  return ctx.fitsValueBudget(result) ? { kind: "ok", value: result } : { kind: "refused", reason: "unavailable" };
}
