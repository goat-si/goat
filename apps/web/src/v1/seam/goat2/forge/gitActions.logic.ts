import { getWebLocale, webT } from "../../../../i18n/index";
// Lifted from GOAT 1 `apps/web/src/components/GitActionsControl.logic.ts` @ 916b5ccc1b2
// (lines 37-52, 123-191, 216-420, 602-662). Bound directly to `@goat2/contracts-rs`
// `GitStatusResult` and `GitStackedAction`.
import type { GitStackedAction, GitStatusResult } from "@goat2/contracts-rs";

export type GitActionIconName = "commit" | "push" | "pr";
export type GitDialogAction = "commit" | "push" | "create_pr";
export type DefaultBranchConfirmableAction = "push" | "commit_push" | "create_pr" | "commit_push_pr";

export interface PendingDefaultBranchAction {
  readonly action: DefaultBranchConfirmableAction;
  readonly branchName: string;
  readonly includesCommit: boolean;
  readonly commitMessage?: string;
  readonly filePaths?: ReadonlyArray<string>;
  readonly prDraft?: boolean;
  readonly prTitle?: string;
  readonly prBody?: string;
  readonly prBaseBranch?: string;
  readonly prTargetParent?: boolean;
}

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
  return webT(host?.toLowerCase().includes("gitlab") ? "forge.mrSingular" : "forge.prSingular");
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
    label: webT("settings.developer.commit"),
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
    label: webT("forge.push"),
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
      label: webT("forge.createKind", { kind: shortLabel }),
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
    return { label: webT("settings.developer.commit"), disabled: true, kind: "show_hint", hint: webT("forge.inProgress") };
  }

  if (!gitStatus) {
    return {
      label: webT("settings.developer.commit"),
      disabled: true,
      kind: "show_hint",
      hint: webT("forge.statusUnavailable"),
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
      label: webT("settings.developer.commit"),
      disabled: true,
      kind: "show_hint",
      hint: webT("forge.createRefHint", { kind: singular }),
    };
  }

  if (hasChanges) {
    if (isBehind || (!gitStatus.hasUpstream && !hasPrimaryRemote)) {
      return { label: webT("settings.developer.commit"), disabled: false, kind: "run_action", action: "commit" };
    }
    if (hasOpenPr || isDefaultRef) {
      return { label: webT("forge.commitPush"), disabled: false, kind: "run_action", action: "commit_push" };
    }
    return {
      label: webT("forge.commitPushKind", { kind: shortLabel }),
      disabled: false,
      kind: "run_action",
      action: "commit_push_pr",
    };
  }

  if (!gitStatus.hasUpstream) {
    if (!hasPrimaryRemote) {
      return {
        label: webT("forge.push"),
        disabled: true,
        kind: "show_hint",
        hint: webT("forge.originBeforePush"),
      };
    }
    if (!isAhead) {
      if (hasOpenPr) {
        return {
          label: webT("settings.developer.commit"),
          disabled: true,
          kind: "show_hint",
          hint: webT("forge.branchUpToDate"),
        };
      }
      return {
        label: webT("forge.push"),
        disabled: true,
        kind: "show_hint",
        hint: webT("forge.noLocalCommits"),
      };
    }
    if (hasOpenPr || isDefaultRef) {
      return { label: webT("forge.push"), disabled: false, kind: "run_action", action: "push" };
    }
    return {
      label: webT("forge.pushCreateKind", { kind: shortLabel }),
      disabled: false,
      kind: "run_action",
      action: "create_pr",
    };
  }

  if (isDiverged) {
    return {
      label: webT("forge.syncRef"),
      disabled: true,
      kind: "show_hint",
      hint: webT("forge.diverged"),
    };
  }

  if (isBehind) {
    // v1 GitActionsControl.logic.ts:216-366 @ 064e2b2814d uses run_pull here.
    if (gitPullSupported) return { label: webT("forge.pull"), disabled: false, kind: "run_pull" };
    // Hosts that do not advertise git_pull cannot service the command.
    return {
      label: webT("forge.pull"),
      disabled: true,
      kind: "show_hint",
      hint: webT("forge.behindTerminal"),
    };
  }

  if (isAhead) {
    if (hasOpenPr || isDefaultRef) {
      return { label: webT("forge.push"), disabled: false, kind: "run_action", action: "push" };
    }
    return {
      label: webT("forge.pushCreateKind", { kind: shortLabel }),
      disabled: false,
      kind: "run_action",
      action: "create_pr",
    };
  }

  if (hasOpenPr && gitStatus.hasUpstream) {
    return {
      label: webT("settings.developer.commit"),
      disabled: true,
      kind: "show_hint",
      hint: webT("forge.branchUpToDate"),
    };
  }

  if (hasDefaultBranchDelta && !isDefaultRef) {
    return {
      label: webT("forge.createKind", { kind: shortLabel }),
      disabled: false,
      kind: "run_action",
      action: "create_pr",
    };
  }

  return {
    label: webT("settings.developer.commit"),
    disabled: true,
    kind: "show_hint",
    hint: webT("forge.branchUpToDate"),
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

  if (input.action === "push" || input.action === "commit_push") {
    if (input.includesCommit) {
      return {
        title: webT("forge.commitPushDefault"),
        description: webT("forge.commitPushDefaultHelp", { branch: branchLabel }),
        continueLabel: webT("forge.commitPushTo", { branch: branchLabel }),
      };
    }
    return {
      title: webT("forge.pushDefault"),
      description: webT("forge.pushDefaultHelp", { branch: branchLabel }),
      continueLabel: webT("forge.pushTo", { branch: branchLabel }),
    };
  }

  if (input.includesCommit) {
    return {
      title: webT("forge.commitPushCreateDefault", { kind: shortLabel }),
      description: webT("forge.commitPushCreateDefaultHelp", { kind: singular, branch: branchLabel }),
      continueLabel: webT("forge.commitPushCreate", { kind: shortLabel }),
    };
  }
  return {
    title: webT("forge.pushCreateDefault", { kind: shortLabel }),
    description: webT("forge.pushCreateDefaultHelp", { kind: singular, branch: branchLabel }),
    continueLabel: webT("forge.pushCreateKind", { kind: shortLabel }),
  };
}

