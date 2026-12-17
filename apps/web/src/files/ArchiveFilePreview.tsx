import JSZip from "jszip";
import { Suspense, use, useRef, useState } from "react";
import {
  assertNoArchivePathCollisions,
  buildSafeArchiveTree,
  checkZipDirectory,
  decodeZipEntryBytes,
  flattenSafeArchiveTree,
  isZipRatioBomb,
  SAFE_ARCHIVE_ENTRY_MAX_BYTES,
  SAFE_ARCHIVE_MAX_BYTES,
  SAFE_ARCHIVE_MAX_ENTRIES,
  SAFE_ARCHIVE_RATIO_FLOOR,
  validateArchiveEntryPath,
  type SafeArchiveEntry,
  type SafeArchiveTreeNode,
} from "@goat2/client/zip-directory";
import { RenderErrorBoundary } from "../components/RenderErrorBoundary.tsx";
import { FileSurfaceFailure, FileSurfaceLoading } from "../components/files/fileSurfaceChrome.tsx";
import {
  ArchiveIcon,
  ChevronDownIcon,
  ChevronRightIcon,
  FileIcon,
  FolderIcon,
  LockIcon,
  SearchIcon,
} from "../components/solar";
import { useWebT, webT } from "../i18n/index.ts";
import { formatAttachmentSize } from "../lib/attachmentUpload.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";

const ENTRY_TEXT_PREVIEW_MAX_BYTES = 1024 * 1024;
const ARCHIVE_CACHE_MAX_ENTRIES = 3;
const ARCHIVE_CACHE_MAX_TOTAL_BYTES = 64 * 1024 * 1024;

interface LoadedZipArchive {
  readonly zip: JSZip;
  readonly entries: ReadonlyArray<SafeArchiveEntry>;
  readonly tree: ReadonlyArray<SafeArchiveTreeNode>;
  readonly fileCount: number;
  readonly totalUncompressedBytes: number;
  readonly compressedBytes: number;
}

type ArchiveLoadOutcome =
  | { readonly ok: true; readonly archive: LoadedZipArchive }
  | { readonly ok: false; readonly message: string; readonly retryable: boolean };

interface ArchiveCacheSlot {
  readonly key: string;
  readonly controller: AbortController;
  promise: Promise<ArchiveLoadOutcome>;
  byteEstimate: number;
  settledOk: boolean;
}

const archiveCache = new Map<string, ArchiveCacheSlot>();

function totalCachedBytes(): number {
  let sum = 0;
  for (const slot of archiveCache.values()) {
    sum += slot.byteEstimate;
  }
  return sum;
}

function evictArchiveSlot(key: string): void {
  const slot = archiveCache.get(key);
  if (!slot) return;
  archiveCache.delete(key);
  slot.controller.abort();
}

function trimArchiveCache(keepKey: string): void {
  for (const key of archiveCache.keys()) {
    if (key === keepKey) continue;
    if (archiveCache.size <= ARCHIVE_CACHE_MAX_ENTRIES && totalCachedBytes() <= ARCHIVE_CACHE_MAX_TOTAL_BYTES) {
      break;
    }
    evictArchiveSlot(key);
  }
}

function decodeJsZipName(name: string[] | Uint8Array): string {
  const raw = Array.isArray(name)
    ? Uint8Array.from(name, (ch) => ch.charCodeAt(0) & 0xff)
    : name;
  return decodeZipEntryBytes(raw);
}

async function readBoundedResponseBytes(
  src: string,
  signal: AbortSignal,
): Promise<ArrayBuffer> {
  const response = await fetch(src, { signal });
  if (!response.ok) {
    throw new Error(webT("files.preview.fileLoadFailed"));
  }
  const declaredLen = Number(response.headers.get("content-length"));
  if (Number.isFinite(declaredLen) && declaredLen > SAFE_ARCHIVE_MAX_BYTES) {
    throw new Error(webT("files.archive.tooLarge"));
  }
  const body = response.body;
  if (!body) {
    const buf = await response.arrayBuffer();
    if (buf.byteLength > SAFE_ARCHIVE_MAX_BYTES) {
      throw new Error(webT("files.archive.tooLarge"));
    }
    return buf;
  }
  const reader = body.getReader();
  const chunks: Uint8Array[] = [];
  let total = 0;
  try {
    while (true) {
      const { value, done } = await reader.read();
      if (done) break;
      if (!value) continue;
      total += value.byteLength;
      if (total > SAFE_ARCHIVE_MAX_BYTES) {
        throw new Error(webT("files.archive.tooLarge"));
      }
      chunks.push(value);
    }
  } finally {
    void reader.cancel().catch(() => {});
  }
  const out = new Uint8Array(total);
  let offset = 0;
  for (const chunk of chunks) {
    out.set(chunk, offset);
    offset += chunk.byteLength;
  }
  return out.buffer;
}

