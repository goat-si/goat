import { constants as fsConstants } from "node:fs";
import { lstat, open, realpath } from "node:fs/promises";
import { isAbsolute } from "node:path";
import type { SendUserTurnOptions } from "@muse-code/sdk";
import type { EngineInput } from "../../protocol.ts";

export type MuseTurnInputPart = NonNullable<SendUserTurnOptions<unknown>["input"]>[number];

// v1 packages/contracts/src/chatAttachment.ts:18-30 (PROVIDER_SEND_TURN_SUPPORTED_IMAGE_MIME_TYPES).
const SUPPORTED_IMAGE_MIME_TYPES = new Set([
  "image/gif",
  "image/jpeg",
  "image/png",
  "image/webp",
]);

/** Per-image byte limit (matching opencode/attachments.ts:8). */
export const MAX_IMAGE_BYTES = 20 * 1024 * 1024;
/** Per-turn total image byte limit (matching v1 chatAttachment.ts:16). */
export const MAX_TOTAL_IMAGE_BYTES = 80 * 1024 * 1024;

export class ImageReadError extends Error {
  readonly reason: string;
  readonly code: "too_large" | "unreadable";
  constructor(reason: string, code: "too_large" | "unreadable" = "unreadable") {
    super(reason);
    this.reason = reason;
    this.code = code;
  }
}

export interface FileIdentity {
  readonly dev: bigint;
  readonly ino: bigint;
  readonly birthtimeNs?: bigint;
}

/**
 * Compares two `bigint` file identities across `lstat` and `fstat`.
 * Always requires a non-zero matching `ino` and matching `birthtimeNs` when both are non-zero.
 * `allowZeroDev` may only be set when one side comes from Windows `lstat()` (where libuv reports
 * `dev === 0n` while `fstat()` reports the NTFS volume serial number); POSIX and handle-to-handle
 * comparisons always require strict `dev` equality.
 */
export function sameFileIdentity(
  a: FileIdentity,
  b: FileIdentity,
  options?: { readonly allowZeroDev?: boolean },
): boolean {
  if (a.ino === 0n || b.ino === 0n || a.ino !== b.ino) {
    return false;
  }
  if (
    a.birthtimeNs !== undefined &&
    b.birthtimeNs !== undefined &&
    a.birthtimeNs !== 0n &&
    b.birthtimeNs !== 0n &&
    a.birthtimeNs !== b.birthtimeNs
  ) {
    return false;
  }
  const allowZeroDev = options?.allowZeroDev === true;
  if (allowZeroDev && (a.dev === 0n || b.dev === 0n)) {
    return true;
  }
  return a.dev === b.dev;
}

