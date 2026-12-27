import { useWebT } from "../i18n/index";
import { localizeHostError } from "../i18n/hostErrors.ts";
import { useState } from "react";
import { AuthOrchestrationOperateScope, AuthSourceControlWriteScope, EnvironmentId, ThreadId } from "@goat2/contracts";
import { isAtomCommandInterrupted, squashAtomCommandFailure } from "~/lib/atomCommands.ts";
import { resolvePathLinkTarget } from "@goat2/client/file-links";
import { formatDiffCount } from "@goat2/client/diff-count";
import type { PullRequestChangeBreakdown } from "@goat2/contracts";
import type { GitStatusResult, PullRequestSummary } from "@goat2/contracts-rs";
import { ChangeBreakdownGrid } from "../components/pullRequest/ChangeBreakdownGrid";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { safeHttpUrl } from "../safeHttpUrl.ts";
import { openPullRequestInSystemBrowser, pullRequestCardClickProps } from "./pullRequestExternalClick.ts";
import {
  CloudUploadIcon,
  FileDiffIcon,
  GitCommitIcon,
  GitBranchPlusIcon,
  GitPullRequestArrowIcon,
} from "../components/solar";
import { ThreadDetailsControl } from "../components/chat/ThreadDetailsControl";
import {
  THREAD_DETAILS_PANEL_ICON_CLASS,
  THREAD_DETAILS_PANEL_LABEL_CLASS,
} from "../components/chat/threadDetailsPanelStyles";
import { Button } from "../components/ui/button";
import {
  Dialog,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogPopup,
  DialogTitle,
} from "../components/ui/dialog";
import { Spinner } from "../components/ui/spinner";
import { StartTruncatedPath } from "../components/StartTruncatedPath";
import { stackedThreadToast, toastManager } from "../components/ui/toast";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../components/ui/tooltip";
import { cn } from "../lib/utils";
import { useOpenInPreferredEditor } from "../editorPreferences";
import { useEnvironmentScope } from "../state/session";
import { useRemoteThreadMachine } from "../remote/RemoteSurfaceNotice";
import type {
  DefaultBranchActionDialogCopy,
  GitActionIconName,
  GitQuickAction,
} from "./gitActions.logic.ts";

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
  baseRef = null,
  breakdown = null,
  prLoading = false,
}: {
  readonly insertions: number;
  readonly deletions: number;
  readonly isPanel: boolean;
  readonly onOpenChanges?: (() => void) | undefined;
  /** v1 ChangesLineTotals.baseRef: the ref the counts compare against; null = uncommitted against HEAD. */
  readonly baseRef?: string | null | undefined;
  readonly breakdown?: PullRequestChangeBreakdown | undefined;
  /** Quiet inline PR lookup indicator rendered inside the existing panel row (0px vertical shift). */
  readonly prLoading?: boolean | undefined;
}) {
  const t = useWebT();
  const plusLabel = `+${formatDiffCount(insertions)}`;
  const minusLabel = `-${formatDiffCount(deletions)}`;
  if (isPanel) {
    // v1 ChangesAction.tsx:13-70 @ 916b5ccc1b2: the row names its comparison and explains the totals by kind.
    return (
      <Tooltip>
        <TooltipTrigger
          render={
      <ThreadDetailsControl
        type="button"
        variant="ghost"
        size="sm"
        part="row"
        panel
        data-changes-action=""
        className="h-auto min-h-8 py-1.5"
        disabled={!onOpenChanges}
        onClick={onOpenChanges}
      />
          }
        >
        <FileDiffIcon className={THREAD_DETAILS_PANEL_ICON_CLASS} aria-hidden />
        {/* A long label takes a second line, so the line counts stay inside the card. */}
        <span className={cn("line-clamp-2 min-w-0 flex-1 wrap-anywhere text-left leading-tight whitespace-normal", THREAD_DETAILS_PANEL_LABEL_CLASS)}>
          {baseRef === null ? t("forge.changesUncommitted") : t("forge.changesVs", { ref: baseRef })}
        </span>
        <span className="inline-flex shrink-0 items-center gap-1.5 font-mono text-xs tabular-nums">
          {prLoading ? (
            <Spinner
              data-git-pr-loading=""
              aria-label={t("forge.loadingPullRequest")}
              size="xs"
              tone="muted"
              className="shrink-0"
            />
          ) : null}
          <span className={insertions ? "text-diff-addition-foreground" : "text-muted-foreground"}>
            {plusLabel}
          </span>
          <span className={deletions ? "text-diff-deletion-foreground" : "text-muted-foreground"}>
            {minusLabel}
          </span>
        </span>
        </TooltipTrigger>
        {breakdown && (insertions > 0 || deletions > 0) ? (
          <TooltipPopup key={JSON.stringify(breakdown)} side="bottom">
            <ChangeBreakdownGrid breakdown={breakdown} total={{ additions: insertions, deletions }} />
          </TooltipPopup>
        ) : null}
      </Tooltip>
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
            aria-label={t("forge.openChanges", { added: plusLabel, deleted: minusLabel })}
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
      <TooltipPopup side="bottom">{t("forge.changesUncommitted")}</TooltipPopup>
    </Tooltip>
  );
}

/** v1 GitActionsControl.tsx:733-738,870-872 @ 916b5ccc1b2 (isCleanAndBehind): the menu says why nothing applies. */
export function BehindUpstreamHint({ gitStatus }: { readonly gitStatus: GitStatusResult | null }) {
  const t = useWebT();
  const cleanAndBehind = gitStatus !== null && gitStatus.refName !== null && !gitStatus.hasWorkingTreeChanges &&
    gitStatus.behindCount > 0 && gitStatus.aheadCount === 0;
  return cleanAndBehind ? <p className="px-2 py-1.5 text-xs text-warning">{t("forge.behindUpstream")}</p> : null;
}

/** v1 GitActionsControl.tsx:168-177,704-727,1196-1209 @ 916b5ccc1b2: a commit dialog file opens in the editor at the
 * repository root git reports (the thread may work in a subfolder). GOAT 2: a thread on another machine has no local
 * file to open (remoteOpen.ts treats it as remote-unavailable), so the row stays a label there. */
export function CommitFileOpenButton({ path, rootPath, threadId, excluded }: {
  readonly path: string;
  readonly rootPath: string | null;
  readonly threadId: string | null;
  readonly excluded: boolean;
}) {
  const t = useWebT();
  const remote = useRemoteThreadMachine(threadId) !== null;
  const canOperateThread = useEnvironmentScope(GOAT2_ENVIRONMENT_ID, AuthOrchestrationOperateScope);
  const openInPreferredEditor = useOpenInPreferredEditor(GOAT2_ENVIRONMENT_ID, []);
  const threadRef = toScopedThreadRef(undefined, threadId ? { threadId } : null);
  const threadToastData = threadRef ? { threadRef } : undefined;
  const open = () => {
    if (rootPath === null) {
      toastManager.add({ type: "error", title: t("forge.editorUnavailable"), ...(threadToastData ? { data: threadToastData } : {}) });
      return;
    }
    const target = resolvePathLinkTarget(path, rootPath);
    void (async () => {
      const result = await openInPreferredEditor(target);
      if (result._tag === "Success" || isAtomCommandInterrupted(result)) return;
      const error = squashAtomCommandFailure(result);
      toastManager.add(stackedThreadToast({
        type: "error",
        title: t("forge.openFileFailed"),
        description: error instanceof Error ? localizeHostError(error.message) : t("settings.archived.errorGeneric"),
        ...(threadToastData !== undefined ? { data: threadToastData } : {}),
      }));
    })();
  };
  return (
    <button
      type="button"
      className="flex min-w-0 flex-1 items-center justify-between gap-3 text-left enabled:cursor-pointer"
      disabled={!canOperateThread || rootPath === null || remote}
      aria-label={t("forge.openInEditor", { path })}
      onClick={open}
    >
      <StartTruncatedPath path={path} className={cn("flex-1", excluded && "text-muted-foreground line-through")} />
    </button>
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
  const t = useWebT();
  if (prLoading && !pr) {
    return null;
  }
  if (!pr || pr.state !== "open" || branchToolbarShowsPr) {
    return null;
  }
  const label = `#${pr.number}${pr.title.trim() ? `: ${pr.title.trim()}` : ""}`;
  const safePrUrl = safeHttpUrl(pr.url);
  return (
    <ThreadDetailsControl
      type="button"
      variant="ghost"
      size="sm"
      part="row"
      panel
      data-git-pr-row=""
      aria-label={safePrUrl ?? t("forge.openPullRequest", { number: pr.number })}
      {...pullRequestCardClickProps(pr.url, () => {
        if (onOpenPullRequest) {
          onOpenPullRequest(pr);
          return;
        }
        openPullRequestInSystemBrowser(pr.url);
      })}
    >
      <GitPullRequestArrowIcon className={THREAD_DETAILS_PANEL_ICON_CLASS} aria-hidden />
      <span className={cn("flex-1 truncate text-left", THREAD_DETAILS_PANEL_LABEL_CLASS)}>
        {label}
      </span>
    </ThreadDetailsControl>
  );
}

/** Default-branch safety prompt (v1 GitActionsControl.tsx:1291-1335). */
export function DefaultBranchActionDialog({
  open,
  copy,
  featureBranchUnavailable,
  onClose,
  onContinue,
  onFeatureBranch,
}: {
  readonly open: boolean;
  readonly copy: DefaultBranchActionDialogCopy | null;
  readonly featureBranchUnavailable: string | null;
  readonly onClose: () => void;
  readonly onContinue: () => void;
  readonly onFeatureBranch: () => void;
}) {
  const t = useWebT();
  return (
    <Dialog
      open={open}
      onOpenChange={(nextOpen) => {
        if (!nextOpen) onClose();
      }}
    >
      <DialogPopup className="max-w-xl">
        <DialogHeader>
          <DialogTitle>{copy?.title ?? t("forge.defaultBranchPrompt")}</DialogTitle>
          <DialogDescription>{copy?.description}</DialogDescription>
          {featureBranchUnavailable ? (
            <p className="text-xs text-muted-foreground">{featureBranchUnavailable}</p>
          ) : null}
        </DialogHeader>
        <DialogFooter variant="bare" className="sm:flex-wrap sm:items-center">
          <Button className="w-full sm:mr-auto sm:w-auto" variant="outline" size="sm" onClick={onClose}>
            {t("forge.abort")}
          </Button>
          <Button className="w-full max-w-full sm:w-auto" variant="outline" size="sm" onClick={onContinue}>
            {copy?.continueLabel ?? t("onboarding.action.continue")}
          </Button>
          <Button
            className="w-full max-w-full sm:w-auto"
            size="sm"
            disabled={featureBranchUnavailable !== null}
            onClick={onFeatureBranch}
          >
            {t("forge.checkoutContinue")}
          </Button>
        </DialogFooter>
      </DialogPopup>
    </Dialog>
  );
}

/** v1 GitActionsControl.tsx:759-778,928-941 @ 916b5ccc1b2. */
// Outside the component: React Compiler does not compile try/finally.
async function initializeGit(
  { run, disabled, canWrite, pending, setPending, t }: {
    readonly run: () => Promise<void>; readonly disabled: boolean; readonly canWrite: boolean; readonly pending: boolean;
    readonly setPending: (pending: boolean) => void; readonly t: ReturnType<typeof useWebT>;
  },
) {
  if (pending || disabled || !canWrite) return;
  setPending(true);
  try { await run(); }
  catch (error) { toastManager.add(stackedThreadToast({ type: "error", title: t("forge.initFailed"), description: error instanceof Error ? localizeHostError(error.message) : t("settings.archived.errorGeneric") })); }
  finally { setPending(false); }
}

export function InitializeGitRow({ run, disabled }: { readonly run: () => Promise<void>; readonly disabled: boolean }) {
  const t = useWebT();
  const canWrite = useEnvironmentScope(GOAT2_ENVIRONMENT_ID, AuthSourceControlWriteScope);
  const [pending, setPending] = useState(false);
  const initialize = () => initializeGit({ run, disabled, canWrite, pending, setPending, t });
  return <ThreadDetailsControl size="xs" variant="ghost" part="row" panel disabled={disabled || !canWrite || pending} onClick={() => { void initialize(); }}>
    <GitBranchPlusIcon className="size-3.5" aria-hidden />
    <span className={cn("ml-0.5", THREAD_DETAILS_PANEL_LABEL_CLASS)}>{pending ? t("forge.initializing") : t("forge.initializeGit")}</span>
  </ThreadDetailsControl>;
}
