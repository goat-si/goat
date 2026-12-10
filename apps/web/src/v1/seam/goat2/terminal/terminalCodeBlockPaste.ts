// Chat code block -> terminal (MUX-3 §4.3): beside a shown terminal (a Space pane, or the open drawer) a code block's
// "Run in terminal" goes in as one bracketed paste and waits for the person's Enter; nothing is sent with a carriage
// return. Without such a terminal the caller runs it in a new drawer terminal as before.
import { bracketedPaste } from "@goat2/client";
import { webT } from "../../../../i18n/index.ts";
import { toastManager } from "../../../components/ui/toast.tsx";
import { adjacentTerminalFor } from "./terminalSurfaces.ts";

/** True when the block was pasted into the terminal beside the chat (which then takes focus: the person's action). */
export function pasteCodeBlockBesideChat(threadId: string, command: string): boolean {
  const beside = adjacentTerminalFor(threadId);
  const data = bracketedPaste(command);
  if (beside === null || data === "" || !beside.handle.sendInput(data)) return false;
  beside.handle.focus();
  toastManager.add({ type: "info", title: webT("mux.terminal.pasted") });
  return true;
}
