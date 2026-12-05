/**
 * SSRF-hardened Slack file download: Slack file hosts only, manual redirects re-checked hop by hop,
 * the bot token never sent across origins, and a byte cap enforced before and while reading.
 */
import { DEFAULT_MAX_ATTACHMENT_BYTES, isAllowedSlackDownloadUrl } from "./attachments.ts";
import { SlackHttp429Error, SlackSidecarShutdownError } from "./rateLimiter.ts";
import { redactSlackError, redactSlackTokens, type SlackHttpHeadersLike, type SlackHttpResponse } from "./types.ts";
import type { SlackWebApiContext } from "./webApi.ts";

const MAX_DOWNLOAD_REDIRECTS = 3;
/** Rate-limit lane for file hops (files are not a Web API method; tier 4 keeps them flowing). */
export const SLACK_FILE_DOWNLOAD_TASK = "files.download";

function combineSignals(
  first: AbortSignal | undefined,
  second: AbortSignal | undefined,
): AbortSignal | undefined {
  if (first === undefined) return second;
  if (second === undefined) return first;
  return AbortSignal.any([first, second]);
}

// ---------------------------------------------------------------------------------------------
// File download (SSRF-hardened)
// ---------------------------------------------------------------------------------------------

export interface SlackDownloadFileParams {
  /** `url_private_download` (preferred) or `url_private`. */
  readonly url: string;
  readonly maxBytes?: number;
}

export interface SlackDownloadedFile {
  readonly bytes: Uint8Array;
  readonly contentType: string;
  readonly sizeBytes: number;
}

export class SlackDownloadError extends Error {
  readonly code = "SLACK_DOWNLOAD_ERROR";
  readonly reason:
    | "disallowed_url"
    | "disallowed_redirect"
    | "too_many_redirects"
    | "size_exceeded"
    | "http_error"
    | "login_page"
    | "network_error";

  constructor(reason: SlackDownloadError["reason"], message: string) {
    super(redactSlackTokens(message));
    this.name = "SlackDownloadError";
    this.reason = reason;
  }
}

function describeUrlForError(rawUrl: string): string {
  try {
    const parsed = new URL(rawUrl);
    return `${parsed.protocol}//${parsed.host}`;
  } catch {
    return "an unparsable URL";
  }
}

async function readCappedBody(
  response: SlackHttpResponse,
  maxBytes: number,
): Promise<Uint8Array> {
  const body = response.body;
  if (body !== undefined && body !== null) {
    const reader = body.getReader();
    const parts: Uint8Array[] = [];
    let total = 0;
    for (;;) {
      const { done, value } = await reader.read();
      if (done) break;
      total += value.byteLength;
      if (total > maxBytes) {
        await reader.cancel().catch(() => undefined);
        throw new SlackDownloadError("size_exceeded", `file is larger than ${maxBytes} bytes`);
      }
      parts.push(value);
    }
    const out = new Uint8Array(total);
    let offset = 0;
    for (const part of parts) {
      out.set(part, offset);
      offset += part.byteLength;
    }
    return out;
  }
  if (response.arrayBuffer === undefined) {
    throw new SlackDownloadError("http_error", "file response has no body");
  }
  const buffer = new Uint8Array(await response.arrayBuffer());
  if (buffer.byteLength > maxBytes) {
    throw new SlackDownloadError("size_exceeded", `file is larger than ${maxBytes} bytes`);
  }
  return buffer;
}

function declaredLength(headers: SlackHttpHeadersLike): number | undefined {
  const raw = headers.get("content-length");
  if (raw === null || !/^\d+$/.test(raw.trim())) return undefined;
  return Number(raw.trim());
}

/**
 * Downloads a Slack file with the bot token. The URL and every redirect target must be
 * `https://` on a Slack file host (`files.slack.com`, `*.slack.com`, `*.slack-files.com`);
 * redirects are followed by hand (`redirect: "manual"`, at most 3) and the token is sent only
 * to the original origin, never across origins. Bodies over `maxBytes` (default 25 MiB) are
 * refused (declared length first, then while reading), and an HTML answer (Slack's login page
 * when the token lacks `files:read`) is refused.
 */
