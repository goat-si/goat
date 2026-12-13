import {
  sourceControlClients,
  type ChangeRequestTerminology,
} from "@goat2/client-runtime/source-control-clients";
import type {
  PullRequestAction,
  PullRequestDetail,
  PullRequestMergeMethod,
  SourceControlProviderKind,
} from "@goat2/contracts";
import type { AppSymbolName } from "../../components/ui/AppSymbol";
import { localizeMergeMethod } from "../../components/ui/statusLabels";
import { fallbackTranslate, type SafeGTFn } from "../../i18n/safeGT";
import { PullRequestGlyph } from "./pullRequestGlyphs";

type ActionDetail = Pick<
  PullRequestDetail,
  "state" | "isDraft" | "mergeability" | "autoMergeEnabled" | "workflowApprovalsRequired"
> & {
  readonly capabilities: Pick<
    PullRequestDetail["capabilities"],
    "actions" | "mergeMethods" | "updateMethods" | "deleteBranch"
  >;
  readonly viewerPermissions: Pick<
    PullRequestDetail["viewerPermissions"],
    "actions" | "updateMethods"
  >;
  readonly mergeCapabilities: PullRequestDetail["mergeCapabilities"];
};

export const MERGE_METHODS = {
  squash: { title: "Squash and merge", description: "Combine the commits into one commit." },
  merge: {
    title: "Create a merge commit",
    description: "Keep the commits and add a merge commit.",
  },
  rebase: { title: "Rebase and merge", description: "Add the commits without a merge commit." },
  "fast-forward": {
    title: "Fast-forward merge",
    description: "Add the commits as they are. Needs the branch to contain the base.",
  },
} as const satisfies Record<PullRequestMergeMethod, { title: string; description: string }>;

export function mergeMethodTitle(
  method: PullRequestMergeMethod,
  gt: SafeGTFn = fallbackTranslate,
): string {
  switch (method) {
    case "squash":
      return gt("Squash and merge");
    case "merge":
      return gt("Create a merge commit");
    case "rebase":
      return gt("Rebase and merge");
    case "fast-forward":
      return gt("Fast-forward merge");
  }
}

export function pullRequestActionLabel(
  action: PullRequestAction,
  terminology: ChangeRequestTerminology,
  gt: SafeGTFn = fallbackTranslate,
): string {
  const isMergeRequest = terminology.singular === "merge request";
  switch (action) {
    case "merge":
      return isMergeRequest ? gt("Merge merge request") : gt("Merge pull request");
    case "ready":
      return gt("Mark ready for review");
    case "draft":
      return gt("Convert to draft");
    case "close":
      return isMergeRequest ? gt("Close merge request") : gt("Close pull request");
    case "reopen":
      return isMergeRequest ? gt("Reopen merge request") : gt("Reopen pull request");
    case "update-branch":
      return gt("Update branch");
    case "enable-auto-merge":
      return gt("Enable auto-merge");
    case "disable-auto-merge":
      return gt("Disable auto-merge");
    case "revert":
      return isMergeRequest ? gt("Create revert merge request") : gt("Create revert pull request");
    case "delete-branch":
      return gt("Delete branch");
    case "approve-workflows":
      return gt("Approve workflows");
  }
}

export const PR_ACTION_ICONS = {
  merge: PullRequestGlyph.merged,
  ready: "checkmark.circle",
  draft: "pencil",
  close: "xmark",
  reopen: "arrow.clockwise",
  "update-branch": "arrow.up.circle",
  "enable-auto-merge": "clock",
  "disable-auto-merge": "xmark",
  revert: "arrow.uturn.backward",
  "delete-branch": "trash",
  "approve-workflows": "checkmark",
} as const satisfies Record<PullRequestAction, AppSymbolName>;

export function canExecuteImmediateMerge(
  pr: Pick<PullRequestDetail, "autoMergeEnabled">,
  canMerge: boolean,
) {
  return canMerge && pr.autoMergeEnabled !== true;
}

export function mergeControlStatus(
  pr: Pick<PullRequestDetail, "state" | "isDraft" | "mergeability" | "autoMergeEnabled"> &
    Partial<Pick<PullRequestDetail, "autoMergeMethod">>,
  actionAvailable: boolean,
  checkingStack: boolean,
  busy: boolean,
  terminology: ChangeRequestTerminology,
  gt: SafeGTFn = fallbackTranslate,
): {
  label: string;
  icon: AppSymbolName;
  final?: boolean;
  action?: "ready" | "reopen";
  autoMergePending?: boolean;
} | null {
  const action =
    pr.state === "closed" ? "reopen" : pr.state === "open" && pr.isDraft ? "ready" : null;
  if (action && actionAvailable)
    return {
      label: pullRequestActionLabel(action, terminology, gt),
      icon: PR_ACTION_ICONS[action],
      final: action === "reopen",
      action,
    };
  if (pr.state === "merged")
    return { label: gt("Merged"), icon: PullRequestGlyph.merged, final: true };
  if (pr.state === "closed")
    return { label: gt("Closed"), icon: PullRequestGlyph.closed, final: true };
  if (pr.isDraft) return { label: gt("Draft"), icon: PullRequestGlyph.draft };
  if (pr.mergeability === "conflicting")
    return { label: gt("Resolve conflicts to merge"), icon: PullRequestGlyph.conflicting };
  if (pr.autoMergeEnabled)
    return {
      label: pr.autoMergeMethod
        ? gt("Auto-merge pending ({method})", {
            method: localizeMergeMethod(pr.autoMergeMethod, gt),
          })
        : gt("Auto-merge pending"),
      icon: "clock",
      autoMergePending: true,
    };
  return checkingStack && !busy
    ? { label: gt("Checking stack…"), icon: PullRequestGlyph.merged }
    : null;
}

