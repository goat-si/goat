// P3-T side chat tabs (PRD part3/side-chat.md sections 2, 4 and 7, goat2-design 56928eb): which side chats a main thread
// shows as tabs, in what order, and what the next one is called. GOAT 2 code beside the verbatim v1 sideChat.logic.ts:
// listSideChatThreads is v1 findSideChatThread's filter (same environment, sideChatOf the parent, not archived or deleted)
// returning every live side chat instead of the newest one. Listed in docs/PROVENANCE.md (P3-T side chat).
import { goatBotPreviewText } from "@goat2/client/goat-bot-preview-text";
import type { ScopedThreadRef } from "@goat2/contracts";
import type { ThreadCard } from "@goat2/contracts-rs";

/**
 * A side chat's tab name. Jun's open point (PRD part3/side-chat.md section 10): fixed "Side N" (built) or an automatic
 * title after the first answer; this function and sideChatNumber are the one place to change.
 */
export function sideChatTitle(n: number): string {
  return "Side " + n;
}

/** The N of a "Side N" title, else null (a side chat made before side chat tabs, titled "Side chat: <main thread>"). */
export function sideChatNumber(title: string): number | null {
  const match = /^Side ([1-9][0-9]{0,8})$/.exec(title);
  return match ? Number(match[1]) : null;
}

/** The thread shell fields that place a side chat under its parent and order its tab. */
interface SideChatShell {
  readonly id: string;
  readonly environmentId: string;
  readonly title: string;
  readonly createdAt: string;
  readonly sideChatOf?: string | null | undefined;
  readonly archivedAt: string | null;
  readonly deletedAt: string | null;
}

/**
 * The parent's live side chats, oldest first. A GOAT 2 card carries no creation time (seam cardShell maps createdAt from
 * updatedAt) and thread ids are random, so the order is the number in "Side N", which only grows; side chats without a
 * number come first, by their shell's createdAt.
 */
export function listSideChatThreads<Shell extends SideChatShell>(
  shells: ReadonlyArray<Shell>,
  parent: ScopedThreadRef,
): Shell[] {
  const live = shells.filter(
    (shell) =>
      shell.environmentId === parent.environmentId &&
      shell.sideChatOf === parent.threadId &&
      shell.archivedAt === null &&
      shell.deletedAt === null,
  );
  const rank = (shell: Shell) => sideChatNumber(shell.title) ?? 0;
  return live.sort(
    (a, b) => rank(a) - rank(b) || a.createdAt.localeCompare(b.createdAt) || a.id.localeCompare(b.id),
  );
}

/** PRD section 4: the largest live number + 1, so closing Side 1 never makes a second "Side 2". */
export function nextSideChatTitle(live: ReadonlyArray<{ readonly title: string }>): string {
  let largest = 0;
  for (const shell of live) largest = Math.max(largest, sideChatNumber(shell.title) ?? 0);
  return sideChatTitle(largest + 1);
}

/**
 * What closing a side chat tab does to the side chat: archives it immediately (reversible via Undo toast or archive drawer).
 */
export function retireSideChatCommand(threadId: string) {
  return { type: "archive_thread", threadId, archived: true } as const;
}

/** Reopens an archived side chat (Undo toast or archived side-chats drawer). */
export function restoreSideChatCommand(threadId: string) {
  return { type: "archive_thread", threadId, archived: false } as const;
}

export const SIDE_CHAT_SUMMARY_MAX_CHARS = 40;

const LEGACY_SIDE_CHAT_TITLE_RE = /^Side chat:/i;

/** Truncates raw text cleanly to at most `maxChars` code points, appending `…` when trimmed. */
export function truncateSideChatSummary(raw: string, maxChars = SIDE_CHAT_SUMMARY_MAX_CHARS): string {
  const normalized = raw.replace(/\s+/g, " ").trim();
  if (normalized.length === 0) return "";
  const chars = [...normalized];
  if (chars.length <= maxChars) return normalized;
  return chars.slice(0, Math.max(1, maxChars - 1)).join("").trimEnd() + "…";
}

/**
 * Computes a clean 40-char auto-summary for a side chat from its custom title (when distinct from "Side N"),
 * its first user prompt in `lines`, or its latest answer excerpt. Returns null when the side chat has no summary yet.
 */
