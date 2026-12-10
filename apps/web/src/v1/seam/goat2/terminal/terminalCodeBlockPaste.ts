// Chat code block -> terminal (MUX-3 §4.3): beside a shown terminal (a Space pane, or the open drawer) a code block's
// "Run in terminal" goes in as a paste and waits for the person's Enter; nothing is sent with a carriage return. A
// program without bracketed paste gets one line only (several lines would run one by one), and a terminal that takes
// no input now (reconnecting, offline, exited) refuses: both fail closed with a notice. Only with no terminal shown
// beside the chat does the caller keep GOAT 1's behaviour: the shell block runs in a new drawer terminal.
import { terminalPasteData } from "@goat2/client";
import { webT } from "../../../../i18n/index.ts";
import { toastManager } from "../../../components/ui/toast.tsx";
import { adjacentTerminalFor } from "./terminalSurfaces.ts";

/** "pasted" (the terminal then takes focus: the person's action), "refused" (notice shown, nothing sent), or
 * "no_terminal" (nothing shown beside the chat). */
export function pasteCodeBlockBesideChat(threadId: string, command: string): "pasted" | "refused" | "no_terminal" {
  const beside = adjacentTerminalFor(threadId);
  if (beside === null) return "no_terminal";
  const bracketed = beside.handle.isBracketedPaste();
  const paste = terminalPasteData(command, bracketed);
  if (!paste.ok) {
    if (paste.reason === "multiline_unbracketed") toastManager.add({ type: "error", title: webT("mux.terminal.pasteMultiline") });
    return "refused";
  }
  if (!beside.handle.sendInput(paste.data, bracketed)) {
    toastManager.add({ type: "error", title: webT("mux.terminal.pasteBlocked") });
    return "refused";
  }
  beside.handle.focus();
  toastManager.add({ type: "info", title: webT("mux.terminal.pasted") });
  return "pasted";
}