export const ALL_PR_ACTIONS: readonly PullRequestAction[] = [
  "merge",
  "ready",
  "draft",
  "update-branch",
  "enable-auto-merge",
  "disable-auto-merge",
  "approve-workflows",
  "close",
  "reopen",
  "revert",
  "delete-branch",
];

export function allowedMergeMethods(pr: ActionDetail) {
  return pr.capabilities.mergeMethods.filter((method) => pr.mergeCapabilities[method]);
}

export function resolveMergeMethod(
  pr: ActionDetail,
  selected: PullRequestMergeMethod | null,
  projectDefault: PullRequestMergeMethod | null,
  lastUsed: PullRequestMergeMethod | undefined,
) {
  const methods = allowedMergeMethods(pr);
  return (
    [selected, projectDefault, lastUsed, "squash" as const].find(
      (method) => method != null && methods.includes(method),
    ) ?? methods[0]
  );
}

export function allowedUpdateMethods(pr: ActionDetail) {
  return (pr.capabilities.updateMethods ?? []).filter((method) =>
    pr.viewerPermissions.updateMethods?.includes(method),
  );
}

export function canPerformPullRequestAction(pr: ActionDetail, action: PullRequestAction) {
  if (!pr.capabilities.actions.includes(action) || !pr.viewerPermissions.actions.includes(action))
    return false;
  if (action === "reopen") return pr.state === "closed";
  if (action === "revert") return pr.state === "merged";
  if (action === "delete-branch")
    return pr.state !== "open" && pr.capabilities.deleteBranch === true;
  if (pr.state !== "open") return false;
  switch (action) {
    case "update-branch":
      return allowedUpdateMethods(pr).length > 0;
    case "approve-workflows":
      return (pr.workflowApprovalsRequired ?? 0) > 0;
    case "ready":
      return pr.isDraft;
    case "draft":
      return !pr.isDraft;
    case "merge":
      return !pr.isDraft && pr.mergeability !== "conflicting" && allowedMergeMethods(pr).length > 0;
    case "enable-auto-merge":
      return !pr.isDraft && pr.autoMergeEnabled === false && allowedMergeMethods(pr).length > 0;
    case "disable-auto-merge":
      return pr.autoMergeEnabled === true;
    default:
      return true;
  }
}

export function pullRequestStateAction(
  pr: ActionDetail | null,
  canWrite: boolean,
  busy: boolean,
): "close" | "reopen" | null {
  if (!pr || !canWrite || busy) return null;
  if (canPerformPullRequestAction(pr, "close")) return "close";
  return canPerformPullRequestAction(pr, "reopen") ? "reopen" : null;
}

export function mergeUnavailableReason(
  pr: ActionDetail,
  connectionAllowsWrites: boolean,
  terminology: ChangeRequestTerminology,
  gt: SafeGTFn = fallbackTranslate,
) {
  const isMergeRequest = terminology.singular === "merge request";
  if (pr.state === "merged")
    return isMergeRequest
      ? gt("This merge request has been merged.")
      : gt("This pull request has been merged.");
  if (pr.state === "closed")
    return isMergeRequest
      ? gt("Reopen this merge request before merging.")
      : gt("Reopen this pull request before merging.");
  if (!connectionAllowsWrites) return gt("This environment connection is read-only.");
  if (!pr.capabilities.actions.includes("merge"))
    return gt("This provider does not support merging here.");
  if (!pr.viewerPermissions.actions.includes("merge"))
    return isMergeRequest
      ? gt("Your account cannot merge this merge request.")
      : gt("Your account cannot merge this pull request.");
  if (pr.isDraft) return gt("Mark this draft ready for review before merging.");
  if (pr.mergeability === "conflicting")
    return gt("Resolve the branch conflicts before merging.");
  if (!allowedMergeMethods(pr).length)
    return gt("This repository has no available merge methods.");
  return null;
}

export function mergeSummary(
  pr: ActionDetail & Pick<PullRequestDetail, "autoMergeMethod">,
  connectionAllowsWrites: boolean,
  terminology: ChangeRequestTerminology,
  gt: SafeGTFn = fallbackTranslate,
) {
  if (pr.state === "merged") return gt("Merged");
  if (pr.state === "closed") return gt("Closed");
  if (pr.isDraft) return gt("Draft");
  if (pr.mergeability === "conflicting") return gt("Has conflicts");
  if (!connectionAllowsWrites) return gt("Read-only connection");
  const allowed = allowedMergeMethods(pr);
  const method = pr.autoMergeMethod ?? (allowed.includes("squash") ? "squash" : allowed[0]);
  const methodLabel = method ? localizeMergeMethod(method, gt) : gt("Merge");
  if (pr.autoMergeEnabled)
    return gt("{method} · auto-merge on", { method: methodLabel });
  if (mergeUnavailableReason(pr, connectionAllowsWrites, terminology, gt))
    return gt("Unavailable");
  return pr.autoMergeEnabled === false
    ? gt("{method} · auto-merge off", { method: methodLabel })
    : methodLabel;
}

export const openOnProviderLabel = (
  provider: SourceControlProviderKind,
  gt: SafeGTFn = fallbackTranslate,
) => gt("Open on {provider}", { provider: sourceControlClients.get(provider).label });
