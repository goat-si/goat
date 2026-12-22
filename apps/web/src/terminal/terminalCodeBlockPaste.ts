// Chat code block -> terminal (MUX-3 §4.3): beside a shown terminal (a Space pane, or the open drawer) a code block's
// "Run in terminal" goes in as a paste and waits for the person's Enter; nothing is sent with a carriage return. A
// program without bracketed paste gets one line only (several lines would run one by one), and a terminal that takes
// no input now (reconnecting, offline, exited) refuses: both fail closed with a notice. Only with no terminal shown
// beside the chat does the caller keep GOAT 1's behaviour: the shell block runs in a new drawer terminal.
import { classifyTerminalPaste, terminalPasteData } from "@goat2/client";
import { webT } from "../i18n/index.ts";
import { toastManager } from "../components/ui/toast.tsx";
import { adjacentTerminalFor, type TerminalSurfaceHandle } from "./terminalSurfaces.ts";

const PASTE_MARK_LENGTH = "\x1b[200~".length;

function send(handle: TerminalSurfaceHandle, data: string, bracketed: boolean): "pasted" | "refused" {
  if (!handle.sendInput(data, bracketed)) {
    toastManager.add({ type: "error", title: webT("mux.terminal.pasteBlocked") });
    return "refused";
  }
  handle.focus();
  toastManager.add({ type: "info", title: webT("mux.terminal.pasted") });
  return "pasted";
}

/** "pasted" (the terminal then takes focus: the person's action), "refused" (notice shown, nothing sent), "asked" (sent
 * once the person confirms a hazardous paste), or "no_terminal" (nothing shown beside the chat). */
export function pasteCodeBlockBesideChat(threadId: string, command: string): "pasted" | "refused" | "asked" | "no_terminal" {
  const beside = adjacentTerminalFor(threadId);
  if (beside === null) return "no_terminal";
  const bracketed = beside.handle.isBracketedPaste();
  const paste = terminalPasteData(command, bracketed);
  if (!paste.ok) {
    if (paste.reason === "multiline_unbracketed") toastManager.add({ type: "error", title: webT("mux.terminal.pasteMultiline") });
    return "refused";
  }
  // The block already lost its escapes and controls, so this asks about what would really be sent.
  const text = bracketed ? paste.data.slice(PASTE_MARK_LENGTH, -PASTE_MARK_LENGTH) : paste.data;
  const report = classifyTerminalPaste(text, bracketed);
  if (!report.hazardous) return send(beside.handle, paste.data, bracketed);
  void beside.handle.confirmPaste(report).then((choice) => {
    if (choice !== "cancel") send(beside.handle, paste.data, bracketed);
  });
  return "asked";
}
