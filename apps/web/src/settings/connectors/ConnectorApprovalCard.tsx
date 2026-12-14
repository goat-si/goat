// Human-only Connector Install Preview & Email Draft-to-Send Approval Card.
// Follows DESIGN.md / FE-COLOR-RESTRAINT-01: neutral recessed surface, monochrome ink primary CTA,
// explicit external-send / Bcc / Full-Access guard visibility, zero one-sided accent bars.
import type { ApprovalOrigin, ConnectorApprovalPreview } from "@goat2/contracts-rs";
import type { ReactNode } from "react";
import { Badge } from "../../components/ui/badge.tsx";
import { Button } from "../../components/ui/button.tsx";
import { useWebT } from "../../i18n/index.ts";

interface ConnectorApprovalCardProps {
  readonly preview: ConnectorApprovalPreview;
  readonly busy: boolean;
  readonly onDecide: (approvalId: string, approvalHash: string, approve: boolean) => void;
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
    <Badge variant="outline" data-connector-approval-origin="">
      {label}
    </Badge>
  );
}

export function ConnectorApprovalCard({
  preview,
  busy,
  onDecide,
}: ConnectorApprovalCardProps): ReactNode {
  const t = useWebT();

  if (preview.kind === "draft_to_send") {
    return (
      <div
        data-connector-approval-card="draft_to_send"
        data-approval-id={preview.approvalId}
        className="flex flex-col gap-3 rounded-xl border border-border bg-card p-4 text-card-foreground"
      >
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex flex-wrap items-center gap-2">
            <span className="text-sm font-semibold">
              {t("settings.connectors.approval.draftSendTitle")}
            </span>
            <Badge variant="warning">
              {t("settings.connectors.approval.fullAccessGuardBadge")}
            </Badge>
            {preview.origin ? <OriginBadge origin={preview.origin} /> : null}
          </div>
          <span className="font-mono text-xs text-muted-foreground">
            {preview.connectorId} · {preview.accountId}
          </span>
        </div>

        <dl
          className="rounded-lg border border-border/70 bg-muted/40 p-3 text-xs"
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
          <dd className="font-medium text-foreground">{preview.subject}</dd>
          {preview.attachmentNames.length > 0 ? (
            <>
              <dt className="font-medium text-muted-foreground">
                {t("settings.connectors.approval.fieldAttachments")}
              </dt>
              <dd className="text-foreground">{preview.attachmentNames.join(", ")}</dd>
            </>
          ) : null}
        </dl>

        <div className="rounded-lg border border-border/60 bg-background p-3 text-xs leading-relaxed whitespace-pre-wrap text-foreground">
          {preview.bodyPreview}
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
        <div className="flex flex-wrap items-center gap-2">
          <span className="text-sm font-semibold">
            {t("settings.connectors.approval.installTitle", { name: preview.displayName })}
          </span>
          <Badge variant="outline">{t("settings.connectors.approval.humanOnlyBadge")}</Badge>
          {preview.origin ? <OriginBadge origin={preview.origin} /> : null}
        </div>
        <span className="font-mono text-xs text-muted-foreground">{preview.connectorId}</span>
      </div>

      <dl
        className="rounded-lg border border-border/70 bg-muted/40 p-3 text-xs"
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
        <dd className="flex flex-wrap gap-1.5 text-foreground">
          <Badge variant="outline">
            {t("settings.connectors.approval.readCount", { count: preview.readTools.length })}
          </Badge>
          <Badge variant="outline">
            {t("settings.connectors.approval.writeCount", { count: preview.writeTools.length })}
          </Badge>
          {preview.externalSendTools.length > 0 ? (
            <Badge variant="warning">
              {t("settings.connectors.approval.sendCount", {
                count: preview.externalSendTools.length,
              })}
            </Badge>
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