/**
 * Inspects a ZIP archive strictly read-only in memory without extracting to disk or eagerly
 * decompressing entries. Enforces EOCD/ZIP64 central-directory validation, Info-ZIP `0x7075`
 * Unicode path checks, zip-slip / symlink / collision guards, and compression-ratio limits.
 */
export async function inspectZipArrayBuffer(bytes: ArrayBuffer): Promise<LoadedZipArchive> {
  if (bytes.byteLength > SAFE_ARCHIVE_MAX_BYTES) {
    throw new Error(webT("files.archive.tooLarge"));
  }
  const checkedDir = checkZipDirectory(bytes, SAFE_ARCHIVE_MAX_ENTRIES);
  const zip = await JSZip.loadAsync(bytes, { decodeFileName: decodeJsZipName });
  const jsEntries = Object.values(zip.files);
  if (jsEntries.length > SAFE_ARCHIVE_MAX_ENTRIES) {
    throw new Error(webT("files.archive.tooManyEntries"));
  }

  const byNormalized = new Map<string, (typeof checkedDir)[number]>();
  for (const item of checkedDir) {
    byNormalized.set(item.normalizedPath.toLowerCase(), item);
    const rawCheck = validateArchiveEntryPath(item.rawName);
    if (rawCheck.ok && !byNormalized.has(rawCheck.normalized.toLowerCase())) {
      byNormalized.set(rawCheck.normalized.toLowerCase(), item);
    }
  }
  const entries: SafeArchiveEntry[] = [];
  const postLoadPaths: Array<{ readonly normalized: string; readonly isDirectory: boolean }> = [];
  let totalUncompressedBytes = 0;

  for (const jsEntry of jsEntries) {
    const check = validateArchiveEntryPath(jsEntry.name);
    if (!check.ok) {
      throw new Error(check.reason);
    }
    postLoadPaths.push({ normalized: check.normalized, isDirectory: jsEntry.dir });
    const meta = byNormalized.get(check.normalized.toLowerCase());
    const sizeBytes = meta?.uncompressedSize ?? 0;
    const compressedBytes = meta?.compressedSize ?? 0;
    const parts = check.normalized.split("/");
    const name = parts[parts.length - 1] ?? check.normalized;
    totalUncompressedBytes += sizeBytes;
    entries.push({
      path: check.normalized,
      rawName: jsEntry.name,
      name,
      isDirectory: jsEntry.dir,
      sizeBytes,
      compressedBytes,
      encrypted: meta?.encrypted ?? false,
      isNestedArchive: check.isNestedArchive,
    });
  }

  assertNoArchivePathCollisions(postLoadPaths);
  const tree = buildSafeArchiveTree(entries);
  const fileCount = entries.filter((entry) => !entry.isDirectory).length;
  return {
    zip,
    entries,
    tree,
    fileCount,
    totalUncompressedBytes,
    compressedBytes: bytes.byteLength,
  };
}

/**
 * Streams at most `ENTRY_TEXT_PREVIEW_MAX_BYTES` from a single ZIP entry via `internalStream`
 * with live decompression byte-cap & ratio bomb guards. Never calls `entry.async(...)`.
 */
