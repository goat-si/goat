// Lifted from GOAT 1 `apps/web/src/components/GitActionsControl.logic.ts` @ 916b5ccc1b2
// (lines 37-52, 123-191, 216-420, 602-662). Bound directly to `@goat2/contracts-rs`
// `GitStatusResult` and `GitStackedAction`.
import type { GitStackedAction, GitStatusResult } from "@goat2/contracts-rs";

export type GitActionIconName = "commit" | "push" | "pr";
export type GitDialogAction = "commit" | "push" | "create_pr";
export type DefaultBranchConfirmableAction = "push" | "commit_push" | "create_pr" | "commit_push_pr";

export interface GitActionMenuItem {
  readonly id: "commit" | "push" | "pr";
  readonly label: string;
  readonly disabled: boolean;
  readonly icon: GitActionIconName;
  readonly kind: "open_dialog";
  readonly dialogAction: GitDialogAction;
}

export interface GitQuickAction {
  readonly label: string;
  readonly disabled: boolean;
  readonly kind: "run_action" | "show_hint" | "run_pull";
  readonly action?: GitStackedAction;
  readonly hint?: string;
}

export interface DefaultBranchActionDialogCopy {
  readonly title: string;
  readonly description: string;
  readonly continueLabel: string;
}

export const COMMIT_DIALOG_TITLE = "Commit changes";
export const COMMIT_DIALOG_DESCRIPTION =
  "Review and confirm your commit. Leave the message blank to auto-generate one.";

export function resolveChangeRequestHost(status: GitStatusResult | null | undefined): string | null {
  return (
    status?.pr?.host ??
    status?.sourceControlProvider?.kind ??
    status?.sourceControlProvider?.baseUrl ??
    null
  );
}

export function changeRequestShortLabel(host?: string | null): string {
  return host?.toLowerCase().includes("gitlab") ? "MR" : "PR";
}

export function changeRequestSingular(host?: string | null): string {
  return host?.toLowerCase().includes("gitlab") ? "merge request" : "pull request";
}

/** v1 GitActionsControl.logic.ts:123-191 @ 916b5ccc1b2 */
export function buildGitActionMenuItems(
  gitStatus: GitStatusResult | null,
  isBusy: boolean,
  hasPrimaryRemote = true,
): GitActionMenuItem[] {
  if (!gitStatus) return [];
  const shortLabel = changeRequestShortLabel(resolveChangeRequestHost(gitStatus));

  const hasBranch = gitStatus.refName !== null;
  const hasChanges = gitStatus.hasWorkingTreeChanges;
  const hasOpenPr = gitStatus.pr?.state === "open";
  const isBehind = gitStatus.behindCount > 0;
  const hasDefaultBranchDelta = Math.max(gitStatus.aheadOfDefaultCount, gitStatus.aheadCount) > 0;
  const canPushWithoutUpstream = hasPrimaryRemote && !gitStatus.hasUpstream;
  const canCommit = !isBusy && hasChanges;
  const canPush =
    !isBusy &&
    hasBranch &&
    !isBehind &&
    gitStatus.aheadCount > 0 &&
    (gitStatus.hasUpstream || canPushWithoutUpstream);
  const canCreatePr =
    !isBusy &&
    hasBranch &&
    !hasOpenPr &&
    hasDefaultBranchDelta &&
    !isBehind &&
    (gitStatus.hasUpstream || canPushWithoutUpstream);

  const commitItem: GitActionMenuItem = {
    id: "commit",
    label: "Commit",
    disabled: !canCommit,
    icon: "commit",
    kind: "open_dialog",
    dialogAction: "commit",
  };

  if (!hasPrimaryRemote) {
    return [commitItem];
  }

  const pushItem: GitActionMenuItem = {
    id: "push",
    label: "Push",
    disabled: !canPush,
    icon: "push",
    kind: "open_dialog",
    dialogAction: "push",
  };

  if (hasOpenPr) {
    return [commitItem, pushItem];
  }

  return [
    commitItem,
    pushItem,
    {
      id: "pr",
      label: `Create ${shortLabel}`,
      disabled: !canCreatePr,
      icon: "pr",
      kind: "open_dialog",
      dialogAction: "create_pr",
    },
  ];
}