/** v1 GitActionsControl.logic.ts:408-420 @ 916b5ccc1b2 */
export function resolveFeatureBranchUnavailableReason(input: {
  readonly action: DefaultBranchConfirmableAction;
  readonly branchName: string;
  readonly hasWorkingTreeChanges: boolean;
}): string | null {
  if (!input.hasWorkingTreeChanges) {
    return webT("forge.featureNoChanges", { branch: input.branchName });
  }
  if (input.action === "push" || input.action === "create_pr") {
    return webT("forge.featureNoCommit", { branch: input.branchName });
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
  if (isBusy) return webT("forge.inProgress");
  if (!gitStatus) return webT("forge.statusUnavailable");
  const hasBranch = gitStatus.refName !== null;
  const hasChanges = gitStatus.hasWorkingTreeChanges;
  const isAhead = gitStatus.aheadCount > 0;
  const isBehind = gitStatus.behindCount > 0;
  const singular = changeRequestSingular(resolveChangeRequestHost(gitStatus));

  if (item.id === "commit") {
    if (!hasChanges) {
      return webT("forge.noChanges");
    }
    return webT("forge.commitUnavailable");
  }

  if (item.id === "push") {
    if (!hasBranch) return webT("forge.detachedPush");
    if (isBehind) return webT("forge.behindPush");
    if (!gitStatus.hasUpstream && !hasPrimaryRemote) {
      return webT("forge.originBeforePush");
    }
    if (!isAhead) return webT("forge.noLocalCommits");
    return webT("forge.pushUnavailable");
  }

  if (!hasBranch) return webT("forge.detachedCreate", { kind: singular });
  if (!gitStatus.hasUpstream && !hasPrimaryRemote) {
    return webT("forge.originBeforeCreate", { kind: singular });
  }
  if (Math.max(gitStatus.aheadOfDefaultCount, gitStatus.aheadCount) <= 0) {
    return webT("forge.noCommitsForKind", { kind: singular });
  }
  if (isBehind) return webT("forge.behindCreate", { kind: singular });
  return webT("forge.createUnavailable", { kind: singular });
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
          ? webT("forge.pulling")
          : webT("forge.startingAction"),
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
  const locale = getWebLocale();
  const secondsFormatter = new Intl.NumberFormat(locale, { style: "unit", unit: "second", unitDisplay: "narrow" });
  if (elapsedSeconds < 60) return secondsFormatter.format(elapsedSeconds);

  const minutes = Math.floor(elapsedSeconds / 60);
  const seconds = elapsedSeconds % 60;
  const minutesFormatter = new Intl.NumberFormat(locale, { style: "unit", unit: "minute", unitDisplay: "narrow" });
  return `${minutesFormatter.format(minutes)} ${secondsFormatter.format(seconds)}`;
}
