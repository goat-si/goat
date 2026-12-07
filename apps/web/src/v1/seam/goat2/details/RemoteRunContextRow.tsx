import { useWebT } from "../../../../i18n/index.ts";
// GOAT 2 seam (lane goat2_remote_workspace_identity): the details card's run-context row for a started thread on another
// machine, whose project lives on that machine. It draws v1's locked panel row of RunContextSelector (BranchToolbar.tsx,
// the isLocked branch, @ 916b5ccc1b2) with that machine as the thread's environment, so it reads "Worktree · <machine>"
// as v1 shows a non-primary environment's thread (BranchToolbar.logic.ts resolveWorkspaceChipLabel;
// ThreadDetailsPanel.tsx:166-189). BranchToolbar.tsx stays a verbatim lift (scripts/v1-lift.py): RunContextSelector is
// private there, so its locked markup is drawn here from the same exported parts.
import type { ReactNode } from "react";
import { ComposerContextLabel } from "../../../components/ComposerContextLabel";
import { EnvironmentMachineIcon } from "../../../components/EnvironmentMachineIcon";
import { type EnvMode, type EnvironmentOption } from "../../../components/BranchToolbar.logic";
import { THREAD_DETAILS_PANEL_ICON_CLASS, THREAD_DETAILS_PANEL_LOCKED_ROW_CLASS } from "../../../components/chat/threadDetailsPanelStyles";
import { FolderGitIcon, FolderIcon } from "../../../components/solar";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../../../components/ui/tooltip";
import { cn } from "../../../lib/utils";

export function RemoteRunContextRow(props: {
  readonly environment: EnvironmentOption;
  readonly envMode: EnvMode;
  readonly worktreePath: string | null;
  readonly workspaceRoot: string;
  /** GOAT 2: a quiet trailing action beside the folder icon (Remove worktree), shown on row hover or focus. */
  readonly action?: ReactNode;
  /** GOAT 2: a compact line under the row (the action's error). */
  readonly notice?: ReactNode;
}) {
  const t = useWebT();
  const { environment, envMode, worktreePath } = props;
  const WorkspaceIcon = envMode === "worktree" || worktreePath ? FolderGitIcon : FolderIcon;
  const modeLabel = t(worktreePath ? "details.worktree" : envMode === "worktree" ? "details.newWorktree" : "details.local");
  const workspaceLabel = environment.isPrimary ? modeLabel : `${modeLabel} · ${environment.label}`;
  // v1: a worktree still being made has no path yet and shows its label; otherwise the folder the thread works in.
  const workspacePath = envMode === "worktree" && !worktreePath ? null : (worktreePath ?? props.workspaceRoot);
  return (
    <div className="group/run-context flex w-full flex-col" data-thread-panel-run-context>
      <span
        className={cn(
          "inline-flex h-7 min-w-0 max-w-[48%] flex-initial items-center justify-start gap-1 rounded-md border border-transparent px-1.75 font-normal text-foreground/70 text-xs sm:h-6 dark:text-muted-foreground",
          "max-w-full",
          THREAD_DETAILS_PANEL_LOCKED_ROW_CLASS,
        )}
        aria-label={t("details.runContext", { context: [environment.label, workspaceLabel].filter(Boolean).join(", ") })}
        data-composer-context-control
      >
        <Tooltip>
          <TooltipTrigger render={<span className="inline-flex shrink-0" />}>
            <EnvironmentMachineIcon kind={environment.machine} className={cn(THREAD_DETAILS_PANEL_ICON_CLASS, "-mx-px size-4.5")} />
          </TooltipTrigger>
          <TooltipPopup>{environment.label}</TooltipPopup>
        </Tooltip>
        <ComposerContextLabel displayMode="panel" collapseWhenCompact={false}>
          {workspaceLabel}
        </ComposerContextLabel>
        <Tooltip>
          <TooltipTrigger render={<span className="inline-flex shrink-0" />}>
            <WorkspaceIcon className={THREAD_DETAILS_PANEL_ICON_CLASS} />
          </TooltipTrigger>
          <TooltipPopup>{workspacePath ?? workspaceLabel}</TooltipPopup>
        </Tooltip>
        {props.action}
      </span>
      {props.notice}
    </div>
  );
}
