// Seam (lane F, gap G6) for v1 apps/web/src/components/sideChat/sideChatFromComposer.ts @916b5ccc1b2. Since P3-T wp5b GOAT 2
// has the side chat tab: queueSideChatQuestion is v1's (:8-15), through seam goat2/sideChat/sideChatPort.ts openSideChat
// (P3-T side chat tabs: the question asks in a new "Side N" tab). Its only v1 caller, DecisionInbox's question form, is not
// mounted in GOAT 2 (the inbox opens the thread, whose dock answers).
import type { ScopedThreadRef } from "@goat/contracts";
import { openSideChat } from "../../goat2/sideChat/sideChatPort";

export function queueSideChatQuestion(_threadKey: string, threadRef: ScopedThreadRef, prompt: string): void {
  openSideChat(threadRef.threadId, prompt);
}
