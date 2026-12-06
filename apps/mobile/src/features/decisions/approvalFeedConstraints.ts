import type {
  DecisionFeed,
  DecisionItem as DurableDecision,
  ProviderApprovalDecision,
  ProviderApprovalOption,
} from "@goat/contracts";

import { decodeRemoteMachineThreadId } from "../../../../../packages/v1/client-runtime/src/goat2/remoteThreadIdentity";
import type { PendingApproval } from "../../lib/threadActivity";

const VALID_APPROVAL_DECISIONS = new Set<ProviderApprovalDecision>([
  "accept",
  "acceptForSession",
  "decline",
  "cancel",
]);

function isApprovalDecision(value: string): value is ProviderApprovalDecision {
  return VALID_APPROVAL_DECISIONS.has(value as ProviderApprovalDecision);
}

function feedItemMatchesApproval(
  feedItem: DurableDecision,
  approval: PendingApproval,
  threadId: string,
): boolean {
  const pending = feedItem.pending;
  if (pending === undefined || pending.requestId !== approval.requestId) {
    return false;
  }
  const feedHost = feedItem.from.host?.trim();
  const decoded = decodeRemoteMachineThreadId(threadId);
  if (decoded !== null) {
    return decoded.threadId === pending.threadId && feedHost === decoded.nodeId;
  }
  return pending.threadId === threadId && (feedHost === undefined || feedHost.length === 0);
}

function isSigninOptionSet(options: ReadonlyArray<ProviderApprovalOption>): boolean {
  return (
    options.length === 2 &&
    options[0]?.decision === "accept" &&
    options[0]?.label === "Continue" &&
    options[1]?.decision === "cancel" &&
    options[1]?.label === "Cancel"
  );
}

function sameApprovalOptions(
  left: ReadonlyArray<ProviderApprovalOption> | undefined,
  right: ReadonlyArray<ProviderApprovalOption> | undefined,
): boolean {
  if (left === right) return true;
  if (left === undefined || right === undefined || left.length !== right.length) return false;
  return left.every(
    (item, index) =>
      item.decision === right[index]?.decision &&
      item.label === right[index]?.label &&
      item.warning === right[index]?.warning,
  );
}

/**
 * Propagates `SubscribeInbox` (`DecisionFeed`) approval constraints (such as single-call
 * `codeCellApproval` stripping `acceptForSession` and `RequestKind::Signin` Continue/Cancel
 * options) onto a mobile `PendingApproval` so Decisions Inbox cards never expose forbidden
 * choices even before thread log projection hydrates.
 */
export function constrainApprovalWithFeed(
  approval: PendingApproval,
  threadId: string,
  feed: DecisionFeed | null | undefined,
): PendingApproval {
  if (!feed || feed.items.length === 0) return approval;
  const matched = feed.items.find((item) => feedItemMatchesApproval(item, approval, threadId));
  if (matched === undefined || matched.options.length === 0) return approval;

  const feedOptions: Array<ProviderApprovalOption> = [];
  for (const option of matched.options) {
    if (!isApprovalDecision(option.id)) continue;
    feedOptions.push({ decision: option.id, label: option.label });
  }
  if (feedOptions.length === 0) return approval;

  const feedAllowsSession = feedOptions.some((option) => option.decision === "acceptForSession");
  const isSignin = isSigninOptionSet(feedOptions);
  const existingOptions = approval.options;

  let nextOptions: ReadonlyArray<ProviderApprovalOption> | undefined = existingOptions;
  if (isSignin) {
    nextOptions = feedOptions;
  } else if (existingOptions === undefined || existingOptions.length === 0) {
    nextOptions = feedOptions;
  } else if (!feedAllowsSession) {
    const filtered = existingOptions.filter((option) => option.decision !== "acceptForSession");
    nextOptions = filtered.length > 0 ? filtered : feedOptions;
  }

  const nextAppName = isSignin && !approval.appName ? "Sign in" : approval.appName;
  if (sameApprovalOptions(approval.options, nextOptions) && nextAppName === approval.appName) {
    return approval;
  }
  return {
    ...approval,
    ...(nextAppName !== undefined ? { appName: nextAppName } : {}),
    ...(nextOptions !== undefined ? { options: nextOptions } : {}),
  };
}
