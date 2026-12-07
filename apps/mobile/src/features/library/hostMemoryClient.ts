import { EnvironmentSupervisor } from "@goat/client-runtime/connection";
import { createEnvironmentCommand } from "@goat/client-runtime/state/runtime";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as SubscriptionRef from "effect/SubscriptionRef";

import { connectionAtomRuntime } from "../../connection/runtime";
import {
  GOAT2_PHONE_CAPABILITY_HOST_MEMORY,
  hasGoat2PhoneCapability,
} from "../../state/goat2PhoneCapabilities";

type DynamicClient = Record<string, ((payload?: unknown) => Effect.Effect<unknown, unknown>) | undefined>;

export interface HostMemoryStatusSnapshot {
  readonly enabled: boolean;
  readonly syncEnabled: boolean;
  readonly deviceId: string;
  readonly fileCount: number;
  readonly conflictCount: number;
  readonly tombstoneCount: number;
  readonly updatedAt: string;
}

export interface HostMemoryFileEntry {
  readonly path: string;
  readonly kind: string;
  readonly bytes: number;
  readonly revision: string;
  readonly updatedAt: string;
  readonly synced: boolean;
  readonly virtualMerged: boolean;
  readonly hasConflict: boolean;
  readonly provenance?: string;
  /** Human label from the host (page title, thread title, bot name); absent when only the path is known. */
  readonly title?: string;
  /** Short context under the title (e.g. "Routine · Ops bot"). */
  readonly subtitle?: string;
  /** First fact of the page, clipped. */
  readonly summary?: string;
}

export interface HostMemoryFileDocument {
  readonly path: string;
  readonly kind: string;
  readonly content: string;
  readonly revision: string;
  readonly bytes: number;
  readonly updatedAt: string;
  readonly synced: boolean;
  readonly virtualMerged: boolean;
  readonly conflicts: ReadonlyArray<string>;
}

export interface HostMemorySearchResult {
  readonly query: string;
  readonly hits: ReadonlyArray<{
    readonly path: string;
    readonly snippet: string;
  }>;
  readonly incomplete: boolean;
  readonly scannedFiles: number;
}

export interface HostMemorySnapshot {
  readonly status: HostMemoryStatusSnapshot | null;
  readonly files: ReadonlyArray<HostMemoryFileEntry>;
  readonly available: boolean;
}

function formatError(error: unknown, fallback: string): string {
  if (error instanceof Error && error.message.trim().length > 0) return error.message.trim();
  if (typeof error === "string" && error.trim().length > 0) return error.trim();
  return fallback;
}

export function isHostMemoryUnavailableError(error: unknown): boolean {
  if (typeof error === "object" && error !== null) {
    const rec = error as { readonly code?: unknown; readonly reason?: unknown };
    const code = typeof rec.code === "string" ? rec.code.toLowerCase() : "";
    const reason = typeof rec.reason === "string" ? rec.reason.toLowerCase() : "";
    if (
      code === "not_authorized" ||
      code === "permission_denied" ||
      code === "forbidden" ||
      code === "not_available" ||
      code === "unknown_frame" ||
      code === "bad_frame" ||
      reason === "not_authorized" ||
      reason === "permission_denied" ||
      reason === "forbidden"
    ) {
      return true;
    }
  }
  const text = formatError(error, "").toLowerCase();
  return (
    text.includes("not_authorized") ||
    text.includes("permission_denied") ||
    text.includes("not allowed on a phone connection") ||
    text.includes("not allowed on this phone connection") ||
    text.includes("forbidden") ||
    text.includes("not_available") ||
    text.includes("unknown_frame") ||
    text.includes("unknown request tag") ||
    text.includes("bad_frame") ||
    text.includes("not on goat 2")
  );
}

