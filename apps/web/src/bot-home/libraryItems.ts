// Bot inspector > Library (PRD v3 A2): the files of the selected bot's conversation, projected only from the log lines
// this client has loaded (ThreadView.lines). Nothing here reads the file system or asks the host for more history, so
// the list is exactly what the loaded part of the chat holds; the tab says so when older lines exist (hasOlder).
import type { ChatAttachment, LogLine } from "@goat2/contracts-rs";

export type LibraryFilter = "all" | "media" | "files";
export type LibraryGroup = "today" | "week" | "older";

export interface LibraryItem {
  readonly id: string;
  readonly name: string;
  readonly mimeType: string;
  readonly sizeBytes: number;
  readonly kind: "media" | "file";
  /** When the message carrying it was logged (RFC 3339). */
  readonly at: string;
  /** Who attached it: the person (composer or Slack), the bot, or another sender (a child thread, the system). */
  readonly from: "you" | "bot" | "other";
}

/** Rows a date group shows before its Show more. */
export const LIBRARY_GROUP_LIMIT = 8;

const MEDIA_MIME = /^(image|video|audio)\//;

function kindOf(a: ChatAttachment): LibraryItem["kind"] {
  return a.type === "image" || MEDIA_MIME.test(a.mimeType) ? "media" : "file";
}

/**
 * Every attachment in the loaded lines, newest first, each once (an input's attachments come back on its user_message
 * item with the same id; the first sighting keeps its time and sender).
 */
export function libraryItems(lines: readonly LogLine[]): LibraryItem[] {
  const seen = new Map<string, LibraryItem>();
  const add = (list: readonly ChatAttachment[] | undefined, at: string, from: LibraryItem["from"]) => {
    for (const a of list ?? []) {
      if (!a || typeof a.id !== "string" || seen.has(a.id)) continue;
      seen.set(a.id, { id: a.id, name: a.name, mimeType: a.mimeType, sizeBytes: a.sizeBytes, kind: kindOf(a), at, from });
    }
  };
  for (const line of lines) {
    if (line.type === "input.accepted") {
      add(line.attachments, line.at, line.from.kind === "user" || line.from.kind === "slack" ? "you" : "other");
    } else if (line.type === "item.completed") {
      // TurnItem's open "unknown body" member keeps TypeScript from narrowing on type, so read the two message shapes here.
      const item = line.item as { readonly type: string; readonly attachments?: readonly ChatAttachment[] };
      if (item.type === "user_message") add(item.attachments, line.at, "you");
      else if (item.type === "assistant_message") add(item.attachments, line.at, "bot");
    }
  }
  return [...seen.values()].sort((a, b) => (a.at < b.at ? 1 : a.at > b.at ? -1 : 0));
}

export function filterLibrary(items: readonly LibraryItem[], filter: LibraryFilter, query: string): LibraryItem[] {
  const q = query.trim().toLocaleLowerCase();
  return items.filter((item) =>
    (filter === "all" || (filter === "media" ? item.kind === "media" : item.kind === "file")) &&
    (q === "" || item.name.toLocaleLowerCase().includes(q)));
}

/** Today (same local day as now), This week (the six days before), Older. */
export function libraryGroupOf(at: string, now: Date): LibraryGroup {
  const when = new Date(at);
  const startOfToday = new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime();
  if (when.getTime() >= startOfToday) return "today";
  if (when.getTime() >= startOfToday - 6 * 24 * 60 * 60 * 1000) return "week";
  return "older";
}

export function groupLibrary(items: readonly LibraryItem[], now: Date): Array<{ readonly group: LibraryGroup; readonly items: LibraryItem[] }> {
  const groups: Record<LibraryGroup, LibraryItem[]> = { today: [], week: [], older: [] };
  for (const item of items) groups[libraryGroupOf(item.at, now)].push(item);
  return (["today", "week", "older"] as const).filter((g) => groups[g].length > 0).map((group) => ({ group, items: groups[group] }));
}

export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return "";
  if (bytes < 1024) return bytes + " B";
  if (bytes < 1024 * 1024) return (bytes / 1024).toFixed(bytes < 10 * 1024 ? 1 : 0) + " KB";
  return (bytes / (1024 * 1024)).toFixed(1) + " MB";
}