/** v1 GitActionsControl.logic.ts:216-366 @ 916b5ccc1b2; pull requires host capability. */
export function resolveGitQuickAction(
  gitStatus: GitStatusResult | null,
  isBusy: boolean,
  isDefaultRef = false,
  hasPrimaryRemote = true,
  gitPullSupported = false,
): GitQuickAction {
  if (isBusy) {
    return { label: "Commit", disabled: true, kind: "show_hint", hint: "Git action in progress." };
  }

  if (!gitStatus) {
    return {
      label: "Commit",
      disabled: true,
      kind: "show_hint",
      hint: "Git status is unavailable.",
    };
  }

  const hasBranch = gitStatus.refName !== null;
  const hasChanges = gitStatus.hasWorkingTreeChanges;
  const hasOpenPr = gitStatus.pr?.state === "open";
  const isAhead = gitStatus.aheadCount > 0;
  const hasDefaultBranchDelta = Math.max(gitStatus.aheadOfDefaultCount, gitStatus.aheadCount) > 0;
  const isBehind = gitStatus.behindCount > 0;
  const isDiverged = isAhead && isBehind;
  const shortLabel = changeRequestShortLabel(resolveChangeRequestHost(gitStatus));
  const singular = changeRequestSingular(resolveChangeRequestHost(gitStatus));

  if (!hasBranch) {
    return {
      label: "Commit",
      disabled: true,
      kind: "show_hint",
      hint: `Create and checkout a ref before pushing or opening a ${singular}.`,
    };
  }

  if (hasChanges) {
    if (isBehind || (!gitStatus.hasUpstream && !hasPrimaryRemote)) {
      return { label: "Commit", disabled: false, kind: "run_action", action: "commit" };
    }
    if (hasOpenPr || isDefaultRef) {
      return { label: "Commit & push", disabled: false, kind: "run_action", action: "commit_push" };
    }
    return {
      label: `Commit, push & ${shortLabel}`,
      disabled: false,
      kind: "run_action",
      action: "commit_push_pr",
    };
  }

  if (!gitStatus.hasUpstream) {
    if (!hasPrimaryRemote) {
      return {
        label: "Push",
        disabled: true,
        kind: "show_hint",
        hint: 'Add an "origin" remote before pushing.',
      };
    }
    if (!isAhead) {
      if (hasOpenPr) {
        return {
          label: "Commit",
          disabled: true,
          kind: "show_hint",
          hint: "Branch is up to date. No action needed.",
        };
      }
      return {
        label: "Push",
        disabled: true,
        kind: "show_hint",
        hint: "No local commits to push.",
      };
    }
    if (hasOpenPr || isDefaultRef) {
      return { label: "Push", disabled: false, kind: "run_action", action: "push" };
    }
    return {
      label: `Push & create ${shortLabel}`,
      disabled: false,
      kind: "run_action",
      action: "create_pr",
    };
  }

  if (isDiverged) {
    return {
      label: "Sync ref",
      disabled: true,
      kind: "show_hint",
      hint: "Branch has diverged from upstream. Rebase/merge first.",
    };
  }

  if (isBehind) {
    // v1 GitActionsControl.logic.ts:216-366 @ 064e2b2814d uses run_pull here.
    if (gitPullSupported) return { label: "Pull", disabled: false, kind: "run_pull" };
    // Hosts that do not advertise git_pull cannot service the command.
    return {
      label: "Pull",
      disabled: true,
      kind: "show_hint",
      hint: "Branch is behind upstream. Pull or rebase in a terminal first.",
    };
  }

  if (isAhead) {
    if (hasOpenPr || isDefaultRef) {
      return { label: "Push", disabled: false, kind: "run_action", action: "push" };
    }
    return {
      label: `Push & create ${shortLabel}`,
      disabled: false,
      kind: "run_action",
      action: "create_pr",
    };
  }

  if (hasOpenPr && gitStatus.hasUpstream) {
    return {
      label: "Commit",
      disabled: true,
      kind: "show_hint",
      hint: "Branch is up to date. No action needed.",
    };
  }

  if (hasDefaultBranchDelta && !isDefaultRef) {
    return {
      label: `Create ${shortLabel}`,
      disabled: false,
      kind: "run_action",
      action: "create_pr",
    };
  }

  return {
    label: "Commit",
    disabled: true,
    kind: "show_hint",
    hint: "Branch is up to date. No action needed.",
  };
}

/** v1 state/vcs requiresDefaultBranchConfirmation */
export function requiresDefaultBranchConfirmation(
  action: GitStackedAction,
  isDefaultRef: boolean,
): action is DefaultBranchConfirmableAction {
  return isDefaultRef && action !== "commit";
}

/** v1 GitActionsControl.logic.ts:368-405 @ 916b5ccc1b2 */
export function resolveDefaultBranchActionDialogCopy(input: {
  readonly action: DefaultBranchConfirmableAction;
  readonly branchName: string;
  readonly includesCommit: boolean;
  readonly host?: string | null;
}): DefaultBranchActionDialogCopy {
  const shortLabel = changeRequestShortLabel(input.host);
  const singular = changeRequestSingular(input.host);
  const branchLabel = input.branchName;
  const suffix = ` on "${branchLabel}". You can continue on this ref or create a feature ref and run the same action there.`;

  if (input.action === "push" || input.action === "commit_push") {
    if (input.includesCommit) {
      return {
        title: "Commit & push to default ref?",
        description: `This action will commit and push changes${suffix}`,
        continueLabel: `Commit & push to ${branchLabel}`,
      };
    }
    return {
      title: "Push to default ref?",
      description: `This action will push local commits${suffix}`,
      continueLabel: `Push to ${branchLabel}`,
    };
  }

  if (input.includesCommit) {
    return {
      title: `Commit, push & create ${shortLabel} from default ref?`,
      description: `This action will commit, push, and create a ${singular}${suffix}`,
      continueLabel: `Commit, push & create ${shortLabel}`,
    };
  }
  return {
    title: `Push & create ${shortLabel} from default ref?`,
    description: `This action will push local commits and create a ${singular}${suffix}`,
    continueLabel: `Push & create ${shortLabel}`,
  };
}