export const loadHostMemorySnapshotCommand = createEnvironmentCommand(connectionAtomRuntime, {
  label: "load host memory",
  execute: Effect.fn("MobileLibrary.loadHostMemorySnapshot")(function* (
    _input: { readonly prefix?: string; readonly includeConflicts?: boolean } = {},
  ) {
    const supervisor = yield* EnvironmentSupervisor.EnvironmentSupervisor;
    const session = yield* SubscriptionRef.get(supervisor.session);
    if (Option.isNone(session)) {
      return yield* Effect.fail(new Error("Machine is not connected."));
    }
    const client = session.value.client as unknown as DynamicClient;
    const capsMethod = client["goat2.phoneCapabilities"];
    if (typeof capsMethod === "function") {
      const capabilities = yield* capsMethod(undefined).pipe(
        Effect.map((value) =>
          Array.isArray(value) ? value.filter((item): item is string => typeof item === "string") : [],
        ),
        Effect.catch(() => Effect.succeed<ReadonlyArray<string>>([])),
      );
      if (!hasGoat2PhoneCapability(capabilities, GOAT2_PHONE_CAPABILITY_HOST_MEMORY)) {
        return { status: null, files: [], available: false } satisfies HostMemorySnapshot;
      }
    }
    const statusMethod = client["goat2.memoryStatus"];
    const listMethod = client["goat2.memoryListFiles"];
    if (typeof listMethod !== "function") {
      return { status: null, files: [], available: false } satisfies HostMemorySnapshot;
    }

    const status =
      typeof statusMethod === "function"
        ? yield* statusMethod({ timeoutMs: 3_000 }).pipe(
            Effect.map((value) => (value ?? null) as HostMemoryStatusSnapshot | null),
            Effect.catch(() => Effect.succeed<HostMemoryStatusSnapshot | null>(null)),
          )
        : null;

    const filesResult = yield* listMethod({ includeConflicts: true }).pipe(
      Effect.map((value) => ({
        ok: true as const,
        files: Array.isArray(value) ? (value as ReadonlyArray<HostMemoryFileEntry>) : [],
      })),
      Effect.catch((error) =>
        isHostMemoryUnavailableError(error)
          ? Effect.succeed({ ok: false as const, unavailable: true as const })
          : Effect.fail(new Error(formatError(error, "Could not load host memory."))),
      ),
    );

    if (!filesResult.ok) {
      return { status: null, files: [], available: false } satisfies HostMemorySnapshot;
    }

    return {
      status,
      files: filesResult.files,
      available: true,
    } satisfies HostMemorySnapshot;
  }),
});

export const readHostMemoryFileCommand = createEnvironmentCommand(connectionAtomRuntime, {
  label: "read host memory file",
  execute: Effect.fn("MobileLibrary.readHostMemoryFile")(function* (input: {
    readonly path: string;
  }) {
    const supervisor = yield* EnvironmentSupervisor.EnvironmentSupervisor;
    const session = yield* SubscriptionRef.get(supervisor.session);
    if (Option.isNone(session)) {
      return yield* Effect.fail(new Error("Machine is not connected."));
    }
    const client = session.value.client as unknown as DynamicClient;
    const readMethod = client["goat2.memoryReadFile"];
    if (typeof readMethod !== "function") {
      return yield* Effect.fail(new Error("Reading host memory files is unavailable on this connection."));
    }
    const doc = yield* readMethod({ path: input.path }).pipe(
      Effect.map((value) => (value ?? null) as HostMemoryFileDocument | null),
      Effect.mapError((error) => new Error(formatError(error, "Could not read memory file."))),
    );
    if (!doc) {
      return yield* Effect.fail(new Error("Memory file was not found."));
    }
    return doc;
  }),
});

export const searchHostMemoryCommand = createEnvironmentCommand(connectionAtomRuntime, {
  label: "search host memory",
  execute: Effect.fn("MobileLibrary.searchHostMemory")(function* (input: {
    readonly query: string;
    readonly limit?: number;
  }) {
    const supervisor = yield* EnvironmentSupervisor.EnvironmentSupervisor;
    const session = yield* SubscriptionRef.get(supervisor.session);
    if (Option.isNone(session)) {
      return null as HostMemorySearchResult | null;
    }
    const client = session.value.client as unknown as DynamicClient;
    const searchMethod = client["goat2.memorySearch"];
    if (typeof searchMethod !== "function") {
      return null as HostMemorySearchResult | null;
    }
    return yield* searchMethod({ query: input.query, limit: input.limit ?? 20 }).pipe(
      Effect.map((value) => (value ?? null) as HostMemorySearchResult | null),
      Effect.catch(() => Effect.succeed<HostMemorySearchResult | null>(null)),
    );
  }),
});

