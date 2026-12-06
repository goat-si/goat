import type { ThreadOrganizeInput, WorktreeMcpSetupScriptStatus, WorktreeMcpContinuationStatus } from "../src/index.js";
import { isKnownWorktreeMcpSetupScriptStatus, isKnownWorktreeMcpContinuationStatus } from "../src/index.js";

// @ts-expect-error snooze requires its timestamp
const snooze: ThreadOrganizeInput = { action: "snooze" };
// @ts-expect-error started setup requires both scriptName and terminalId
const started: WorktreeMcpSetupScriptStatus = { status: "started" };
// @ts-expect-error completed setup requires an output tail
const completed: WorktreeMcpSetupScriptStatus = { status: "completed", scriptName: "setup", exitCode: 0 };
// @ts-expect-error background setup requires the script name
const background: WorktreeMcpSetupScriptStatus = { status: "started-in-background" };
// @ts-expect-error scheduled continuation requires delivery
const scheduled: WorktreeMcpContinuationStatus = { status: "scheduled" };
void [snooze, started, completed, background, scheduled];

function setupDetail(status: WorktreeMcpSetupScriptStatus): string | undefined {
  if (isKnownWorktreeMcpSetupScriptStatus(status)) {
    if (status.status === "started") return status.terminalId;
    if (status.status === "completed") return `${status.exitCode}: ${status.outputTail}`;
    if (status.status === "started-in-background") return status.scriptName;
  }
}
function continuationDetail(status: WorktreeMcpContinuationStatus): string | undefined {
  if (isKnownWorktreeMcpContinuationStatus(status) && status.status === "scheduled") return status.delivery;
}
void [setupDetail, continuationDetail];
