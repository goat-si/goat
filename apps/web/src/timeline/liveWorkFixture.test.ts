import { readFileSync } from "node:fs";

import type { HostFrame } from "@goat2/contracts-rs";
import { expect, it } from "vitest";

import { liveWorkTasks } from "@goat2/client/runtime/state/liveWork";
import { projectWorkflowRun } from "@goat2/client/runtime/state/workflowRun";

const FIXTURE = new URL("../../../../crates/goat2-contracts/tests/fixtures/host_frame/thread_live_work.json", import.meta.url);

it("reads the running work of the host's own fixture frame", () => {
  const { work } = JSON.parse(readFileSync(FIXTURE, "utf8")) as Extract<HostFrame, { type: "thread_live_work" }>;
  const workflow = work.items[0];
  if (!workflow?.workflow) throw new Error("the fixture holds no workflow");
  const view = projectWorkflowRun(workflow.workflow, workflow.status);
  expect(view).toMatchObject({ name: "review", status: "running", isActive: true, phaseCount: 2, tokens: 5200, resumableRunId: null });
  expect(view.currentPhase).toMatchObject({ position: 2, title: "Verify", state: "running" });
  expect(view.counts).toEqual({ total: 5, queued: 1, running: 1, completed: 2, failed: 1 });
  expect(view.phases[1]?.agents.map((row) => row.label)).toEqual(["verify b", "verify a", "verify c"]);
  // The host counted two agents of the first phase and listed none.
  expect(view.phases[0]).toMatchObject({ state: "completed", unlisted: 2 });
  expect(liveWorkTasks({ liveWork: work, lines: [] })).toEqual([{ taskId: "task-1", kind: "workflow", title: "review" }]);
});
