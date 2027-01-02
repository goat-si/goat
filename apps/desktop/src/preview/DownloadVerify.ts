import { createHash } from "node:crypto";
import { constants as fsConstants } from "node:fs";
import { open as fsOpen } from "node:fs/promises";

const DEFAULT_MAX_DOWNLOAD_VERIFY_BYTES = 100 * 1024 * 1024;

export type DownloadFileVerification =
  | { readonly ok: true; readonly bytes: number; readonly sha256: string }
  | { readonly ok: false; readonly reason: "too_large" | "verification_failed" };

/** Case-insensitive download filename matcher: `*`/`?` patterns match as a linear-time full glob;
 * plain strings match as a substring for compatibility with `waitFor({ download: { filename } })`. */
export const matchesDownloadFilename = (filename: string, pattern: string): boolean => {
  const text = filename.toLowerCase();
  const pat = pattern.toLowerCase();
  if (!pat.includes("*") && !pat.includes("?")) return text.includes(pat);
  let ti = 0;
  let pi = 0;
  let starPi = -1;
  let starTi = 0;
  while (ti < text.length) {
    if (pi < pat.length && (pat[pi] === "?" || pat[pi] === text[ti])) {
      ti += 1;
      pi += 1;
    } else if (pi < pat.length && pat[pi] === "*") {
      starPi = pi;
      starTi = ti;
      pi += 1;
    } else if (starPi !== -1) {
      pi = starPi + 1;
      starTi += 1;
      ti = starTi;
    } else {
      return false;
    }
  }
  while (pi < pat.length && pat[pi] === "*") pi += 1;
  return pi === pat.length;
};

/** Opens a completed download file with O_NOFOLLOW, enforces the 100 MiB cap, and computes SHA-256. */
export const verifyAndHashDownloadFile = async (
  filePath: string,
  maxBytes: number = DEFAULT_MAX_DOWNLOAD_VERIFY_BYTES,
): Promise<DownloadFileVerification> => {
  if (filePath.length === 0) return { ok: false, reason: "verification_failed" };
  const flags =
    fsConstants.O_RDONLY |
    (typeof fsConstants.O_NOFOLLOW === "number" ? fsConstants.O_NOFOLLOW : 0) |
    (typeof fsConstants.O_NONBLOCK === "number" ? fsConstants.O_NONBLOCK : 0);
  let handle: Awaited<ReturnType<typeof fsOpen>> | undefined;
  try {
    handle = await fsOpen(filePath, flags);
    const stat = await handle.stat();
    if (!stat.isFile()) return { ok: false, reason: "verification_failed" };
    if (stat.size > maxBytes) return { ok: false, reason: "too_large" };
    const hash = createHash("sha256");
    const buf = Buffer.allocUnsafe(64 * 1024);
    let seen = 0;
    while (true) {
      const { bytesRead } = await handle.read(buf, 0, buf.length, null);
      if (bytesRead === 0) break;
      seen += bytesRead;
      if (seen > maxBytes) return { ok: false, reason: "too_large" };
      hash.update(buf.subarray(0, bytesRead));
    }
    return { ok: true, bytes: seen, sha256: hash.digest("hex") };
  } catch {
    return { ok: false, reason: "verification_failed" };
  } finally {
    await handle?.close().catch(() => undefined);
  }
};

export const buildFinalizedDownloadRecord = (
  current: import("./previewContracts.ts").DesktopPreviewDownloadRecord,
  terminalState: "completed" | "cancelled" | "interrupted",
  item: { getReceivedBytes(): number; getTotalBytes(): number; getSavePath(): string } | undefined,
  completedAt: number,
  refusedReason?: import("./previewContracts.ts").DesktopPreviewDownloadRecord["refusedReason"],
): import("./previewContracts.ts").DesktopPreviewDownloadRecord => {
  const reason = refusedReason ?? current.refusedReason;
  return {
    ...current,
    receivedBytes: item ? item.getReceivedBytes() : current.receivedBytes,
    totalBytes: item ? item.getTotalBytes() : current.totalBytes,
    savePath: terminalState === "completed" && reason === undefined ? (item ? item.getSavePath() : "") || current.savePath : "",
    state: terminalState,
    ...(reason !== undefined ? { refusedReason: reason } : {}),
    completedAt,
  };
};
