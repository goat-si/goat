import {
  isChannelWorkerThreadId,
  isGoatBotConversationThreadId,
  type OrchestrationV2ThreadLauncher,
} from "@goat2/contracts";

/** Whether GOAT Bot's own work launched this thread, rather than a person or their agent. */
export const isGoatBotLaunch = (
  launcher:
    | Pick<OrchestrationV2ThreadLauncher, "kind" | "threadId" | "via" | "workKind">
    | undefined,
) =>
  launcher?.kind === "launch" &&
  launcher.via !== "delegate_task" &&
  (launcher.workKind !== undefined ||
    isGoatBotConversationThreadId(launcher.threadId) ||
    isChannelWorkerThreadId(launcher.threadId));