export function sideChatAutoSummary(
  card: Pick<ThreadCard, "title" | "latestAnswerExcerpt"> | undefined,
  lines?: ReadonlyArray<{ readonly type: string; readonly text?: string | undefined; readonly from?: { readonly kind?: string | undefined } | undefined }>,
  maxChars = SIDE_CHAT_SUMMARY_MAX_CHARS,
): string | null {
  const rawTitle = card?.title?.trim() ?? "";
  if (rawTitle.length > 0 && sideChatNumber(rawTitle) === null && !LEGACY_SIDE_CHAT_TITLE_RE.test(rawTitle)) {
    const truncated = truncateSideChatSummary(rawTitle, maxChars);
    if (truncated.length > 0) return truncated;
  }
  if (lines) {
    for (const line of lines) {
      if (line.type !== "input.accepted") continue;
      if (line.from?.kind !== undefined && line.from.kind !== "user") continue;
      if (typeof line.text === "string" && line.text.length > 0) {
        const truncated = truncateSideChatSummary(goatBotPreviewText(line.text), maxChars);
        if (truncated.length > 0) return truncated;
      }
    }
  }
  const excerpt = goatBotPreviewText(card?.latestAnswerExcerpt ?? "");
  if (excerpt.length > 0) {
    const truncated = truncateSideChatSummary(excerpt, maxChars);
    if (truncated.length > 0) return truncated;
  }
  return null;
}

/**
 * Assigns permanent numbered tab labels ("Side 1", "Side 2", …) for all side chats belonging to `parentId`,
 * preserving any remembered or explicit "Side N" label so host auto-titles or archive/restore timestamps
 * never renumber or swap tabs.
 */
export function permanentSideChatLabels(
  cards: Readonly<
    Record<
      string,
      Pick<ThreadCard, "id" | "title" | "sideChatOf" | "updatedAt"> & {
        readonly createdAt?: string | null | undefined;
      }
    >
  >,
  parentId: string,
  remembered?: ReadonlyMap<string, string>,
): Map<string, string> {
  const preferredNumber = (card: Pick<ThreadCard, "id" | "title">): number | null => {
    const prev = remembered?.get(card.id);
    if (prev !== undefined) {
      const n = sideChatNumber(prev);
      if (n !== null) return n;
    }
    return sideChatNumber(card.title);
  };
  const siblings = Object.values(cards)
    .filter((card) => card.sideChatOf === parentId)
    .toSorted((a, b) => {
      const aNum = preferredNumber(a);
      const bNum = preferredNumber(b);
      if (aNum !== null && bNum !== null && aNum !== bNum) return aNum - bNum;
      if (aNum !== null && bNum === null) return -1;
      if (aNum === null && bNum !== null) return 1;
      const aCreated = a.createdAt ?? "";
      const bCreated = b.createdAt ?? "";
      if (aCreated !== bCreated) return aCreated.localeCompare(bCreated);
      return a.id.localeCompare(b.id);
    });
  const labels = new Map<string, string>();
  const used = new Set<number>();

  // Pass 1: honor already-remembered numbers first so restored threads never lose their original number.
  for (const card of siblings) {
    const prev = remembered?.get(card.id);
    const fromRemembered = prev !== undefined ? sideChatNumber(prev) : null;
    if (fromRemembered !== null && !used.has(fromRemembered)) {
      used.add(fromRemembered);
      labels.set(card.id, sideChatTitle(fromRemembered));
    }
  }

  // Pass 2: honor explicit "Side N" titles on cards that weren't in the remembered map.
  for (const card of siblings) {
    if (labels.has(card.id)) continue;
    const fromTitle = sideChatNumber(card.title);
    if (fromTitle !== null && !used.has(fromTitle)) {
      used.add(fromTitle);
      labels.set(card.id, sideChatTitle(fromTitle));
    }
  }

  // Pass 3: deterministically assign the lowest unused number to any remaining side chat (never using updatedAt).
  let next = 1;
  for (const card of siblings) {
    if (labels.has(card.id)) continue;
    while (used.has(next)) next += 1;
    used.add(next);
    labels.set(card.id, sideChatTitle(next));
    next += 1;
  }
  return labels;
}

/** Archived side chats belonging to `parentId`, newest archived first. */
export function listArchivedSideChatThreads<
  T extends Pick<ThreadCard, "id" | "title" | "sideChatOf" | "archivedAt" | "updatedAt">,
>(cards: Readonly<Record<string, T>>, parentId: string): T[] {
  return Object.values(cards)
    .filter((card) => card.sideChatOf === parentId && card.archivedAt !== null)
    .toSorted(
      (a, b) =>
        (b.archivedAt ?? "").localeCompare(a.archivedAt ?? "") ||
        (sideChatNumber(b.title) ?? 0) - (sideChatNumber(a.title) ?? 0) ||
        a.id.localeCompare(b.id),
    );
}

/**
 * Whether closing the side chat asks first (PRD part3/side-chat.md section 1: when the side chat has a conversation): an answer, a run or a
 * question on the card, a message still in the outbox, or a user message in the lines this client holds.
 */
export function sideChatHasMessages(
  card: Pick<ThreadCard, "latestAnswerExcerpt" | "status"> | undefined,
  lines: ReadonlyArray<{ readonly type: string }> | undefined,
  unsent: boolean,
): boolean {
  if (unsent) return true;
  if (card && (card.latestAnswerExcerpt !== "" || card.status !== "idle")) return true;
  return lines?.some((line) => line.type === "input.accepted") ?? false;
}