export async function readZipEntryTextBounded(
  archive: LoadedZipArchive,
  entry: SafeArchiveEntry,
): Promise<{ readonly ok: true; readonly text: string; readonly truncated: boolean } | { readonly ok: false; readonly message: string }> {
  if (entry.isDirectory) {
    return { ok: false, message: webT("files.archive.selectFileHint") };
  }
  if (entry.encrypted) {
    return { ok: false, message: webT("files.archive.encryptedEntry") };
  }
  if (entry.isNestedArchive) {
    return { ok: false, message: webT("files.archive.nestedArchiveBlocked") };
  }
  if (entry.sizeBytes > SAFE_ARCHIVE_ENTRY_MAX_BYTES) {
    return { ok: false, message: webT("files.archive.entryTooLarge") };
  }
  const jsEntry = archive.zip.files[entry.rawName];
  if (!jsEntry) {
    return { ok: false, message: webT("files.preview.fileUnavailable") };
  }

  const streamEntry = jsEntry as JSZip.JSZipObject & {
    internalStream(type: "uint8array"): JSZip.JSZipStreamHelper<Uint8Array<ArrayBuffer>>;
  };

  try {
    const { bytes, truncated } = await new Promise<{
      readonly bytes: Uint8Array;
      readonly truncated: boolean;
    }>((resolve, reject) => {
      const chunks: Uint8Array[] = [];
      let total = 0;
      let stoppedEarly = false;
      const stream = streamEntry.internalStream("uint8array");
      const finalize = () => {
        const out = new Uint8Array(Math.min(total, ENTRY_TEXT_PREVIEW_MAX_BYTES));
        let offset = 0;
        for (const chunk of chunks) {
          const remaining = out.byteLength - offset;
          if (remaining <= 0) break;
          const slice = chunk.byteLength > remaining ? chunk.subarray(0, remaining) : chunk;
          out.set(slice, offset);
          offset += slice.byteLength;
        }
        resolve({ bytes: out, truncated: stoppedEarly });
      };

      stream
        .on("data", (chunk) => {
          if (stoppedEarly) return;
          total += chunk.length;
          const ratioBase = Math.max(1, entry.compressedBytes > 0 ? entry.compressedBytes : archive.compressedBytes);
          if (
            total > SAFE_ARCHIVE_ENTRY_MAX_BYTES ||
            isZipRatioBomb(ratioBase, total, SAFE_ARCHIVE_RATIO_FLOOR)
          ) {
            stream.pause();
            reject(new Error(webT("files.archive.bombBlocked")));
            return;
          }
          if (total > ENTRY_TEXT_PREVIEW_MAX_BYTES) {
            chunks.push(chunk);
            stoppedEarly = true;
            stream.pause();
            finalize();
            return;
          }
          chunks.push(chunk);
        })
        .on("error", (err: unknown) => reject(err instanceof Error ? err : new Error(String(err))))
        .on("end", () => {
          if (!stoppedEarly) finalize();
        })
        .resume();
    });

    // Reject binary payloads containing NUL bytes before decoding as UTF-8 text.
    const probeLen = Math.min(bytes.byteLength, 8192);
    for (let i = 0; i < probeLen; i += 1) {
      if (bytes[i] === 0) {
        return { ok: false, message: webT("files.archive.binaryEntry") };
      }
    }
    const text = new TextDecoder("utf-8", { fatal: false }).decode(bytes);
    return { ok: true, text, truncated };
  } catch (cause: unknown) {
    return {
      ok: false,
      message: cause instanceof Error ? cause.message : webT("files.archive.loadFailed"),
    };
  }
}

function getOrLoadArchivePromise(src: string, retryNonce: number): Promise<ArchiveLoadOutcome> {
  const key = `${src}::${retryNonce}`;
  const existing = archiveCache.get(key);
  if (existing) {
    // Refresh LRU order.
    archiveCache.delete(key);
    archiveCache.set(key, existing);
    return existing.promise;
  }

  const controller = new AbortController();
  const slot: ArchiveCacheSlot = {
    key,
    controller,
    byteEstimate: 0,
    settledOk: false,
    promise: Promise.resolve({ ok: false, message: "", retryable: true }),
  };

  const promise: Promise<ArchiveLoadOutcome> = (async () => {
    try {
      const bytes = await readBoundedResponseBytes(src, controller.signal);
      if (controller.signal.aborted) {
        evictArchiveSlot(key);
        return { ok: false, message: webT("files.archive.loadFailed"), retryable: true };
      }
      slot.byteEstimate = bytes.byteLength;
      trimArchiveCache(key);
      const archive = await inspectZipArrayBuffer(bytes);
      if (controller.signal.aborted) {
        evictArchiveSlot(key);
        return { ok: false, message: webT("files.archive.loadFailed"), retryable: true };
      }
      slot.settledOk = true;
      return { ok: true, archive };
    } catch (cause: unknown) {
      evictArchiveSlot(key);
      const message = cause instanceof Error ? cause.message : webT("files.archive.loadFailed");
      return { ok: false, message, retryable: true };
    }
  })();

  slot.promise = promise;
  archiveCache.set(key, slot);
  trimArchiveCache(key);
  return promise;
}

