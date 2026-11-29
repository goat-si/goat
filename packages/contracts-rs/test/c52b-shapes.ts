import type { ThreadOrganizeInput, WorktreeMcpSetupScriptStatus, WorktreeMcpContinuationStatus } from "../src/index.js";
import { isKnownWorktreeMcpSetupScriptStatus, isKnownWorktreeMcpContinuationStatus } from "../src/index.js";

// @ts-expect-error snooze requires its timestamp
const snooze: ThreadOrganizeInput = { action: "snooze" };
// @ts-expect-error started setup requires both scriptName and terminalId
const started: WorktreeMcpSetupScriptStatus = { status: "started" };
// @ts-expect-error scheduled continuation requires delivery
const scheduled: WorktreeMcpContinuationStatus = { status: "scheduled" };
void [snooze, started, scheduled];

function setupDetail(status: WorktreeMcpSetupScriptStatus): string | undefined {
  if (isKnownWorktreeMcpSetupScriptStatus(status) && status.status === "started") return status.terminalId;
}
function continuationDetail(status: WorktreeMcpContinuationStatus): string | undefined {
  if (isKnownWorktreeMcpContinuationStatus(status) && status.status === "scheduled") return status.delivery;
}
void [setupDetail, continuationDetail];
