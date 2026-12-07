import { createHash } from "node:crypto";
import type { PullRequestListCursor, PullRequestSummary } from "@goat2/contracts-rs";
import { ForgeError, type PullRequestListKey } from "./protocol.ts";

export function listScopeHash(key: Pick<PullRequestListKey, "scopeId" | "query" | "state" | "involvement" | "author" | "draft" | "review" | "checks" | "labels">): string {
  const scope: unknown[] = [key.scopeId, key.query?.trim() ?? "", key.state, key.involvement];
  if (key.author !== undefined || key.draft !== undefined || key.review !== undefined || key.checks !== undefined || key.labels !== undefined) scope.push(key.author ?? null, key.draft ?? null);
  if (key.review !== undefined || key.checks !== undefined || key.labels !== undefined) scope.push(key.review ?? null, key.checks ?? null, key.labels ?? null);
  return createHash("sha256").update(JSON.stringify(scope)).digest("hex");
}

export function excludeSeenAtBoundary(cursor: PullRequestListCursor | undefined, items: ReadonlyArray<PullRequestSummary>): PullRequestSummary[] {
  const seen = new Set(cursor?.seenAt ?? []);
  const delivered = new Set<number>();
  return items.filter((item) => {
    if ((cursor && item.updatedAt === cursor.updatedBefore && seen.has(item.number)) || delivered.has(item.number)) return false;
    delivered.add(item.number);
    return true;
  });
}

// Adapted from v1 pullRequestListCursor.ts:18-61: the inclusive boundary retains
// previously delivered identities when consecutive slices share a timestamp.
export function listCursorAt(key: PullRequestListKey, items: ReadonlyArray<PullRequestSummary>, advance: number, resumeAfter?: string): PullRequestListCursor {
  let boundary: string | null = null;
  for (const item of items) {
    if (item.updatedAt === null) throw new ForgeError("payload_too_large");
    if (boundary === null || item.updatedAt < boundary) boundary = item.updatedAt;
  }
  if (boundary === null) throw new ForgeError("payload_too_large");
  const seenAt = [...new Set([
    ...(key.cursor?.updatedBefore === boundary ? key.cursor.seenAt ?? [] : []),
    ...items.filter((item) => item.updatedAt === boundary).map((item) => item.number),
  ])];
  if (seenAt.length > 128) throw new ForgeError("payload_too_large");
  return { updatedBefore: boundary, delivered: (key.cursor?.delivered ?? 0) + advance, seenAt,
    ...(resumeAfter === undefined ? {} : { resumeAfter }), scopeHash: listScopeHash(key) };
}
