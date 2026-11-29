// P3-T wp5b follow-up: the side chat a main thread's tab started, kept per main thread outside the tab. v1 keeps its
// side chat panel mounted through close (ChatView.tsx:996-1007 usePanelPresence), so SideChatSurface's own state
// (startedThreadId, startingRef, SideChatSurface.tsx:71-73) outlives a quick close and reopen; GOAT 2's tab unmounts on
// close, so that state lives here and a reopened tab reuses a start still in flight instead of sending a second one.
// Listed in docs/PROVENANCE.md (P3-T side chat).
import { create } from "zustand";
import type { ThreadCard } from "@goat2/contracts-rs";

export type SideChatStart =
  | { readonly state: "starting" }
  | { readonly state: "started"; readonly threadId: string }
  /** parentArchivedAt: the main thread's archive stamp when the host refused (an archived main thread takes no new side chat). */
  | { readonly state: "failed"; readonly message: string; readonly parentArchivedAt: string | null };

export const useSideChatStarts = create<{ readonly byParent: Readonly<Record<string, SideChatStart>> }>(() => ({ byParent: {} }));

function put(parentId: string, start: SideChatStart | null): void {
  useSideChatStarts.setState((state) => {
    const { [parentId]: _old, ...rest } = state.byParent;
    return { byParent: start === null ? rest : { ...rest, [parentId]: start } };
  });
}

export type SideChatCreated = { readonly ok: true; readonly threadId: string } | { readonly ok: false; readonly message: string };

/**
 * Starts a side chat for the main thread unless one is already starting for it. parentArchivedAt reads the main thread's
 * archive stamp when the answer comes back, so a refusal remembers which archive it belongs to.
 */
export function startSideChat(parentId: string, create: () => Promise<SideChatCreated>, parentArchivedAt: () => string | null): void {
  if (useSideChatStarts.getState().byParent[parentId]?.state === "starting") return;
  put(parentId, { state: "starting" });
  const fail = (message: string) => put(parentId, { state: "failed", message, parentArchivedAt: parentArchivedAt() });
  void create().then(
    (created) => (created.ok ? put(parentId, { state: "started", threadId: created.threadId }) : fail(created.message)),
    (error: unknown) => fail(error instanceof Error ? error.message : "Could not start the side chat."),
  );
}

/** Forgets the main thread's start (after "Start a new side chat" or "Try again"). */
export function clearSideChatStart(parentId: string): void {
  put(parentId, null);
}

/**
 * The start that still holds for the tab, or null when the tab should start a side chat (when it shows none):
 * - a started side chat that is now archived (started over, or archived with its main thread) no longer holds, so the
 *   tab asks the host again and shows its answer (under an archived main thread, the host's refusal);
 * - a refusal holds while the main thread's archive state is the one it was refused under, so unarchiving the main
 *   thread lets the tab start again; while the side chats archived with the main thread are still coming back
 *   (same stamp, the host releases them on unarchive), the tab waits for them instead of starting another.
 */
export function currentSideChatStart(
  start: SideChatStart | undefined,
  parent: Pick<ThreadCard, "id" | "archivedAt">,
  cards: Readonly<Record<string, Pick<ThreadCard, "sideChatOf" | "archivedAt">>>,
): SideChatStart | null {
  if (start === undefined) return null;
  if (start.state === "started") return cards[start.threadId]?.archivedAt ? null : start;
  if (start.state === "failed" && start.parentArchivedAt !== parent.archivedAt) {
    const returning = start.parentArchivedAt !== null && parent.archivedAt === null
      && Object.values(cards).some((card) => card.sideChatOf === parent.id && card.archivedAt === start.parentArchivedAt);
    return returning ? { state: "starting" } : null;
  }
  return start;
}
