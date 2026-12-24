// Seam (lane F, gap G6) for v1 packages/client-runtime/src/state/threads.ts @916b5ccc1b2: v1's environment thread runtime
// (RPC streams, retained thread state) is not carried; GOAT 2 threads come from the host log. Lifted code reads only the
// thread-state types, copied from v1 threadState.ts:6-19 (history kept opaque: GOAT 2 has no v1 history metadata).
// P3-T wp5b: parseCodexFeedbackCommand (threadFeedback.ts:22-29, re-exported by threads.ts:1073), verbatim, for the lifted
// composerSideChatPresentation.ts; v1's feedback upload is not carried (GOAT 2's composer offers no /feedback).
// P5-N: subagentRequest (threadShell.ts:47-76, re-exported by threads.ts:1077), verbatim, for the lifted
// ThreadNotificationCoordinator.logic.ts and its test.
import {
  isPendingApprovalRequest,
  isProviderNativeSubagentThread,
  type OrchestrationV2ThreadProjection,
  type OrchestrationV2ThreadShell,
} from "@goat2/contracts";
import type { PendingSubagentRequest } from "@goat2/client/runtime/state/models";
import type { EnvironmentThreadShell } from "@goat2/client/runtime/state/models";
import type * as Option from "effect/Option";
import { uiText } from "./uiText.ts";

export type EnvironmentThreadStatus = "empty" | "cached" | "synchronizing" | "live" | "deleted";

export interface EnvironmentThreadState {
  readonly data: Option.Option<OrchestrationV2ThreadProjection>;
  readonly status: EnvironmentThreadStatus;
  readonly error: Option.Option<string>;
  readonly history: unknown;
  readonly sequence: number;
}

export function parseCodexFeedbackCommand(text: string): { readonly reason?: string } | null {
  const match = /^\/feedback(?:\s+([\s\S]*))?$/iu.exec(text.trim());
  if (!match) {
    return null;
  }
  const reason = match[1]?.trim();
  return reason ? { reason } : {};
}

// An async question outlives the subagent's run, but once that run ends the
// parent is no longer waiting on the answer, so it stops counting as input.
// The activity run stays set when a follow-up is queued behind a blocked run;
// older servers omit it, so fall back to the latest run's status.
const isChildRunLive = (
  thread: Pick<OrchestrationV2ThreadShell, "activityRunStatus" | "status">,
) =>
  thread.activityRunStatus !== undefined
    ? thread.activityRunStatus !== null
    : thread.status === "preparing" ||
      thread.status === "starting" ||
      thread.status === "running" ||
      thread.status === "waiting";

/** Provider-native
    subagents ask on their parent, so they are skipped. */
export function subagentRequest(thread: OrchestrationV2ThreadShell): PendingSubagentRequest | null {
  const request = thread.pendingRuntimeRequest;
  if (
    request === null ||
    request.kind === "auth_refresh" ||
    thread.lineage.relationshipToParent !== "subagent" ||
    isProviderNativeSubagentThread(thread) ||
    (request.userOnly !== true && !isChildRunLive(thread))
  ) {
    return null;
  }
  return isPendingApprovalRequest(request) ? "approval" : "user_input";
}

// Lifted verbatim from v1 packages/client-runtime/src/state/threadShell.ts:104-112 @916b5ccc1b2
// (re-exported by threads.ts) for ThreadActivityBanners.childInputBannerItem.
export function childThreadInputsTitle(
  children: ReadonlyArray<Pick<EnvironmentThreadShell, "hasPendingApprovals">>,
): string {
  const approvals = children.filter((child) => child.hasPendingApprovals).length;
  const count = children.length;
  if (approvals === 0) return uiText(count === 1 ? "appError.subagentInputOne" : "appError.subagentInputOther", { count });
  if (approvals === count) return uiText(count === 1 ? "appError.subagentApprovalOne" : "appError.subagentApprovalOther", { count });
  return uiText("appError.subagentYouOther", { count });
}
