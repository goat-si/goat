// Seam (P3-R 2b): replaces v1 apps/web/src/state/orchestration.ts @916b5ccc1b2 (orchestrationEnvironment atoms over v1's
// server). The lifted CommandOutputPanel (and only it) reads orchestrationEnvironment.v2.commandOutput: the live output of a
// RUNNING command row. GOAT 2 has no running command rows yet: the log has a tool item only at item.completed, and no
// host frame announces a tool item starting (needs a contract frame from P3-C, host forwarding and engine item/started;
// tracked in docs/part3/toolcall-host.md). The panel mounts only when the environment reports commandOutputStreaming
// (v1 CommandOutputPanel.tsx:15-19), which GOAT 2's seam server config does not, so finished rows read their output through
// get_turn_item (seam state/queries.ts useTurnItemDetail). If anything mounts the panel anyway, it says live output is not
// available instead of showing an empty stream.
import type { EnvironmentId, ThreadId, TurnItemId } from "@goat/contracts";
import type { CommandOutputView } from "@goat/client-runtime/state/command-output";
import * as Cause from "effect/Cause";
import { AsyncResult, Atom } from "effect/reactivity";

const unavailable = Atom.make(
  AsyncResult.failure<CommandOutputView, Error>(
    Cause.fail(new Error("Live output of a running command is not available in GOAT 2 yet.")),
  ),
);

export const orchestrationEnvironment = {
  v2: {
    commandOutput: (_target: { readonly environmentId: EnvironmentId; readonly input: { readonly threadId: ThreadId; readonly itemId: TurnItemId } }) =>
      unavailable,
  },
} as const;