export async function readRegularImageFile(
  path: string,
  maxBytes: number,
  options?: {
    readonly noFollowFlag?: number | undefined;
    readonly onBeforeOpenForTest?: () => Promise<void>;
    readonly platform?: NodeJS.Platform;
  },
): Promise<Uint8Array> {
  if (maxBytes <= 0) {
    throw new ImageReadError("Muse image attachment is too large", "too_large");
  }
  const platform = options?.platform ?? process.platform;
  const allowZeroLstatDev = platform === "win32";
  const noFollowFlag =
    options !== undefined && "noFollowFlag" in options ? options.noFollowFlag : fsConstants.O_NOFOLLOW;
  let pre:
    | { readonly dev: bigint; readonly ino: bigint; readonly birthtimeNs: bigint; readonly realPath: string }
    | undefined;
  if (noFollowFlag === undefined) {
    // Windows omits O_NOFOLLOW (best-effort non-atomic guard in pure Node.js): capture pre-open
    // lstat identity + canonical realpath, then verify strict handle-to-handle (dev, ino, birthtimeNs)
    // and lstat/realpath consistency after open so a symlink/hardlink swap fails closed while
    // tolerating libuv's Windows lstat dev=0n.
    const preStat = await lstat(path, { bigint: true });
    if (preStat.isSymbolicLink() || !preStat.isFile() || preStat.ino === 0n) {
      throw new ImageReadError("Cannot read Muse image", "unreadable");
    }
    const preRealPath = await realpath(path);
    const preRealLstat = await lstat(preRealPath, { bigint: true });
    if (
      preRealLstat.isSymbolicLink() ||
      !preRealLstat.isFile() ||
      !sameFileIdentity(preStat, preRealLstat, { allowZeroDev: allowZeroLstatDev })
    ) {
      throw new ImageReadError("Cannot read Muse image", "unreadable");
    }
    pre = {
      dev: preStat.dev,
      ino: preStat.ino,
      birthtimeNs: preStat.birthtimeNs,
      realPath: preRealPath,
    };
  }
  if (options?.onBeforeOpenForTest) {
    await options.onBeforeOpenForTest();
  }
  const flags =
    fsConstants.O_RDONLY |
    (noFollowFlag ?? 0) |
    (fsConstants.O_NONBLOCK ?? 0);
  const handle = await open(path, flags);
  try {
    const stat = await handle.stat({ bigint: true });
    if (!stat.isFile() || stat.size <= 0n) {
      throw new ImageReadError("Cannot read Muse image", "unreadable");
    }
    if (pre !== undefined) {
      const post = await lstat(path, { bigint: true });
      if (post.isSymbolicLink() || !post.isFile()) {
        throw new ImageReadError("Cannot read Muse image", "unreadable");
      }
      const postRealPath = await realpath(path);
      const resolvedLstat = await lstat(postRealPath, { bigint: true });
      const verifyHandle = await open(postRealPath, flags);
      let verifyStat: Awaited<ReturnType<typeof verifyHandle.stat>>;
      try {
        verifyStat = await verifyHandle.stat({ bigint: true });
      } finally {
        await verifyHandle.close();
      }
      if (
        resolvedLstat.isSymbolicLink() ||
        !resolvedLstat.isFile() ||
        !verifyStat.isFile() ||
        postRealPath !== pre.realPath ||
        post.dev !== pre.dev ||
        resolvedLstat.dev !== pre.dev ||
        !sameFileIdentity(pre, stat, { allowZeroDev: allowZeroLstatDev }) ||
        !sameFileIdentity(pre, post, { allowZeroDev: allowZeroLstatDev }) ||
        !sameFileIdentity(pre, resolvedLstat, { allowZeroDev: allowZeroLstatDev }) ||
        // Strict handle-to-handle comparison: both fstats populate real volume dev even on Windows NTFS.
        !sameFileIdentity(stat, verifyStat, { allowZeroDev: false }) ||
        (allowZeroLstatDev && (stat.dev === 0n || verifyStat.dev === 0n))
      ) {
        throw new ImageReadError("Cannot read Muse image", "unreadable");
      }
    }
    if (stat.size > BigInt(maxBytes)) {
      throw new ImageReadError("Muse image attachment is too large", "too_large");
    }
    const sizeNum = Number(stat.size);
    const chunks: Buffer[] = [];
    let total = 0;
    const buf = Buffer.allocUnsafe(Math.min(sizeNum, 64 * 1024));
    while (true) {
      const { bytesRead } = await handle.read(buf, 0, buf.length, null);
      if (bytesRead === 0) break;
      total += bytesRead;
      if (total > maxBytes) {
        throw new ImageReadError("Muse image attachment is too large", "too_large");
      }
      chunks.push(Buffer.from(buf.subarray(0, bytesRead)));
    }
    if (total === 0) {
      throw new ImageReadError("Cannot read Muse image", "unreadable");
    }
    return Buffer.concat(chunks, total);
  } finally {
    await handle.close();
  }
}

export type MuseInputPartsResult =
  | { readonly ok: true; readonly parts: MuseTurnInputPart[] }
  | { readonly ok: false; readonly reason: string };

/** Synchronous fast path when no attachments are present (avoids an extra microtask before `turn/start`). */
export function buildMuseTextParts(
  inputs: readonly EngineInput[],
  preamble?: string,
): MuseInputPartsResult {
  const parts: MuseTurnInputPart[] = [];
  if (preamble) parts.push({ type: "text", text: preamble });
  for (const input of inputs) {
    if (input.text.length > 0) parts.push({ type: "text", text: input.text });
  }
  const userPartCount = preamble ? parts.length - 1 : parts.length;
  if (userPartCount === 0) {
    return { ok: false, reason: "Muse needs text or an image" };
  }
  return { ok: true, parts };
}

