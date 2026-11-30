import type { ProviderUsageSnapshot } from "@goat2/contracts-rs";

/** Hard ceiling (1 MiB) on HTTP usage-limits response payloads across all engines. */
export const MAX_USAGE_BODY_BYTES = 1 * 1024 * 1024;

export function clampPercent(value: number): number {
  return Number.isFinite(value) ? Math.max(0, Math.min(100, value)) : 0;
}

export function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

export function unavailableUsageSnapshot(
  providerInstanceId: string,
  checkedAt: string,
): { readonly kind: "snapshot"; readonly usage: ProviderUsageSnapshot } {
  return {
    kind: "snapshot",
    usage: {
      providerInstanceId,
      checkedAt,
      windows: [],
      status: "unavailable",
    },
  };
}

/**
 * Read and parse a JSON HTTP response body while enforcing a strict byte ceiling
 * (`MAX_USAGE_BODY_BYTES = 1 MiB` by default) on both `content-length` and streamed bytes.
 */
export async function readBoundedJson(
  response: Response,
  maxBytes: number = MAX_USAGE_BODY_BYTES,
): Promise<unknown> {
  const lengthHeader = response.headers.get("content-length");
  if (lengthHeader !== null) {
    const length = Number(lengthHeader);
    if (Number.isFinite(length) && length > maxBytes) {
      await response.body?.cancel().catch(() => {});
      throw new Error("Usage response exceeded size limit.");
    }
  }

  if (response.body) {
    const reader = response.body.getReader();
    const chunks: Uint8Array[] = [];
    let totalBytes = 0;
    try {
      while (true) {
        const { done, value } = await reader.read();
        if (done) break;
        totalBytes += value.byteLength;
        if (totalBytes > maxBytes) {
          await reader.cancel().catch(() => {});
          throw new Error("Usage response exceeded size limit.");
        }
        chunks.push(value);
      }
    } finally {
      reader.releaseLock();
    }
    const text = Buffer.concat(chunks, totalBytes).toString("utf8");
    return JSON.parse(text) as unknown;
  }

  const body = await response.text();
  if (Buffer.byteLength(body) > maxBytes) {
    throw new Error("Usage response exceeded size limit.");
  }
  return JSON.parse(body) as unknown;
}