/** v1 GitActionsControl.logic.ts:408-420 @ 916b5ccc1b2 */
export function resolveFeatureBranchUnavailableReason(input: {
  readonly action: DefaultBranchConfirmableAction;
  readonly branchName: string;
  readonly hasWorkingTreeChanges: boolean;
}): string | null {
  if (!input.hasWorkingTreeChanges) {
    return `There are no changes to commit, so a feature branch can't be named. Create a branch yourself or continue on ${input.branchName}.`;
  }
  if (input.action === "push" || input.action === "create_pr") {
    return `This action doesn't commit your changes, so a feature branch can't be named. Create a branch yourself or continue on ${input.branchName}.`;
  }
  return null;
}

/** v1 GitActionsControl.logic.ts:602-658 @ 916b5ccc1b2 */
export function getGitMenuActionDisabledReason(input: {
  readonly item: GitActionMenuItem;
  readonly gitStatus: GitStatusResult | null;
  readonly isBusy: boolean;
  readonly hasPrimaryRemote: boolean;
}): string | null {
  const { item, gitStatus, isBusy, hasPrimaryRemote } = input;
  if (!item.disabled) return null;
  if (isBusy) return "Git action in progress.";
  if (!gitStatus) return "Git status is unavailable.";
  const hasBranch = gitStatus.refName !== null;
  const hasChanges = gitStatus.hasWorkingTreeChanges;
  const isAhead = gitStatus.aheadCount > 0;
  const isBehind = gitStatus.behindCount > 0;
  const singular = changeRequestSingular(resolveChangeRequestHost(gitStatus));

  if (item.id === "commit") {
    if (!hasChanges) {
      return "Worktree is clean. Make changes before committing.";
    }
    return "Commit is currently unavailable.";
  }

  if (item.id === "push") {
    if (!hasBranch) return "Detached HEAD: check out a branch before pushing.";
    if (isBehind) return "Branch is behind upstream. Pull/rebase before pushing.";
    if (!gitStatus.hasUpstream && !hasPrimaryRemote) {
      return 'Add an "origin" remote before pushing.';
    }
    if (!isAhead) return "No local commits to push.";
    return "Push is currently unavailable.";
  }

  if (!hasBranch) return `Detached HEAD: check out a branch before creating a ${singular}.`;
  if (!gitStatus.hasUpstream && !hasPrimaryRemote) {
    return `Add an "origin" remote before creating a ${singular}.`;
  }
  if (Math.max(gitStatus.aheadOfDefaultCount, gitStatus.aheadCount) <= 0) {
    return `No local commits to include in a ${singular}.`;
  }
  if (isBehind) return `Branch is behind upstream. Pull/rebase before creating a ${singular}.`;
  return `Create ${singular} is currently unavailable.`;
}

/** v1 GitActionsControl.logic.ts:54-58,65,76-121 @ 9a305e95e5b */
export interface GitActionProgressPresentation {
  readonly status: string;
  readonly output: string | null;
  readonly startedAtMs: number | null;
}

export const GIT_ACTION_SUCCESS_VISIBLE_MS = 10_000;

export function resolveGitActionProgressPresentation(input: {
  readonly isRunning: boolean;
  readonly operation: "run_change_request" | "pull" | null;
  readonly currentLabel: string | null;
  readonly lastOutputLine: string | null;
  readonly phaseStartedAtMs: number | null;
  readonly hookStartedAtMs: number | null;
}): GitActionProgressPresentation | null {
  if (
    !input.isRunning ||
    (input.operation !== "run_change_request" && input.operation !== "pull")
  ) {
    return null;
  }

  const currentLabel = input.currentLabel?.trim();
  const output = input.lastOutputLine?.trim();
  const isPull = input.operation === "pull";
  return {
    status:
      currentLabel && currentLabel !== "Running source control action"
        ? currentLabel
        : isPull
          ? "Pulling latest changes..."
          : "Starting source control action...",
    output: !isPull && output ? output : null,
    startedAtMs: isPull
      ? input.phaseStartedAtMs
      : (input.hookStartedAtMs ?? input.phaseStartedAtMs),
  };
}

export function formatGitActionElapsed(startedAtMs: number | null, nowMs: number): string | null {
  if (startedAtMs === null) {
    return null;
  }

  const elapsedSeconds = Math.max(0, Math.floor((nowMs - startedAtMs) / 1_000));
  if (elapsedSeconds < 60) {
    return `${elapsedSeconds}s`;
  }

  const minutes = Math.floor(elapsedSeconds / 60);
  const seconds = elapsedSeconds % 60;
  return `${minutes}m ${seconds}s`;
}