/**
 * Port of GOAT v1 `packages/provider-muse/src/server/adapter.ts:1845-1871` (`prompt`):
 * encodes supported image attachments as `@muse-code/sdk` `TurnInputPart` image items alongside
 * text parts, enforcing per-image and per-turn byte caps and refusing symlinks/non-regular files,
 * unsupported non-image attachments, and missing/unreadable images cleanly.
 */
export async function buildMuseInputParts(
  inputs: readonly EngineInput[],
  options: {
    readonly preamble?: string;
    readonly maxImageBytes?: number;
    readonly maxTotalImageBytes?: number;
    readonly readBytes?: (path: string, maxBytes: number) => Promise<Uint8Array>;
  } = {},
): Promise<MuseInputPartsResult> {
  const parts: MuseTurnInputPart[] = [];
  if (options.preamble) parts.push({ type: "text", text: options.preamble });
  const maxImageBytes = options.maxImageBytes ?? MAX_IMAGE_BYTES;
  const maxTotalImageBytes = options.maxTotalImageBytes ?? MAX_TOTAL_IMAGE_BYTES;
  const readBytes = options.readBytes ?? readRegularImageFile;
  let declaredTotalBytes = 0;
  let totalImageBytes = 0;

  for (const input of inputs) {
    let text = input.text;
    const imageParts: MuseTurnInputPart[] = [];
    for (const attachment of input.attachments) {
      if (attachment.type !== "image") {
        return { ok: false, reason: "Muse only supports image attachments" };
      }
      const mediaType = attachment.mimeType.trim().toLowerCase();
      if (!SUPPORTED_IMAGE_MIME_TYPES.has(mediaType)) {
        return { ok: false, reason: "Muse only supports PNG, JPEG, GIF, and WebP images" };
      }
      if (typeof attachment.sizeBytes === "number" && attachment.sizeBytes > maxImageBytes) {
        return { ok: false, reason: "Muse image attachment is too large" };
      }
      if (typeof attachment.sizeBytes === "number" && attachment.sizeBytes > 0) {
        declaredTotalBytes += attachment.sizeBytes;
        if (
          declaredTotalBytes > maxTotalImageBytes ||
          totalImageBytes + attachment.sizeBytes > maxTotalImageBytes
        ) {
          return { ok: false, reason: "Muse image attachments exceed the total size limit" };
        }
      }
      const path =
        typeof attachment.path === "string" && isAbsolute(attachment.path) ? attachment.path : null;
      if (!path) {
        return { ok: false, reason: "Muse image attachment is missing" };
      }
      const remainingBytes = maxTotalImageBytes - totalImageBytes;
      const readCap = Math.min(maxImageBytes, remainingBytes);
      let bytes: Uint8Array;
      try {
        bytes = await readBytes(path, readCap);
      } catch (error) {
        if (error instanceof ImageReadError) {
          return {
            ok: false,
            reason:
              error.reason === "Muse image attachment is too large" && readCap < maxImageBytes
                ? "Muse image attachments exceed the total size limit"
                : error.reason,
          };
        }
        return { ok: false, reason: "Cannot read Muse image" };
      }
      if (bytes.byteLength === 0) {
        return { ok: false, reason: "Cannot read Muse image" };
      }
      if (bytes.byteLength > maxImageBytes) {
        return { ok: false, reason: "Muse image attachment is too large" };
      }
      if (totalImageBytes + bytes.byteLength > maxTotalImageBytes) {
        return { ok: false, reason: "Muse image attachments exceed the total size limit" };
      }
      totalImageBytes += bytes.byteLength;
      const context = `[Attached image "${attachment.name}" is saved at: ${path}]`;
      text = text ? `${text}\n\n${context}` : context;
      imageParts.push({
        type: "image",
        base64Data: Buffer.from(bytes).toString("base64"),
        mediaType,
      });
    }
    if (text.length > 0) parts.push({ type: "text", text });
    parts.push(...imageParts);
  }

  const userPartCount = options.preamble ? parts.length - 1 : parts.length;
  if (userPartCount === 0) {
    return { ok: false, reason: "Muse needs text or an image" };
  }
  return { ok: true, parts };
}
