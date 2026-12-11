import { AuthOrchestrationOperateScope, type ModelSelection } from "@goat2/contracts";
import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/shell";
import * as Dialog from "../components/ui/Dialog";
import { readEnvironmentScope } from "./session";
import { threadEnvironment } from "./threads";
import { useAtomCommand } from "./use-atom-command";

export interface PersistThreadModelOptions {
  /** Set false when the active thread is locked to its current provider. Defaults to true. */
  readonly allowProviderSwitch?: boolean;
}

export function usePersistThreadModel() {
  const setModel = useAtomCommand(threadEnvironment.setModelSelection, { reportFailure: false });
  return (
    thread: EnvironmentThreadShell | null,
    value: ModelSelection,
    options?: PersistThreadModelOptions,
  ) => {
    if (
      !thread ||
      (thread.modelSelection.instanceId !== value.instanceId &&
        options?.allowProviderSwitch === false) ||
      !readEnvironmentScope(thread.environmentId, AuthOrchestrationOperateScope)
    )
      return;
    void setModel({
      environmentId: thread.environmentId,
      input: { threadId: thread.id, modelSelection: value },
    }).then((result) => {
      if (result._tag === "Failure")
        Dialog.alert(
          "Could not apply model selection",
          "This model pick was not saved. Try again.",
        );
    });
  };
}
