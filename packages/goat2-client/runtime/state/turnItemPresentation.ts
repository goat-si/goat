import {
  ORCHESTRATION_V2_PROVIDER_FAILURE_LOG_MAX_CHARS,
  ORCHESTRATION_V2_WORKSPACE_PREPARATION_FAILURE_CODE,
  type OrchestrationV2TurnItem,
} from "@goat2/contracts";

const WORKSPACE_PREPARATION_INPUT = "Preparing workspace";

/** Preserve indentation in real output. An empty code fence has no output to show. */
export function workspacePreparationLog(raw: string | null | undefined): string | undefined {
  if (typeof raw !== "string") return undefined;
  const log = raw.slice(0, ORCHESTRATION_V2_PROVIDER_FAILURE_LOG_MAX_CHARS);
  const text = log.trim();
  return text && !/^```[^\S\n]*\n\s*```$/.test(text) ? log : undefined;
}

export function turnItemIsWorkspacePreparation(item: OrchestrationV2TurnItem): boolean {
  return (
    (item.type === "command_execution" && item.input === WORKSPACE_PREPARATION_INPUT) ||
    (item.type === "error" &&
      item.status === "cancelled" &&
      item.failure.code === ORCHESTRATION_V2_WORKSPACE_PREPARATION_FAILURE_CODE)
  );
}
