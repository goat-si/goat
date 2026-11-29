// P3-T side chat tabs (PRD part3/side-chat.md sections 2, 4 and 7, goat2-design 56928eb): which side chats a main thread
// shows as tabs, in what order, and what the next one is called. GOAT 2 code beside the verbatim v1 sideChat.logic.ts:
// listSideChatThreads is v1 findSideChatThread's filter (same environment, sideChatOf the parent, not archived or deleted)
// returning every live side chat instead of the newest one. Listed in docs/PROVENANCE.md (P3-T side chat).
import type { EnvironmentThreadShell } from "@goat/client-runtime/state/models";
import type { ScopedThreadRef } from "@goat/contracts";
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

/**
 * The parent's live side chats, oldest first. A GOAT 2 card carries no creation time (seam cardShell maps createdAt from
 * updatedAt) and thread ids are random, so the order is the number in "Side N", which only grows; side chats without a
 * number come first, by their shell's createdAt.
 */
export function listSideChatThreads(
  shells: ReadonlyArray<EnvironmentThreadShell>,
  parent: ScopedThreadRef,
): EnvironmentThreadShell[] {
  const live = shells.filter(
    (shell) =>
      shell.environmentId === parent.environmentId &&
      shell.sideChatOf === parent.threadId &&
      shell.archivedAt === null &&
      shell.deletedAt === null,
  );
  const rank = (shell: EnvironmentThreadShell) => sideChatNumber(shell.title) ?? 0;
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
 * What closing a side chat tab does to the side chat. Jun's open point (PRD section 10): archive (built; it can be
 * reopened, and GOAT 2 has no thread delete yet) or delete it (an ephemeral side chat).
 */
export function retireSideChatCommand(threadId: string) {
  return { type: "archive_thread", threadId, archived: true } as const;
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
