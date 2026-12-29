import { goatBotPreviewText } from "@goat2/client/goat-bot-preview-text";
import type { OrchestrationV2TurnItemStatus } from "@goat2/contracts";

export function subagentGroupSummary(
  members: ReadonlyArray<{ readonly status: OrchestrationV2TurnItemStatus }>,
) {
  const active = members.some(
    ({ status }) => status === "pending" || status === "running" || status === "waiting",
  );
  return {
    label: `${active ? "Kicked off" : "Ran"} ${members.length} ${members.length === 1 ? "subagent" : "subagents"}`,
    active,
    failed: members.some(({ status }) => status === "failed"),
  };
}

export function formatSubagentDisplayTitle(title: string): string {
  const displayTitle = title.replace(/^Subagent:\s*/i, "");
  const last = /^\/root\/(?:[^/]+\/)*([^/]+)\/?$/u.exec(displayTitle)?.[1];
  if (last === undefined) return displayTitle;

  const name = last.replace(/[_\s]+/gu, " ").trim();
  return name.replace(/(^|\s)\S/gu, (letter) => letter.toUpperCase()) || displayTitle;
}

export function subagentCardDetail(detail: string | null): string | null {
  if (!detail || /^Child task ended with status\b/i.test(detail)) return null;
  return goatBotPreviewText(detail) || null;
}
