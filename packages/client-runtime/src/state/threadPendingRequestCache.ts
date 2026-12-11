import type { OrchestrationV2ThreadProjection } from "@goat2/contracts";
import * as Option from "effect/Option";
import type { EnvironmentThreadState, EnvironmentThreadStatus } from "./threadState.ts";

export function hasMissingPendingRequestCard(projection: OrchestrationV2ThreadProjection): boolean {
  const pending = new Map(
    projection.runtimeRequests
      .filter(
        (request) =>
          request.status === "pending" &&
          request.kind !== "auth_refresh" &&
          request.kind !== "dynamic_tool_call",
      )
      .map(
        (request) =>
          [
            request.id,
            request.kind === "user_input" ? "user_input_request" : "approval_request",
          ] as const,
      ),
  );
  for (const item of projection.turnItems) {
    if (
      (item.type === "user_input_request" || item.type === "approval_request") &&
      pending.get(item.requestId) === item.type
    )
      pending.delete(item.requestId);
  }
  return pending.size > 0;
}

export function statusWithoutLiveData(
  data: Option.Option<OrchestrationV2ThreadProjection>,
): EnvironmentThreadStatus {
  return Option.isSome(data) ? "cached" : "empty";
}

export function cachedThreadState(value: EnvironmentThreadState): EnvironmentThreadState {
  return {
    ...value,
    status:
      value.status === "deleted" || (value.status === "live" && Option.isSome(value.data))
        ? value.status
        : statusWithoutLiveData(value.data),
    error: Option.none(),
    history: { ...value.history, loading: false, error: null },
  };
}
