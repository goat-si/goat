import { scopeThreadRef, scopedThreadKey } from "@goat2/client/scoped-refs";
import { ThreadId } from "@goat2/contracts";
import type { ReactNode } from "react";

import { ExternalLinkIcon } from "~/components/solar";
import { useDiffPanelStore } from "~/diffPanelStore";
import { isElectronRenderer } from "~/electronEnv";
import { GOAT2_ENVIRONMENT_ID } from "~/environment";
import { cn } from "~/lib/utils";
import { useChangesScopeStore } from "~/state/review";
import { useTimelineThreadId } from "~/timeline/threadContext";

import { useWebT } from "../i18n/index.ts";
import { popOutSurface, useIsInSurfacePopout, type PopoutDiffScope } from "../popout/surfacePopout.ts";
import { Button } from "./ui/button";
import { Skeleton } from "./ui/skeleton";
import { Tooltip, TooltipPopup, TooltipTrigger } from "./ui/tooltip";

export type DiffPanelMode = "inline" | "sheet" | "sidebar" | "embedded";

export const DIFF_SURFACE_TOOLBAR_CLASS =
  "@container flex h-10 min-h-10 shrink-0 items-center justify-between gap-2 border-b border-[var(--border-subtle)] bg-[var(--surface-code-well)] px-4 text-[max(12px,0.75rem)] text-muted-foreground";

function getDiffPanelHeaderRowClassName(mode: DiffPanelMode) {
  const shouldUseDragRegion = isElectronRenderer() && mode !== "sheet" && mode !== "embedded";
  return cn(
    "flex items-center justify-between gap-2",
    mode === "embedded" ? "px-2" : "px-4",
    shouldUseDragRegion
      ? "drag-region h-[var(--workspace-topbar-height)] border-b border-[var(--border-subtle)] wco:pr-(--workspace-native-controls-inset)"
      : "flex h-10 min-h-10 shrink-0 items-center border-b border-[var(--border-subtle)] bg-[var(--surface-well)] in-data-[preview-panel-mode=inline]:mb-3 in-data-[preview-panel-mode=inline]:h-7 in-data-[preview-panel-mode=inline]:min-h-7 in-data-[preview-panel-mode=inline]:border-b-transparent",
  );
}

function readDiffPopoutTarget(threadId: string): {
  readonly diffScope?: PopoutDiffScope;
  readonly baseRef?: string;
  readonly turnId?: string;
  readonly targetPath?: string;
} {
  const threadRef = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(threadId));
  const key = scopedThreadKey(threadRef);
  if (useChangesScopeStore.getState().threadScope[key] === true) {
    return { diffScope: "thread" };
  }
  const selection = useDiffPanelStore.getState().byThreadKey[key];
  if (!selection) return {};
  if (selection.kind === "turn") {
    return {
      diffScope: "turn",
      turnId: selection.turnId,
      ...(selection.filePath ? { targetPath: selection.filePath } : {}),
    };
  }
  if (selection.kind === "branch") {
    return {
      diffScope: "branch",
      ...(selection.baseRef ? { baseRef: selection.baseRef } : {}),
    };
  }
  if (selection.kind === "tool-call") {
    return selection.filePath ? { targetPath: selection.filePath } : {};
  }
  return { diffScope: selection.kind };
}

