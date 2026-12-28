import { PreviewError } from "./previewFailure";

function responseContentSize(response: Response): number | undefined {
  const range = response.headers.get("content-range");
  const rangeMatch = range ? /\/(\d+)$/.exec(range.trim()) : null;
  if (rangeMatch?.[1]) {
    const parsed = Number(rangeMatch[1]);
    if (Number.isSafeInteger(parsed) && parsed >= 0) return parsed;
  }
  const length = response.headers.get("content-length");
  if (length && /^\d+$/.test(length.trim())) {
    const parsed = Number(length.trim());
    if (Number.isSafeInteger(parsed) && parsed >= 0) return parsed;
  }
  return undefined;
}

/** The next part, or a rejection when nothing arrives for `stallMs`. */
async function beforeStall<T>(part: Promise<T>, stallMs: number | undefined): Promise<T> {
  if (stallMs === undefined) return part;
  let timer: ReturnType<typeof setTimeout> | undefined;
  const stalled = new Promise<never>((_, reject) => {
    timer = setTimeout(() => reject(new PreviewError({ code: "document-unavailable" })), stallMs);
  });
  return Promise.race([part, stalled]).finally(() => clearTimeout(timer));
}

export async function readBoundedDocument(
  src: string,
  signal: AbortSignal,
  limit: number,
  options: { readonly cache?: RequestCache; readonly sizeBytes?: number | undefined; readonly stallMs?: number } = {},
): Promise<ArrayBuffer> {
  if (options.sizeBytes !== undefined && options.sizeBytes > limit)
    throw new PreviewError({ code: "document-too-large", sizeBytes: options.sizeBytes });
  const answer = fetch(src, { signal, cache: options.cache ?? "default" });
  const response = await beforeStall(answer, options.stallMs).catch(() => {
    signal.throwIfAborted();
    throw new PreviewError({ code: "document-unavailable" });
  });
  const sizeBytes = responseContentSize(response) ?? options.sizeBytes;
  if (response.status === 413 || (sizeBytes ?? 0) > limit) {
    void response.body?.cancel().catch(() => undefined);
    throw new PreviewError({ code: "document-too-large", sizeBytes });
  }
  if (!response.ok || !response.body) throw new PreviewError({ code: "document-unavailable" });
  const reader = response.body.getReader();
  const chunks: Uint8Array<ArrayBuffer>[] = [];
  let size = 0;
  try {
    while (true) {
      const { done, value } = await beforeStall(reader.read(), options.stallMs);
      if (done) break;
      size += value.length;
      if (size > limit) throw new PreviewError({ code: "document-too-large" });
      chunks.push(value);
    }
  } finally {
    // Not awaited: a stream that stalls may never confirm it.
    void reader.cancel().catch(() => undefined);
  }
  return new Blob(chunks).arrayBuffer();
}
