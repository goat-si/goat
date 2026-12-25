import { useWebT } from "../i18n/index.ts";
import { mcpApprovalSummary } from "./mcpApprovalSummary.ts";

export function McpApprovalSummaryLine({ kind, detail, reason, appName }: { readonly kind: string; readonly detail?: string | null | undefined; readonly reason?: string | null | undefined; readonly appName?: string | null | undefined }) {
  const t = useWebT();
  const summary = mcpApprovalSummary(kind, detail, reason, appName);
  if (!summary) return null;
  const categoryKey = {
    delete: "desktop.approvalSummary.delete", run: "desktop.approvalSummary.run", send: "desktop.approvalSummary.send",
    change: "desktop.approvalSummary.change", read: "desktop.approvalSummary.read", unknown: "desktop.approvalSummary.unknown",
  } as const;
  return <span className="block text-sm text-foreground">{summary.app === null ? t("desktop.approvalSummary.toolOnly", { tool: summary.tool }) : t("desktop.approvalSummary.intro", { app: summary.app, tool: summary.tool })} {t(categoryKey[summary.category])}</span>;
}