export function DiffPanelShell(props: {
  mode: DiffPanelMode;
  header: ReactNode;
  children: ReactNode;
}) {
  const t = useWebT();
  const timelineThreadId = useTimelineThreadId();
  const inSurfacePopout = useIsInSurfacePopout();
  const shouldUseDragRegion = isElectronRenderer() && props.mode !== "sheet" && props.mode !== "embedded";
  const canPopOutDiff = !inSurfacePopout && timelineThreadId !== null;
  const popOutLabel = t("popout.surface.openDiff");

  const headerContent = canPopOutDiff ? (
    <>
      <div className="flex min-w-0 flex-1 items-center justify-between gap-2">{props.header}</div>
      <Tooltip>
        <TooltipTrigger
          render={
            <Button
              type="button"
              variant="ghost"
              size="icon-sm"
              className="shrink-0 [-webkit-app-region:no-drag]"
              data-surface-popout-trigger="diff"
              aria-label={popOutLabel}
              onClick={() => {
                const target = readDiffPopoutTarget(timelineThreadId);
                void popOutSurface({
                  surface: "diff",
                  environmentId: GOAT2_ENVIRONMENT_ID,
                  threadKey: timelineThreadId,
                  ...target,
                });
              }}
            />
          }
        >
          <ExternalLinkIcon className="size-3.5" />
        </TooltipTrigger>
        <TooltipPopup side="top">{popOutLabel}</TooltipPopup>
      </Tooltip>
    </>
  ) : (
    props.header
  );

  return (
    <div
      data-glass-layer
      className={cn(
        "flex h-full min-w-0 flex-col bg-[var(--surface-well)]",
        props.mode === "inline"
          ? "w-[42vw] min-w-[360px] max-w-[560px] shrink-0 border-l border-[var(--border-subtle)]"
          : "w-full",
      )}
    >
      {shouldUseDragRegion ? (
        <div className={getDiffPanelHeaderRowClassName(props.mode)}>{headerContent}</div>
      ) : (
        <div className={getDiffPanelHeaderRowClassName(props.mode)} data-surface-subheader>
          {headerContent}
        </div>
      )}
      {props.children}
    </div>
  );
}

/** The diff before its code is here: the toolbar's row, then the same rows the panel shows while it reads the changes. */
export function DiffPanelChunkSkeleton(props: { label: string }) {
  return (
    <>
      <div className={getDiffPanelHeaderRowClassName("embedded")} data-surface-subheader aria-hidden="true">
        <div className="flex w-full items-center justify-between gap-2" data-goat-skeleton-delay="">
          <Skeleton shape="card" className="h-7 w-28" />
          <Skeleton shape="card" className="h-7 w-40" />
        </div>
      </div>
      <DiffPanelLoadingState label={props.label} />
    </>
  );
}

export function DiffFileHeaderSkeleton({
  titleWidth,
}: {
  titleWidth: "short" | "medium" | "long";
}) {
  return (
    <div className="flex h-8 items-center gap-2 px-2 pr-3">
      <div className="flex size-5 shrink-0 items-center justify-center">
        <Skeleton className="size-2.5" />
      </div>
      <Skeleton className="size-5 shrink-0" />
      <Skeleton
        shape="pill"
        className={
          titleWidth === "short"
            ? "h-3 w-2/5 max-w-52"
            : titleWidth === "medium"
              ? "h-3 w-1/2 max-w-64"
              : "h-3 w-3/5 max-w-72"
        }
      />
      <div className="ml-auto flex shrink-0 items-center gap-2">
        <Skeleton shape="pill" className="h-3 w-5" />
        <Skeleton shape="pill" className="h-3 w-5" />
      </div>
    </div>
  );
}

function DiffCodeLineSkeleton({ width }: { width: "short" | "medium" | "long" }) {
  return (
    <div className="flex items-center gap-3">
      <Skeleton shape="pill" className="h-2.5 w-5 shrink-0" />
      <Skeleton
        shape="pill"
        className={
          width === "short" ? "h-2.5 w-3/5" : width === "medium" ? "h-2.5 w-2/3" : "h-2.5 w-4/5"
        }
      />
    </div>
  );
}

export function DiffPanelLoadingState(props: { label: string }) {
  return (
    <div
      data-glass-layer
      className="min-h-0 flex-1 overflow-hidden bg-[var(--surface-well)]"
      role="status"
      aria-busy="true"
    >
      <span className="sr-only">{props.label}</span>
      <div aria-hidden="true" data-goat-skeleton-delay="">
        <DiffFileHeaderSkeleton titleWidth="medium" />
        <div className="flex h-6 items-center gap-2 px-2 pr-3">
          <div className="h-px flex-1 bg-border/40" />
          <Skeleton shape="pill" className="h-2.5 w-24" />
          <div className="h-px flex-1 bg-border/40" />
        </div>
        <div className="space-y-2 px-3 py-2">
          <DiffCodeLineSkeleton width="medium" />
          <DiffCodeLineSkeleton width="long" />
          <DiffCodeLineSkeleton width="short" />
        </div>
        <DiffFileHeaderSkeleton titleWidth="short" />
        <DiffFileHeaderSkeleton titleWidth="long" />
      </div>
    </div>
  );
}