export interface HostMemoryFolderRow {
  readonly kind: "folder";
  readonly name: string;
  readonly fileCount: number;
  readonly hasConflict: boolean;
}

export interface HostMemoryFileRow {
  readonly kind: "file";
  readonly entry: HostMemoryFileEntry;
  /** The host title when there is one, else the file name. */
  readonly displayName: string;
  /** The file name (and subtitle) under a titled row; null when the row already shows the file name. */
  readonly secondaryLabel: string | null;
}

export type HostMemoryRow = HostMemoryFolderRow | HostMemoryFileRow;

function fileRow(entry: HostMemoryFileEntry, fileName: string): HostMemoryFileRow {
  const title = entry.title?.trim() ?? "";
  const subtitle = entry.subtitle?.trim() ?? "";
  if (title.length === 0) return { kind: "file", entry, displayName: fileName, secondaryLabel: null };
  const secondary =
    subtitle.length > 0 && subtitle !== title && !fileName.includes(subtitle)
      ? `${fileName} · ${subtitle}`
      : fileName;
  return { kind: "file", entry, displayName: title, secondaryLabel: secondary };
}

export function groupHostMemoryEntries(
  entries: ReadonlyArray<HostMemoryFileEntry>,
  activeFolder: string | null,
  searchQuery: string,
): ReadonlyArray<HostMemoryRow> {
  const normalizedQuery = searchQuery.trim().toLowerCase();
  if (normalizedQuery.length > 0) {
    return entries
      .filter(
        (entry) =>
          entry.path.toLowerCase().includes(normalizedQuery) ||
          (entry.title?.toLowerCase().includes(normalizedQuery) ?? false) ||
          (entry.summary?.toLowerCase().includes(normalizedQuery) ?? false) ||
          (entry.provenance?.toLowerCase().includes(normalizedQuery) ?? false),
      )
      .sort((a, b) => a.path.localeCompare(b.path))
      .map((entry) => fileRow(entry, entry.path));
  }

  if (activeFolder !== null) {
    const prefix = `${activeFolder}/`;
    return entries
      .filter((entry) => entry.path.startsWith(prefix))
      .sort((a, b) => a.path.localeCompare(b.path))
      .map((entry) => fileRow(entry, entry.path.slice(prefix.length)));
  }

  const folderMap = new Map<string, { fileCount: number; hasConflict: boolean }>();
  const rootFiles: HostMemoryFileRow[] = [];

  for (const entry of entries) {
    const slashIndex = entry.path.indexOf("/");
    if (slashIndex > 0) {
      const folder = entry.path.slice(0, slashIndex);
      const existing = folderMap.get(folder);
      if (existing) {
        existing.fileCount += 1;
        if (entry.hasConflict) existing.hasConflict = true;
      } else {
        folderMap.set(folder, { fileCount: 1, hasConflict: entry.hasConflict });
      }
    } else {
      rootFiles.push(fileRow(entry, entry.path));
    }
  }

  const folders: HostMemoryFolderRow[] = [...folderMap.entries()]
    .sort((a, b) => a[0].localeCompare(b[0]))
    .map(([name, info]) => ({
      kind: "folder" as const,
      name,
      fileCount: info.fileCount,
      hasConflict: info.hasConflict,
    }));

  rootFiles.sort((a, b) => a.displayName.localeCompare(b.displayName));
  return [...folders, ...rootFiles];
}

export function formatMemoryBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return "0 B";
  if (bytes < 1024) return `${Math.round(bytes)} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}
