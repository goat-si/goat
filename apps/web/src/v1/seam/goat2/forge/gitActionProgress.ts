import { webT } from "../../../../i18n/index";
// Adapted from GOAT 1 `packages/client-runtime/src/state/vcsAction.ts:320-393` @ 9a305e95e5b.
import type { GitActionProgressEvent, GitActionResult, PullRequestSummary } from "@goat2/contracts-rs";

export interface LiveGitActionProgressState {
  readonly scope: string;
  readonly currentLabel: string | null;
  readonly currentPhaseLabel: string | null;
  readonly hookName: string | null;
  readonly lastOutputLine: string | null;
  readonly phaseStartedAtMs: number;
  readonly hookStartedAtMs: number | null;
}

export function startGitActionProgressState(
  scope: string,
  nowMs = Date.now(),
): LiveGitActionProgressState {
  return {
    scope,
    currentLabel: null,
    currentPhaseLabel: null,
    hookName: null,
    lastOutputLine: null,
    phaseStartedAtMs: nowMs,
    hookStartedAtMs: null,
  };
}

export function applyGitActionProgressEvent(
  current: LiveGitActionProgressState,
  event: GitActionProgressEvent,
  nowMs = Date.now(),
): LiveGitActionProgressState {
  switch (event.kind) {
    case "action_started":
      return {
        ...current,
        phaseStartedAtMs: nowMs,
        hookStartedAtMs: null,
        hookName: null,
        lastOutputLine: null,
      };
    case "phase_started":
      return {
        ...current,
        currentLabel: event.label,
        currentPhaseLabel: event.label,
        phaseStartedAtMs: nowMs,
        hookStartedAtMs: null,
        hookName: null,
        lastOutputLine: null,
      };
    case "hook_started":
      return {
        ...current,
        currentLabel: webT("forge.hookRunning", { hook: event.hookName }),
        hookName: event.hookName,
        hookStartedAtMs: nowMs,
        lastOutputLine: null,
      };
    case "hook_output":
      return {
        ...current,
        lastOutputLine: event.text,
      };
    case "hook_finished":
      return {
        ...current,
        currentLabel: current.currentPhaseLabel,
        hookName: null,
        hookStartedAtMs: null,
        lastOutputLine: null,
      };
  }
}

export interface GitActionOutcomeCopy {
  readonly title: string;
  readonly description: string | null;
  readonly openPullRequest?: PullRequestSummary;
}

export function resolveGitActionOutcomeCopy(
  result: GitActionResult,
  shortLabel: string,
): GitActionOutcomeCopy {
  if (result.pr.summary) {
    return {
      title:
        result.pr.status === "opened_existing"
          ? webT("forge.openedExisting", { kind: shortLabel, number: result.pr.summary.number })
          : webT("forge.openedNumber", { kind: shortLabel, number: result.pr.summary.number }),
      description: result.pr.summary.title,
      openPullRequest: result.pr.summary,
    };
  }
  if (result.pr.status === "created" || result.pr.status === "opened_existing") {
    return {
      title:
        result.pr.number !== undefined
          ? webT("forge.openedNumber", { kind: shortLabel, number: result.pr.number })
          : webT("forge.openedKind", { kind: shortLabel }),
      description: result.pr.title ?? null,
    };
  }
  if (result.push.status === "pushed") {
    return {
      title: result.push.branch ? webT("forge.pushedBranch", { branch: result.push.branch }) : webT("forge.pushedCommits"),
      description: null,
    };
  }
  if (result.commit.status === "created") {
    return {
      title: webT("forge.changesCommitted"),
      description: result.commit.subject ?? null,
    };
  }
  return { title: webT("forge.actionCompleted"), description: null };
}
