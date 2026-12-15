// GOAT 2 seam: Monochrome inline sibling branch switcher (< 1 / 2 >), rewind button, and rewound-state banner.
import type { BranchSiblingInfo } from "@goat2/client";
import { ChevronLeftIcon, ChevronRightIcon, PencilIcon, RotateCcwIcon } from "../components/solar";
import { Button } from "../components/ui/button";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../components/ui/tooltip";
import { useWebT } from "../i18n/index.ts";

export function RewindUserMessageButton({
  disabled,
  onClick,
}: {
  readonly disabled: boolean;
  readonly onClick: () => void;
}) {
  const tr = useWebT();
  const label = tr("rollback.branch.editRewind");
  return (
    <Tooltip>
      <TooltipTrigger
        render={
          <Button
            type="button"
            size="xs"
            variant="ghost-muted"
            data-rewind-branch-trigger=""
            disabled={disabled}
            aria-label={label}
            onClick={onClick}
          />
        }
      >
        <PencilIcon className="size-3" />
      </TooltipTrigger>
      <TooltipPopup side="top">{label}</TooltipPopup>
    </Tooltip>
  );
}

export interface BranchSwitcherProps {
  readonly info: BranchSiblingInfo;
  readonly disabled: boolean;
  readonly onSwitch: (targetRunId: string) => void;
}

export function BranchSwitcher({ info, disabled, onSwitch }: BranchSwitcherProps) {
  const tr = useWebT();
  const prevDisabled = disabled || info.prevRunId === null;
  const nextDisabled = disabled || info.nextRunId === null;

  return (
    <div
      role="group"
      aria-label={tr("rollback.branch.switcherLabel", { index: info.index, total: info.total })}
      data-branch-switcher=""
      data-branch-index={info.index}
      data-branch-total={info.total}
      className="inline-flex items-center gap-0.5 rounded-md border border-[var(--goat2-overlay-divider)] bg-[var(--surface-code-well)] px-0.5 py-0.5 text-xs text-muted-foreground tabular-nums"
    >
      <Tooltip>
        <TooltipTrigger
          render={
            <Button
              type="button"
              size="icon-xs"
              variant="ghost-muted"
              data-branch-prev=""
              aria-label={tr("rollback.branch.prev")}
              disabled={prevDisabled}
              onClick={() => {
                if (info.prevRunId !== null) onSwitch(info.prevRunId);
              }}
              className="size-5 rounded-sm"
            />
          }
        >
          <ChevronLeftIcon className="size-3" />
        </TooltipTrigger>
        <TooltipPopup side="top">{tr("rollback.branch.prev")}</TooltipPopup>
      </Tooltip>
      <span
        data-branch-counter=""
        className="min-w-8 select-none px-1 text-center text-2xs font-medium text-foreground tabular-nums"
      >
        {`${info.index} / ${info.total}`}
      </span>
      <Tooltip>
        <TooltipTrigger
          render={
            <Button
              type="button"
              size="icon-xs"
              variant="ghost-muted"
              data-branch-next=""
              aria-label={tr("rollback.branch.next")}
              disabled={nextDisabled}
              onClick={() => {
                if (info.nextRunId !== null) onSwitch(info.nextRunId);
              }}
              className="size-5 rounded-sm"
            />
          }
        >
          <ChevronRightIcon className="size-3" />
        </TooltipTrigger>
        <TooltipPopup side="top">{tr("rollback.branch.next")}</TooltipPopup>
      </Tooltip>
    </div>
  );
}

export interface RewoundBranchBannerProps {
  readonly rejoinRunId: string;
  readonly disabled: boolean;
  readonly onReturn: (targetRunId: string) => void;
}

export function RewoundBranchBanner({ rejoinRunId, disabled, onReturn }: RewoundBranchBannerProps) {
  const tr = useWebT();
  return (
    <div
      role="status"
      data-branch-rewound-banner=""
      className="mx-auto mb-2 flex w-full max-w-(--chat-content-max-width) items-center justify-between gap-2 rounded-lg border border-border bg-muted/40 px-3 py-1.5 text-xs text-foreground"
    >
      <span className="flex min-w-0 items-center gap-1.5 text-muted-foreground">
        <RotateCcwIcon className="size-3.5 shrink-0" />
        <span className="truncate">{tr("rollback.branch.rewoundBanner")}</span>
      </span>
      <button
        type="button"
        data-branch-return-action=""
        disabled={disabled}
        onClick={() => onReturn(rejoinRunId)}
        className="shrink-0 cursor-pointer rounded-md border border-border bg-background px-2 py-0.5 font-medium text-foreground hover:bg-muted/70 disabled:cursor-not-allowed disabled:opacity-50"
      >
        {tr("rollback.branch.returnToBranch")}
      </button>
    </div>
  );
}
