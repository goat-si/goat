import type { EnvironmentId, TerminalCloseInput, ThreadId } from "@goat2/contracts";
import * as Dialog from "../../components/ui/Dialog";

export interface TerminalToClose {
  readonly terminalId: string;
  readonly label: string;
}

// Copy from GOAT 1 web apps/web/src/lib/terminalCloseConfirm.ts (916b5ccc1b2): one confirmation
// names every terminal it closes.
function confirmationCopy(terminals: ReadonlyArray<TerminalToClose>) {
  if (terminals.length === 1) {
    return {
      title: `Close terminal "${terminals[0]?.label}"?`,
      message: "This stops the running process and clears its history.",
    };
  }
  return {
    title: `Close ${terminals.length} terminals?`,
    message: `This stops their running processes and clears their histories: ${terminals
      .map((terminal) => `"${terminal.label}"`)
      .join(", ")}.`,
  };
}

export function confirmTerminalClose(options: {
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
  readonly terminals: ReadonlyArray<TerminalToClose>;
  readonly canClose: () => boolean;
  readonly close: (request: {
    environmentId: EnvironmentId;
    input: TerminalCloseInput;
  }) => Promise<boolean>;
  readonly onClosed: () => void;
}) {
  if (options.terminals.length === 0) return;
  Dialog.confirm({
    ...confirmationCopy(options.terminals),
    confirmText: "Confirm",
    destructive: true,
    onConfirm: async () => {
      if (!options.canClose()) return;
      let closedAll = true;
      for (const terminal of options.terminals) {
        const closed = await options.close({
          environmentId: options.environmentId,
          input: {
            threadId: options.threadId,
            terminalId: terminal.terminalId,
            deleteHistory: true,
          },
        });
        closedAll &&= closed;
      }
      if (closedAll) options.onClosed();
      else Dialog.alert("Couldn't close terminal", "Check the connection and try again.");
    },
  });
}
