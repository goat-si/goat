// Seam (P3-R 2b): replaces v1 apps/web/src/state/orchestration.ts @916b5ccc1b2 (orchestrationEnvironment atoms over v1's
// server). The lifted CommandOutputPanel (and only it) reads orchestrationEnvironment.v2.commandOutput: the bounded live
// output of one expanded command row. GOAT 2 streams it as text_append command_output, kept in HostState.toolOutput
// (host/store.ts); this atom follows that one item and wakes the panel at most every 100 ms (PRD part3/toolcalls.md 6.6),
// so frequent other host updates never redraw it faster. The panel mounts only when the environment reports
// commandOutputStreaming (v1 CommandOutputPanel.tsx:15-19); GOAT 2's seam server config does not yet, so expanded rows
// read the finished output through get_turn_item (seam state/queries.ts useTurnItemDetail).
import type { EnvironmentId, ThreadId, TurnItemId } from "@goat/contracts";
import { EMPTY_COMMAND_OUTPUT, type CommandOutputView } from "@goat/client-runtime/state/command-output";
import { appendTerminalOutput, EMPTY_TERMINAL_OUTPUT } from "@goat/shared/terminalOutput";
import { AsyncResult, Atom } from "effect/reactivity";
import { timelineHostAtom } from "../goat2/timeline/hostItems";
import { appAtomRegistry } from "../../rpc/atomRegistry";

const COMMAND_OUTPUT_REFRESH_MS = 100;

function viewOf(text: string | undefined, running: boolean): CommandOutputView {
  if (text === undefined) return { ...EMPTY_COMMAND_OUTPUT, running };
  return { output: appendTerminalOutput(EMPTY_TERMINAL_OUTPUT, text), running };
}

const commandOutputFamily = Atom.family((key: string) => {
  const [threadId = "", itemId = ""] = JSON.parse(key) as [string, string];
  return Atom.make((get): AsyncResult.AsyncResult<CommandOutputView, never> => {
    const client = appAtomRegistry.get(timelineHostAtom);
    const read = () => client?.getSnapshot().state.toolOutput[threadId]?.[itemId]?.text;
    let last = read();
    if (client !== null) {
      let timer: ReturnType<typeof setTimeout> | null = null;
      const flush = () => {
        timer = null;
        const next = read();
        if (next === last) return;
        last = next;
        get.setSelf(AsyncResult.success(viewOf(next, next !== undefined)));
      };
      const unsubscribe = client.subscribe(() => {
        if (timer === null && read() !== last) timer = setTimeout(flush, COMMAND_OUTPUT_REFRESH_MS);
      });
      get.addFinalizer(() => { unsubscribe(); if (timer !== null) clearTimeout(timer); });
    }
    // Output still in HostState.toolOutput belongs to a running command; once the item completes the host store drops it.
    return AsyncResult.success(viewOf(last, last !== undefined));
  });
});

export const orchestrationEnvironment = {
  v2: {
    commandOutput: (target: { readonly environmentId: EnvironmentId; readonly input: { readonly threadId: ThreadId; readonly itemId: TurnItemId } }) =>
      commandOutputFamily(JSON.stringify([target.input.threadId, target.input.itemId])),
  },
} as const;
