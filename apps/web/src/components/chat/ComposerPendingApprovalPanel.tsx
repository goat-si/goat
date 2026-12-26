import {
  fullAccessOverrideExplanationKey,
} from "~/lib/threadRequests.ts";
import { memo } from "react";
import { type PendingApproval } from "../../session-logic";
import { InlineButton } from "../ui/button";
import { Popover, PopoverPopup, PopoverTrigger } from "../ui/popover";
import { composerFloatingLayerProps } from "./composerEventScope";
import { cn } from "~/lib/utils";
import "../../i18n/groups/threadView.ts";
import { useWebT } from "../../i18n/index.ts";
import { ApprovalIncompleteNote } from "../../requests/ApprovalIncompleteNote.tsx";
import { McpApprovalSummaryLine } from "../../requests/McpApprovalSummaryLine.tsx";

interface ComposerPendingApprovalPanelProps {
  approval: PendingApproval;
  pendingCount: number;
  className?: string;
}

export const ComposerPendingApprovalPanel = memo(function ComposerPendingApprovalPanel({
  approval,
  pendingCount,
  className,
}: ComposerPendingApprovalPanelProps) {
  const t = useWebT();
  // GOAT 2: the Codex engine's hook trust notice reads as an app permission; its prompt names the hooks.
  const hooks = String(approval.requestKind) === "codex-hooks";
  const permission = hooks || approval.requestKind === "permission";
  const Detail = hooks || approval.requestKind === "mcp-elicitation" ? "span" : "code";
  const kindLabel =
    approval.requestKind === "mcp-elicitation"
      ? t("inbox.approval.mcpElicitation")
      : approval.requestKind === "command"
        ? t("inbox.approval.command")
        : approval.requestKind === "file-read"
          ? t("inbox.approval.fileRead")
          : permission
            ? t("inbox.approval.permission")
            : t("inbox.approval.fileChange");
  // Without all of the request its kind is not known either.
  const fallbackLabel = approval.incomplete ? t("dock.approval.header") : kindLabel;
  const detailKindLabel =
    approval.requestKind === "mcp-elicitation"
      ? t("threadView.approvalAppRequest")
      : approval.requestKind === "command"
        ? t("threadView.approvalCommand")
        : approval.requestKind === "file-read"
          ? t("threadView.approvalFileRead")
          : permission
            ? t("threadView.approvalPermission")
            : t("threadView.approvalFileChange");
  const detailAriaLabel = approval.incomplete ? fallbackLabel : detailKindLabel;

  return (
    <span
      aria-label={fallbackLabel}
      className={cn("flex min-w-0 flex-1 flex-col items-start gap-1", className)}
      role="group"
    >
      <span className="flex w-full min-w-0 items-center gap-2 text-2xs text-muted-foreground">
        <span className="shrink-0 font-medium text-warning">{fallbackLabel}</span>
        {approval.appName ? <span className="min-w-0 truncate">{approval.appName}</span> : null}
        {approval.fullAccessOverride ? (
          <Popover>
            <PopoverTrigger openOnHover render={<InlineButton tone="muted" />}>
              {t("threadView.fullAccessWhy")}
            </PopoverTrigger>
            <PopoverPopup
              {...composerFloatingLayerProps}
              aria-label={t("threadView.fullAccessWhy")}
              tooltipStyle
              side="top"
              className="max-w-[min(22rem,calc(100vw-2rem))] whitespace-normal"
            >
              {t(fullAccessOverrideExplanationKey(approval.fullAccessOverride))}
            </PopoverPopup>
          </Popover>
        ) : null}
        {pendingCount > 1 ? (
          <span className="ml-auto shrink-0 tabular-nums">1/{pendingCount}</span>
        ) : null}
      </span>
      <McpApprovalSummaryLine kind={approval.requestKind} detail={approval.detail} reason={approval.reason} appName={approval.appName} />
      {approval.responseCapability === "not_resumable" ? <span className="text-xs text-muted-foreground">{t("threadView.approvalProcessGone")}</span> : null}
      <Detail
        aria-label={detailAriaLabel}
        className={cn(
          "scroll-edge-fade block w-full min-w-0 overflow-auto text-xs text-foreground [scrollbar-width:thin] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/70 [&::-webkit-scrollbar]:h-1.5",
          approval.requestKind === "mcp-elicitation"
            ? "max-h-20 whitespace-pre-wrap font-sans wrap-break-word"
            : "max-h-40 whitespace-pre-wrap font-mono wrap-anywhere",
        )}
        data-approval-detail={approval.incomplete ? "incomplete" : "complete"}
        tabIndex={0}
      >
        {approval.detail || fallbackLabel}
      </Detail>
      <ApprovalIncompleteNote key={approval.requestId} approval={approval} />
      {approval.reason ? (
        <span className="w-full min-w-0 text-2xs text-muted-foreground wrap-break-word">
          {approval.reason}
        </span>
      ) : null}
    </span>
  );
});
