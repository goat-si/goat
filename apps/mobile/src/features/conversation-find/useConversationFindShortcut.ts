import { useCallback } from "react";

import { useHardwareKeyboardCommand } from "../keyboard/hardwareKeyboardCommands";
import { openConversationFind } from "./conversationFindStore";

/** Above list search (0): a conversation on screen takes Cmd+F, as on the web. */
export const CONVERSATION_FIND_SHORTCUT_PRIORITY = 1;

/**
 * Cmd+F (Ctrl+F on Android) opens or refocuses this conversation's find bar while it is the one on screen;
 * a covered or hidden conversation passes the key on to list search.
 */
export function useConversationFindShortcut(findKey: string | null, onScreen: boolean): void {
  const handler = useCallback(() => {
    if (findKey === null || !onScreen) return false;
    openConversationFind(findKey);
    return true;
  }, [findKey, onScreen]);
  useHardwareKeyboardCommand("focusSearch", handler, CONVERSATION_FIND_SHORTCUT_PRIORITY);
}
