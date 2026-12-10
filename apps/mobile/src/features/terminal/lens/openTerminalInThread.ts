import type { EnvironmentId, ThreadId } from "@goat/contracts";
import { Platform } from "react-native";

import { scopedThreadKey } from "../../../lib/scopedEntities";
import { uuidv4 } from "../../../lib/uuid";
import { submittedThreadParams } from "../../threads/thread-route-state";
import { stagePendingTerminalLaunch } from "../terminalLaunchContext";
import { nextOpenTerminalId } from "../terminalMenu";
import { showLensTerminal } from "./threadLensStore";
import { threadLensSupported } from "./useThreadTerminalLens";

interface Navigator {
  readonly navigate: (route: never, params?: never) => void;
}

/**
 * Opens a thread on its terminal side (Part 7 MUX-4): an existing terminal, or a new one in `cwd`. Phones and foldables
 * land in the thread's lens; an iPad opens the terminal route.
 */
export function openTerminalInThread(
  navigation: Navigator,
  input: {
    readonly environmentId: EnvironmentId;
    readonly threadId: ThreadId;
    readonly listedTerminalIds: ReadonlyArray<string>;
  } & (
    | { readonly terminalId: string }
    | { readonly cwd: string; readonly initialInput?: string }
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
        ...(input.initialInput === undefined ? {} : { initialInput: input.initialInput }),
      },
    });
  }
  const environmentId = String(input.environmentId);
  const threadId = String(input.threadId);
  if (threadLensSupported(Platform)) {
    showLensTerminal(
      scopedThreadKey(input.environmentId, input.threadId),
      terminalId,
      [...input.listedTerminalIds, terminalId],
      Date.now(),
    );
    navigation.navigate("Thread" as never, submittedThreadParams(environmentId, threadId) as never);
    return;
  }
  navigation.navigate("ThreadTerminal" as never, { environmentId, threadId, terminalId } as never);
}
