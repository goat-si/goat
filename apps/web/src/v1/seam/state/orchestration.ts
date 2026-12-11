// Seam (P3-R): replaces v1 apps/web/src/state/orchestration.ts @916b5ccc1b2 (orchestrationEnvironment atoms over v1's
// server). The lifted CommandOutputPanel (and only it) reads orchestrationEnvironment.v2.commandOutput: one command row's
// output, streamed while it runs, then final. GOAT 2 answers it from the host client's state (seam goat2/timeline/
// commandOutput.ts): running rows (host item_started), their live output (text_append command_output, batched 100 ms),
// the output on the item.completed line, or get_turn_item when the log omitted it. The seam server config reports
// commandOutputStreaming (seam state/entities.ts), so v1's inspector mounts the panel for command rows as v1 did.
import type { EnvironmentId, ThreadId, TurnItemId } from "@goat2/contracts";
import { commandOutputFamily, commandOutputKey } from "../goat2/timeline/commandOutput.ts";

export const orchestrationEnvironment = {
  v2: {
    commandOutput: (target: { readonly environmentId: EnvironmentId; readonly input: { readonly threadId: ThreadId; readonly itemId: TurnItemId } }) =>
      commandOutputFamily(commandOutputKey(target.input.threadId, target.input.itemId)),
  },
} as const;