function ArchiveContentView(props: {
  readonly src: string;
  readonly retryNonce: number;
  readonly onRetry: () => void;
}) {
  const t = useWebT();
  const outcome = use(getOrLoadArchivePromise(props.src, props.retryNonce));
  const [query, setQuery] = useState("");
  const [collapsed, setCollapsed] = useState<ReadonlySet<string>>(() => new Set());
  const [selectedPath, setSelectedPath] = useState<string | null>(null);
  const [entryPreview, setEntryPreview] = useState<
    | { readonly status: "idle" }
    | { readonly status: "loading"; readonly path: string }
    | { readonly status: "ready"; readonly path: string; readonly text: string; readonly truncated: boolean }
    | { readonly status: "notice"; readonly path: string; readonly message: string }
  >({ status: "idle" });
  const previewRequestSeq = useRef(0);

  if (!outcome.ok) {
    return <FileSurfaceFailure message={outcome.message} onRetry={props.onRetry} />;
  }

  const { archive } = outcome;
  const rows = flattenSafeArchiveTree(archive.tree, collapsed, query);

  const toggleFolder = (path: string) => {
    setCollapsed((prev) => {
      const next = new Set(prev);
      if (next.has(path)) next.delete(path);
      else next.add(path);
      return next;
    });
  };

  const openEntry = (entry: SafeArchiveEntry) => {
    setSelectedPath(entry.path);
    const seq = previewRequestSeq.current + 1;
    previewRequestSeq.current = seq;
    setEntryPreview({ status: "loading", path: entry.path });
    void readZipEntryTextBounded(archive, entry).then((res) => {
      if (previewRequestSeq.current !== seq) return;
      if (res.ok) {
        setEntryPreview({
          status: "ready",
          path: entry.path,
          text: res.text,
          truncated: res.truncated,
        });
      } else {
        setEntryPreview({ status: "notice", path: entry.path, message: res.message });
      }
    });
  };

  return (
    <div
      data-archive-preview=""
      className="flex min-h-0 flex-1 flex-col overflow-hidden bg-background text-foreground"
    >
      <div className="flex shrink-0 items-center justify-between gap-3 border-b border-border/60 bg-background px-3 py-2 text-[length:max(12px,0.75rem)]">
        <div className="flex min-w-0 items-center gap-2 text-muted-foreground">
          <ArchiveIcon className="size-3.5 shrink-0" />
          <span className="truncate">
            {t("files.archive.summary", {
              count: archive.fileCount,
              size: formatAttachmentSize(archive.totalUncompressedBytes),
            })}
          </span>
        </div>
        <div className="relative flex w-48 max-w-[45%] items-center">
          <SearchIcon className="pointer-events-none absolute left-2 size-3.5 text-muted-foreground" />
          <input
            type="search"
            value={query}
            onChange={(event) => setQuery(event.currentTarget.value)}
            onKeyDown={(event) => {
              if (event.key === "Enter" && isImeComposingEvent(event)) {
                event.preventDefault();
              }
            }}
            placeholder={t("files.archive.filterPlaceholder")}
            aria-label={t("files.archive.filterPlaceholder")}
            className="h-7 w-full rounded-md border border-border/70 bg-muted/30 pl-7 pr-2 text-xs text-foreground placeholder:text-muted-foreground focus:border-border focus:outline-none"
          />
        </div>
      </div>

      <div className="flex min-h-0 flex-1 flex-col md:flex-row">
        <div
          role="tree"
          aria-label={t("files.archive.entriesLabel")}
          className="min-h-0 flex-1 overflow-auto border-b border-border/60 p-1.5 md:max-w-[45%] md:border-r md:border-b-0"
        >
          {rows.length === 0 ? (
            <p className="px-3 py-6 text-center text-xs text-muted-foreground">
              {archive.entries.length === 0
                ? t("files.archive.empty")
                : t("files.archive.noMatches")}
            </p>
          ) : (
            rows.map(({ node, depth }) => {
              const entry = node.entry;
              const isSelected = entry !== null && selectedPath === entry.path;
              const isCollapsed = collapsed.has(node.path);
              return (
                <button
                  key={entry ? `file:${entry.path}` : `dir:${node.path}`}
                  type="button"
                  role="treeitem"
                  aria-selected={isSelected}
                  aria-expanded={entry ? undefined : !isCollapsed}
                  onClick={() => (entry ? openEntry(entry) : toggleFolder(node.path))}
                  style={{ paddingLeft: `${8 + depth * 14}px` }}
                  className={
                    isSelected
                      ? "flex w-full items-center gap-1.5 rounded-md bg-accent/60 py-1 pr-2 text-left text-xs text-foreground"
                      : "flex w-full items-center gap-1.5 rounded-md py-1 pr-2 text-left text-xs text-foreground/90 hover:bg-muted/50"
                  }
                >
                  {entry ? (
                    <FileIcon className="size-3.5 shrink-0 text-muted-foreground" />
                  ) : isCollapsed ? (
                    <ChevronRightIcon className="size-3.5 shrink-0 text-muted-foreground" />
                  ) : (
                    <ChevronDownIcon className="size-3.5 shrink-0 text-muted-foreground" />
                  )}
                  {entry ? null : (
                    <FolderIcon className="size-3.5 shrink-0 text-muted-foreground" />
                  )}
                  <span className="min-w-0 flex-1 truncate font-mono text-[12px]">
                    {entry ? entry.name : node.label}
                  </span>
                  {entry?.encrypted ? (
                    <LockIcon className="size-3 shrink-0 text-muted-foreground" />
                  ) : null}
                  <span className="shrink-0 text-xs text-muted-foreground tabular-nums">
                    {entry ? formatAttachmentSize(entry.sizeBytes) : `${node.fileCount}`}
                  </span>
                </button>
              );
            })
          )}
        </div>

        <div className="flex min-h-0 flex-1 flex-col overflow-hidden bg-background">
          {entryPreview.status === "idle" ? (
            <div className="flex flex-1 items-center justify-center px-4 text-center text-xs text-muted-foreground">
              {t("files.archive.selectFileHint")}
            </div>
          ) : entryPreview.status === "loading" ? (
            <FileSurfaceLoading />
          ) : entryPreview.status === "notice" ? (
            <div className="flex flex-1 flex-col items-center justify-center gap-1 px-4 text-center">
              <p className="font-mono text-xs text-foreground">{entryPreview.path}</p>
              <p className="max-w-sm text-xs text-muted-foreground">{entryPreview.message}</p>
            </div>
          ) : (
            <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
              <div className="flex shrink-0 items-center justify-between gap-2 border-b border-border/60 px-3 py-1.5 text-xs text-muted-foreground">
                <span className="truncate font-mono text-foreground">{entryPreview.path}</span>
                {entryPreview.truncated ? (
                  <span className="shrink-0">{t("files.archive.entryTruncated")}</span>
                ) : null}
              </div>
              <pre
                data-archive-entry-text=""
                className="min-h-0 flex-1 overflow-auto p-3 font-mono text-xs leading-relaxed whitespace-pre-wrap break-words text-foreground"
              >
                {entryPreview.text}
              </pre>
            </div>
          )}
        </div>
      </div>
    </div>
  );
}

