import { EnvironmentId, ThreadId } from "@goat/contracts";
import { formatDiffCount } from "@goat/client-runtime/diff-count";
import type { PullRequestSummary } from "@goat2/contracts-rs";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import {
  CloudUploadIcon,
  FileDiffIcon,
  GitCommitIcon,
  GitPullRequestArrowIcon,
} from "../../../components/solar";
import { ThreadDetailsControl } from "../../../components/chat/ThreadDetailsControl";
import {
  THREAD_DETAILS_PANEL_ICON_CLASS,
  THREAD_DETAILS_PANEL_LABEL_CLASS,
} from "../../../components/chat/threadDetailsPanelStyles";
import { Spinner } from "../../../components/ui/spinner";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../../../components/ui/tooltip";
import { cn } from "../../../lib/utils";
import type { GitActionIconName, GitQuickAction } from "./gitActions.logic.ts";

export function ActionIcon({
  icon,
  className,
}: {
  readonly icon: GitActionIconName;
  readonly className?: string | undefined;
}) {
  const cls = cn("size-3.5 shrink-0", className);
  if (icon === "push") return <CloudUploadIcon aria-hidden className={cls} />;
  if (icon === "pr") return <GitPullRequestArrowIcon aria-hidden className={cls} />;
  return <GitCommitIcon aria-hidden className={cls} />;
}

export function QuickActionIcon({
  quickAction,
  isRunning,
  className,
}: {
  readonly quickAction: GitQuickAction;
  readonly isRunning: boolean;
  readonly className?: string | undefined;
}) {
  const cls = cn("size-3.5 shrink-0", className);
  if (isRunning) return <Spinner aria-hidden className={cls} />;
  if (quickAction.action === "push" || quickAction.action === "commit_push") {
    return <CloudUploadIcon aria-hidden className={cls} />;
  }
  if (quickAction.action === "create_pr" || quickAction.action === "commit_push_pr") {
    return <GitPullRequestArrowIcon aria-hidden className={cls} />;
  }
  return <GitCommitIcon aria-hidden className={cls} />;
}

export function ChangesAction({
  insertions,
  deletions,
  isPanel,
  onOpenChanges,
}: {
  readonly insertions: number;
  readonly deletions: number;
  readonly isPanel: boolean;
  readonly onOpenChanges?: (() => void) | undefined;
}) {
  const plusLabel = `+${formatDiffCount(insertions)}`;
  const minusLabel = `-${formatDiffCount(deletions)}`;
  if (isPanel) {
    return (
      <ThreadDetailsControl
        type="button"
        variant="ghost"
        size="sm"
        part="row"
        panel
        data-changes-action=""
        disabled={!onOpenChanges}
        onClick={onOpenChanges}
      >
        <FileDiffIcon className={THREAD_DETAILS_PANEL_ICON_CLASS} aria-hidden />
        <span className={cn("flex-1 text-left", THREAD_DETAILS_PANEL_LABEL_CLASS)}>
          Changes (Uncommitted)
        </span>
        <span className="flex items-center gap-1.5 font-mono text-xs tabular-nums">
          <span className={insertions ? "text-diff-addition-foreground" : "text-muted-foreground"}>
            {plusLabel}
          </span>
          <span className={deletions ? "text-diff-deletion-foreground" : "text-muted-foreground"}>
            {minusLabel}
          </span>
        </span>
      </ThreadDetailsControl>
    );
  }
  return (
    <Tooltip>
      <TooltipTrigger
        render={
          <ThreadDetailsControl
            type="button"
            variant="outline"
            size="xs"
            panel={false}
            data-toolbar-control=""
            data-changes-action=""
            aria-label={`Open changes (${plusLabel} ${minusLabel})`}
            disabled={!onOpenChanges}
            onClick={onOpenChanges}
          />
        }
      >
        <FileDiffIcon className="size-3.5 shrink-0 text-muted-foreground" aria-hidden />
        <span className="flex items-center gap-1 font-mono text-xs tabular-nums">
          <span className={insertions ? "text-diff-addition-foreground" : "text-muted-foreground"}>
            {plusLabel}
          </span>
          <span className={deletions ? "text-diff-deletion-foreground" : "text-muted-foreground"}>
            {minusLabel}
          </span>
        </span>
      </TooltipTrigger>
      <TooltipPopup side="bottom">Changes (Uncommitted)</TooltipPopup>
    </Tooltip>
  );
}

export function toScopedThreadRef(
  draftId: string | undefined,
  ref: { readonly environmentId?: string; readonly threadId: string } | null | undefined,
) {
  if (draftId || !ref) return null;
  return {
    environmentId: ref.environmentId ? EnvironmentId.make(ref.environmentId) : GOAT2_ENVIRONMENT_ID,
    threadId: ThreadId.make(ref.threadId),
  };
}

export function isBranchToolbarShowingPr(input: {
  readonly draftId?: string | undefined;
  readonly draftBranch: string | null;
  readonly refName: string | null;
  readonly serverThread:
    | {
        readonly branch: string | null;
        readonly pullRequests?: ReadonlyArray<unknown> | undefined;
        readonly linkedPullRequest?: unknown;
      }
    | null
    | undefined;
}): boolean {
  if (input.draftId) {
    return input.draftBranch !== null && input.draftBranch === input.refName;
  }
  const thread = input.serverThread;
  if (!thread) return false;
  return (
    (thread.branch !== null && thread.branch === input.refName) ||
    (thread.pullRequests?.length ?? 0) > 0 ||
    thread.linkedPullRequest != null
  );
}

export function GitBranchPrRow({
  pr,
  prLoading,
  branchToolbarShowsPr,
  onOpenPullRequest,
}: {
  readonly pr: PullRequestSummary | null;
  readonly prLoading: boolean;
  readonly branchToolbarShowsPr: boolean;
  readonly onOpenPullRequest?: ((pr: PullRequestSummary) => void) | undefined;
}) {
  if (prLoading && !pr) {
    return (
      <div
        role="status"
        data-git-pr-row=""
        data-git-pr-loading=""
        className="mx-2 my-1 flex items-center gap-2 text-xs text-muted-foreground"
      >
        <Spinner aria-hidden className="size-3 shrink-0" />
        <span>Loading pull request...</span>
      </div>
    );
  }
  if (!pr || pr.state !== "open" || branchToolbarShowsPr) {
    return null;
  }
  const label = `#${pr.number}${pr.title.trim() ? `: ${pr.title.trim()}` : ""}`;
  return (
    <ThreadDetailsControl
      type="button"
      variant="ghost"
      size="sm"
      part="row"
      panel
      data-git-pr-row=""
      aria-label={pr.url || `Open pull request #${pr.number}`}
      onClick={() => {
        if (onOpenPullRequest) {
          onOpenPullRequest(pr);
          return;
        }
        if (pr.url && typeof window !== "undefined") {
          window.open(pr.url, "_blank", "noopener,noreferrer");
        }
      }}
    >
      <GitPullRequestArrowIcon className={THREAD_DETAILS_PANEL_ICON_CLASS} aria-hidden />
      <span className={cn("flex-1 truncate text-left", THREAD_DETAILS_PANEL_LABEL_CLASS)}>
        {label}
      </span>
    </ThreadDetailsControl>
  );
}
