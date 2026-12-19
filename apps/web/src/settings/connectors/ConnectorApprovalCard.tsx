// Human-only Connector Install Preview & Email Draft-to-Send Approval Card.
// Follows DESIGN.md / FE-COLOR-RESTRAINT-01: neutral recessed surface, monochrome ink primary CTA,
// explicit external-send / Bcc / Full-Access guard visibility, zero one-sided accent bars.
// The card is the only bordered layer (DESIGN.md NO 6): its details sit in one borderless recessed tray, with hairline
// separation inside the tray and plain text in place of nested pills.
import type {
  ApprovalDecisionScope,
  ApprovalOrigin,
  ConnectorApprovalPreview,
} from "@goat2/contracts-rs";
import type { ReactNode } from "react";
import { Badge } from "../../components/ui/badge.tsx";
import { Button } from "../../components/ui/button.tsx";
import { useWebT } from "../../i18n/index.ts";
import { ConnectorBrandChip } from "./ConnectorBrandChip.tsx";

interface ConnectorApprovalCardProps {
  readonly preview: ConnectorApprovalPreview;
  readonly busy: boolean;
  readonly onDecide: (
    approvalId: string,
    approvalHash: string,
    approve: boolean,
    scope?: ApprovalDecisionScope,
  ) => void;
}

type WebT = ReturnType<typeof useWebT>;

function externalActionReason(t: WebT, reason: string): string {
  if (reason === "needs_approval") return t("settings.connectors.externalAction.reason.needsApproval");
  if (reason === "auto_review_escalated") {
    return t("settings.connectors.externalAction.reason.autoReviewEscalated");
  }
  if (reason === "external_send") return t("settings.connectors.externalAction.reason.externalSend");
  if (reason === "high_risk_one_shot") return t("settings.connectors.externalAction.reason.highRisk");
  if (reason === "protected_action") return t("settings.connectors.externalAction.reason.protectedAction");
  return t("settings.connectors.externalAction.reason.other", { reason });
}

function actionClassLabel(
  t: WebT,
  actionClass: "read_only" | "write" | "external_send" | "high_risk_one_shot",
): string {
  if (actionClass === "read_only") return t("settings.connectors.toolTiers.class.readOnly");
  if (actionClass === "external_send") return t("settings.connectors.toolTiers.class.externalSend");
  if (actionClass === "high_risk_one_shot") return t("settings.connectors.toolTiers.class.highRisk");
  return t("settings.connectors.toolTiers.class.write");
}

function OriginBadge({ origin }: { readonly origin: ApprovalOrigin }) {
  const t = useWebT();
  const label = origin.botName
    ? t("settings.connectors.approval.originBot", {
        bot: origin.botName,
        role: origin.role ?? "subagent",
      })
    : t("settings.connectors.approval.originThread", { thread: origin.threadId });
  return (
    <Badge
      variant="outline"
      data-connector-approval-origin=""
      className="h-5 max-w-[200px] shrink-0 overflow-hidden whitespace-nowrap"
    >
      <span className="truncate">{label}</span>
    </Badge>
  );
}