export default function ArchiveFilePreview(props: {
  readonly src: string;
  readonly name: string;
  readonly onRetry?: (() => void) | undefined;
}) {
  const t = useWebT();
  const [retryNonce, setRetryNonce] = useState(0);
  const activeKey = `${props.src}::${retryNonce}`;

  const handleRetry = () => {
    evictArchiveSlot(activeKey);
    setRetryNonce((value) => value + 1);
    props.onRetry?.();
  };

  return (
    <div
      ref={() => () => {
        // React 19 callback-ref cleanup: abort any in-flight archive fetch on unmount without useEffect.
        const slot = archiveCache.get(activeKey);
        if (slot && !slot.settledOk) {
          evictArchiveSlot(activeKey);
        }
      }}
      className="flex min-h-0 flex-1 flex-col overflow-hidden"
    >
      <RenderErrorBoundary
        resetKeys={[props.src, retryNonce]}
        fallback={
          <FileSurfaceFailure message={t("files.archive.loadFailed")} onRetry={handleRetry} />
        }
      >
        <Suspense fallback={<FileSurfaceLoading />}>
          <ArchiveContentView
            key={activeKey}
            src={props.src}
            retryNonce={retryNonce}
            onRetry={handleRetry}
          />
        </Suspense>
      </RenderErrorBoundary>
    </div>
  );
}
