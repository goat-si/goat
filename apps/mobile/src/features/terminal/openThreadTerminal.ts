import type { EnvironmentId, ThreadId } from "@goat2/contracts";

import { uuidv4 } from "../../lib/uuid";
import { stagePendingTerminalLaunch } from "./terminalLaunchContext";
import { nextOpenTerminalId } from "./terminalMenu";

interface Navigator {
  readonly navigate: (route: never, params?: never) => void;
}

/**
 * Opens a thread's terminal on its own screen (Part 7 MUX-4): an existing terminal, or a new one in `cwd`. The chat
 * screen never hosts a terminal; the terminal screen's back returns to wherever the person came from.
 */
export function openTerminalInThread(
  navigation: Navigator,
  input: {
    readonly environmentId: EnvironmentId;
    readonly threadId: ThreadId;
    readonly listedTerminalIds: ReadonlyArray<string>;
  } & (
    | { readonly terminalId: string }
    | { readonly cwd: string; readonly initialInput?: string; readonly onOpened?: () => void }
  ),
): void {
  const terminalId =
    "terminalId" in input
      ? input.terminalId
      : nextOpenTerminalId({ listedTerminalIds: input.listedTerminalIds, uniqueSuffix: uuidv4() });
  if ("cwd" in input) {
    stagePendingTerminalLaunch({
      target: { environmentId: input.environmentId, threadId: input.threadId, terminalId },
      launch: {
        cwd: input.cwd,
        worktreePath: null,
        ...(input.onOpened ? { onOpened: input.onOpened } : {}),
        ...(input.initialInput === undefined ? {} : { initialInput: input.initialInput }),
      },
    });
  }
  navigation.navigate(
    "ThreadTerminal" as never,
    { environmentId: String(input.environmentId), threadId: String(input.threadId), terminalId } as never,
  );
}