export function ConnectorApprovalCard({
  preview,
  busy,
  onDecide,
}: ConnectorApprovalCardProps): ReactNode {
  const t = useWebT();

  if (preview.kind === "external_action") {
    const canAlwaysAllowForBot = preview.allowedScopes.includes("always_for_this_bot_read_only");
    const canAlwaysAllowForTarget =
      preview.allowedScopes.includes("standing_grant_exact") && Boolean(preview.recipientOrTarget);
    return (
      <div
        data-connector-approval-card="external_action"
        data-approval-id={preview.approvalId}
        className="flex flex-col gap-3 rounded-xl border border-border bg-card p-4 text-card-foreground"
      >
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex min-w-0 flex-1 items-center gap-2.5">
            <ConnectorBrandChip connectorId={preview.connectorId} size="md" />
            <div className="flex min-w-0 flex-1 flex-wrap items-center gap-1.5">
              <span className="min-w-0 break-words font-mono text-sm font-semibold">
                {preview.toolName}
              </span>
              <Badge variant="outline" className="h-5 shrink-0 whitespace-nowrap">
                {actionClassLabel(t, preview.actionClass)}
              </Badge>
              {preview.origin ? <OriginBadge origin={preview.origin} /> : null}
            </div>
          </div>
          <span className="max-w-48 shrink-0 truncate font-mono text-xs text-muted-foreground">
            {preview.connectorId} · {preview.accountId}
          </span>
        </div>

        <div data-connector-approval-tray="" className="flex flex-col rounded-lg bg-background">
          <dl
            className="p-3 text-xs"
            style={{ display: "grid", gridTemplateColumns: "112px minmax(0, 1fr)", gap: "6px 12px" }}
          >
            <dt className="font-medium text-muted-foreground">{t("settings.connectors.externalAction.tool")}</dt>
            <dd className="min-w-0 break-words font-mono text-foreground">{preview.toolName}</dd>
            <dt className="font-medium text-muted-foreground">
              {t("settings.connectors.externalAction.connectorAccount")}
            </dt>
            <dd className="min-w-0 break-words text-foreground">
              {preview.connectorId} / {preview.accountId}
            </dd>
            {preview.recipientOrTarget ? (
              <>
                <dt className="font-medium text-muted-foreground">
                  {t("settings.connectors.externalAction.target")}
                </dt>
                <dd className="min-w-0 break-words text-foreground [overflow-wrap:anywhere]">
                  {preview.recipientOrTarget}
                </dd>
              </>
            ) : null}
            <dt className="font-medium text-muted-foreground">
              {t("settings.connectors.externalAction.why")}
            </dt>
            <dd className="min-w-0 break-words text-foreground">
              {externalActionReason(t, preview.reason)}
            </dd>
          </dl>

          <details className="border-t border-border/60 p-3 text-xs">
            <summary className="cursor-pointer font-medium text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring">
              {t("settings.connectors.externalAction.arguments")}
            </summary>
            <pre className="mt-2 mb-0 max-w-full overflow-x-auto font-mono text-xs leading-relaxed whitespace-pre-wrap text-foreground">
              {preview.argumentsPreview}
            </pre>
          </details>
        </div>

        <div className="flex flex-wrap items-center justify-end gap-2">
          <Button
            size="sm"
            variant="outline"
            disabled={busy}
            onClick={() => onDecide(preview.approvalId, preview.approvalHash, false)}
          >
            {t("settings.connectors.approval.deny")}
          </Button>
          {canAlwaysAllowForTarget ? (
            <Button
              size="sm"
              variant="outline"
              disabled={busy}
              onClick={() =>
                onDecide(preview.approvalId, preview.approvalHash, true, "standing_grant_exact")
              }
            >
              {t("settings.connectors.externalAction.alwaysForTarget", {
                target: preview.recipientOrTarget ?? "",
              })}
            </Button>
          ) : null}
          {canAlwaysAllowForBot ? (
            <Button
              size="sm"
              variant="outline"
              disabled={busy}
              onClick={() =>
                onDecide(
                  preview.approvalId,
                  preview.approvalHash,
                  true,
                  "always_for_this_bot_read_only",
                )
              }
            >
              {t("settings.connectors.externalAction.alwaysForBot")}
            </Button>
          ) : null}
          <Button
            size="sm"
            disabled={busy}
            data-connector-approve-btn={preview.approvalId}
            onClick={() => onDecide(preview.approvalId, preview.approvalHash, true, "once")}
          >
            {t("settings.connectors.externalAction.allowOnce")}
          </Button>
        </div>
      </div>
    );
  }

  if (preview.kind === "draft_to_send") {
    return (
      <div
        data-connector-approval-card="draft_to_send"
        data-approval-id={preview.approvalId}
        className="flex flex-col gap-3 rounded-xl border border-border bg-card p-4 text-card-foreground"
      >
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex min-w-0 flex-1 items-center gap-2.5">
            <ConnectorBrandChip connectorId={preview.connectorId} size="md" />
            <div className="flex min-w-0 flex-1 flex-wrap items-center gap-1.5">
              <span className="max-w-[240px] truncate text-sm font-semibold">
                {t("settings.connectors.approval.draftSendTitle")}
              </span>
              <Badge
                variant="warning"
                className="h-5 max-w-[172px] shrink-0 overflow-hidden whitespace-nowrap"
              >
                <span className="truncate">
                  {t("settings.connectors.approval.fullAccessGuardBadge")}
                </span>
              </Badge>
              {preview.origin ? <OriginBadge origin={preview.origin} /> : null}
            </div>
          </div>
          <span className="max-w-[180px] shrink-0 truncate font-mono text-xs text-muted-foreground">
            {preview.connectorId} · {preview.accountId}
          </span>
        </div>

        <div data-connector-approval-tray="" className="flex flex-col rounded-lg bg-background">
          <dl
            className="p-3 text-xs"
            style={{ display: "grid", gridTemplateColumns: "92px minmax(0, 1fr)", gap: "6px 12px" }}
          >
            <dt className="font-medium text-muted-foreground">
              {t("settings.connectors.approval.fieldFrom")}
            </dt>
            <dd className="break-all text-foreground">{preview.fromLabel}</dd>
            <dt className="font-medium text-muted-foreground">
              {t("settings.connectors.approval.fieldTo")}
            </dt>
            <dd className="break-all text-foreground">{preview.to.join(", ") || "—"}</dd>
            {preview.cc.length > 0 ? (
              <>
                <dt className="font-medium text-muted-foreground">
                  {t("settings.connectors.approval.fieldCc")}
                </dt>
                <dd className="break-all text-foreground">{preview.cc.join(", ")}</dd>
              </>
            ) : null}
            {preview.bcc.length > 0 ? (
              <>
                <dt className="font-medium text-muted-foreground">
                  {t("settings.connectors.approval.fieldBcc")}
                </dt>
                <dd className="break-all font-medium text-foreground" data-draft-send-bcc="">
                  {preview.bcc.join(", ")}
                </dd>
              </>
            ) : null}
            <dt className="font-medium text-muted-foreground">
              {t("settings.connectors.approval.fieldSubject")}
            </dt>
            <dd className="min-w-0 break-words font-medium text-foreground [overflow-wrap:anywhere]">
              {preview.subject}
            </dd>
            {preview.attachmentNames.length > 0 ? (
              <>
                <dt className="font-medium text-muted-foreground">
                  {t("settings.connectors.approval.fieldAttachments")}
                </dt>
                <dd className="min-w-0 break-words text-foreground [overflow-wrap:anywhere]">
                  {preview.attachmentNames.join(", ")}
                </dd>
              </>
            ) : null}
          </dl>

          <div
            data-connector-approval-body=""
            className="border-t border-border/60 p-3 text-xs leading-relaxed break-words whitespace-pre-wrap text-foreground [overflow-wrap:anywhere]"
          >
            {preview.bodyPreview}
          </div>
        </div>

        <p className="text-xs text-muted-foreground">
          {t("settings.connectors.approval.draftSendHint")}
        </p>

        <div className="flex flex-wrap items-center justify-end gap-2">
          <Button
            size="sm"
            variant="outline"
            disabled={busy}
            onClick={() => onDecide(preview.approvalId, preview.approvalHash, false)}
          >
            {t("settings.connectors.approval.deny")}
          </Button>
          <Button
            size="sm"
            disabled={busy}
            data-connector-approve-btn={preview.approvalId}
            onClick={() => onDecide(preview.approvalId, preview.approvalHash, true)}
          >
            {t("settings.connectors.approval.approveSend")}
          </Button>
        </div>
      </div>
    );
  }

  return (
    <div
      data-connector-approval-card="install_preview"
      data-approval-id={preview.approvalId}
      className="flex flex-col gap-3 rounded-xl border border-border bg-card p-4 text-card-foreground"
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex min-w-0 flex-1 items-center gap-2.5">
          <ConnectorBrandChip connectorId={preview.connectorId} size="md" />
          <div className="flex min-w-0 flex-1 flex-wrap items-center gap-1.5">
            <span className="max-w-[240px] truncate text-sm font-semibold">
              {t("settings.connectors.approval.installTitle", { name: preview.displayName })}
            </span>
            <Badge
              variant="outline"
              className="h-5 max-w-[160px] shrink-0 overflow-hidden whitespace-nowrap"
            >
              <span className="truncate">{t("settings.connectors.approval.humanOnlyBadge")}</span>
            </Badge>
            {preview.origin ? <OriginBadge origin={preview.origin} /> : null}
          </div>
        </div>
        <span className="max-w-[160px] shrink-0 truncate font-mono text-xs text-muted-foreground">
          {preview.connectorId}
        </span>
      </div>

      <dl
        data-connector-approval-tray=""
        className="rounded-lg bg-background p-3 text-xs"
        style={{ display: "grid", gridTemplateColumns: "112px minmax(0, 1fr)", gap: "6px 12px" }}
      >
        {preview.serverUrl ? (
          <>
            <dt className="font-medium text-muted-foreground">
              {t("settings.connectors.approval.fieldEndpoint")}
            </dt>
            <dd className="break-all font-mono text-foreground">{preview.serverUrl}</dd>
          </>
        ) : null}
        {preview.command ? (
          <>
            <dt className="font-medium text-muted-foreground">
              {t("settings.connectors.approval.fieldCommand")}
            </dt>
            <dd className="break-all font-mono text-foreground">
              {[preview.command, ...preview.args].join(" ")}
            </dd>
          </>
        ) : null}
        <dt className="font-medium text-muted-foreground">
          {t("settings.connectors.approval.fieldDomains")}
        </dt>
        <dd className="text-foreground">
          {preview.allowedDomains.length > 0 ? preview.allowedDomains.join(", ") : "—"}
        </dd>
        <dt className="font-medium text-muted-foreground">
          {t("settings.connectors.approval.fieldScopes")}
        </dt>
        <dd className="text-foreground">
          {preview.scopes.length > 0 ? preview.scopes.join(", ") : "—"}
        </dd>
        <dt className="font-medium text-muted-foreground">
          {t("settings.connectors.approval.fieldToolRisks")}
        </dt>
        <dd
          data-connector-approval-tool-risks=""
          className="flex flex-wrap items-center gap-x-1.5 gap-y-0.5 text-foreground tabular-nums"
        >
          <span className="whitespace-nowrap">
            {t("settings.connectors.approval.readCount", { count: preview.readTools.length })}
          </span>
          <span aria-hidden="true" className="text-muted-foreground">
            ·
          </span>
          <span className="whitespace-nowrap">
            {t("settings.connectors.approval.writeCount", { count: preview.writeTools.length })}
          </span>
          {preview.externalSendTools.length > 0 ? (
            <>
              <span aria-hidden="true" className="text-muted-foreground">
                ·
              </span>
              <span
                data-connector-approval-external-send=""
                className="whitespace-nowrap font-medium text-warning-foreground"
              >
                {t("settings.connectors.approval.sendCount", {
                  count: preview.externalSendTools.length,
                })}
              </span>
            </>
          ) : null}
        </dd>
      </dl>

      <div className="flex flex-wrap items-center justify-end gap-2">
        <Button
          size="sm"
          variant="outline"
          disabled={busy}
          onClick={() => onDecide(preview.approvalId, preview.approvalHash, false)}
        >
          {t("settings.connectors.approval.deny")}
        </Button>
        <Button
          size="sm"
          disabled={busy}
          data-connector-approve-btn={preview.approvalId}
          onClick={() => onDecide(preview.approvalId, preview.approvalHash, true)}
        >
          {t("settings.connectors.approval.approveInstall")}
        </Button>
      </div>
    </div>
  );
}
