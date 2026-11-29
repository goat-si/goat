import type { ThreadOrganizeInput, WorktreeMcpSetupScriptStatus, WorktreeMcpContinuationStatus } from "../src/index.js";

// @ts-expect-error snooze requires its timestamp
const snooze: ThreadOrganizeInput = { action: "snooze" };
// @ts-expect-error started setup requires both scriptName and terminalId
const started: WorktreeMcpSetupScriptStatus = { status: "started" };
// @ts-expect-error scheduled continuation requires delivery
const scheduled: WorktreeMcpContinuationStatus = { status: "scheduled" };
void [snooze, started, scheduled];