export async function callSlackDownloadFile(
  ctx: SlackWebApiContext,
  params: SlackDownloadFileParams,
): Promise<SlackDownloadedFile> {
  const maxBytes =
    params.maxBytes !== undefined && Number.isSafeInteger(params.maxBytes) && params.maxBytes > 0
      ? Math.min(params.maxBytes, DEFAULT_MAX_ATTACHMENT_BYTES)
      : DEFAULT_MAX_ATTACHMENT_BYTES;
  if (!isAllowedSlackDownloadUrl(params.url)) {
    throw new SlackDownloadError(
      "disallowed_url",
      `refusing to download from ${describeUrlForError(params.url)}`,
    );
  }
  const tokenOrigin = new URL(params.url).origin;
  let currentUrl = params.url;
  for (let hop = 0; hop <= MAX_DOWNLOAD_REDIRECTS; hop += 1) {
    const sendToken = new URL(currentUrl).origin === tokenOrigin;
    const hopUrl = currentUrl;
    // Every hop is its own scheduled attempt: the scheduler re-checks the lease (a lost lease
    // never sends the token again), cancels it on shutdown, and retries a 429 after Retry-After.
    const fetchHop = async (queueSignal: AbortSignal | undefined): Promise<SlackHttpResponse> => {
      const signal = combineSignals(ctx.signal, queueSignal);
      let answer: SlackHttpResponse;
      try {
        answer = await ctx.fetchImpl(hopUrl, {
          method: "GET",
          headers: sendToken ? { Authorization: `Bearer ${ctx.botToken}` } : {},
          redirect: "manual",
          ...(signal !== undefined ? { signal } : {}),
        });
      } catch (error: unknown) {
        if (ctx.isShutdown?.() === true) {
          throw new SlackSidecarShutdownError(ctx.shutdownReason?.() ?? "shutdown");
        }
        throw new SlackDownloadError("network_error", redactSlackError(error));
      }
      if (answer.status === 429) {
        throw new SlackHttp429Error({
          message: "file download rate limited (HTTP 429)",
          retryAfterHeader: answer.headers.get("retry-after"),
        });
      }
      return answer;
    };
    const response =
      ctx.schedule !== undefined
        ? await ctx.schedule({ method: SLACK_FILE_DOWNLOAD_TASK }, fetchHop)
        : await fetchHop(undefined);
    if (response.status >= 300 && response.status < 400) {
      const location = response.headers.get("location");
      let target: string | undefined;
      try {
        target = location !== null ? new URL(location, currentUrl).toString() : undefined;
      } catch {
        target = undefined;
      }
      if (target === undefined || !isAllowedSlackDownloadUrl(target)) {
        throw new SlackDownloadError(
          "disallowed_redirect",
          `refusing a file redirect to ${target !== undefined ? describeUrlForError(target) : "no location"}`,
        );
      }
      currentUrl = target;
      continue;
    }
    if (!response.ok) {
      throw new SlackDownloadError("http_error", `file download failed with HTTP ${response.status}`);
    }
    const contentType = (response.headers.get("content-type") ?? "application/octet-stream")
      .split(";")[0]
      ?.trim()
      .toLowerCase() ?? "application/octet-stream";
    if (contentType === "text/html") {
      throw new SlackDownloadError(
        "login_page",
        "Slack answered with an HTML page instead of the file (missing files:read?)",
      );
    }
    const declared = declaredLength(response.headers);
    if (declared !== undefined && declared > maxBytes) {
      throw new SlackDownloadError("size_exceeded", `file is larger than ${maxBytes} bytes`);
    }
    const bytes = await readCappedBody(response, maxBytes);
    return { bytes, contentType, sizeBytes: bytes.byteLength };
  }
  throw new SlackDownloadError(
    "too_many_redirects",
    `file download redirected more than ${MAX_DOWNLOAD_REDIRECTS} times`,
  );
}
