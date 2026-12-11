import { presentThreadShell, type EnvironmentThreadShell } from "@goat2/client-runtime/state/models";
import {
  EnvironmentId,
  ProjectId,
  ProviderInstanceId,
  ThreadId,
} from "@goat2/contracts";
import * as DateTime from "effect/DateTime";
import { describe, expect, it } from "vite-plus/test";

import { withCachedRowsForUnreadMachines } from "./homeCachedRows";

const NOW = DateTime.makeUnsafe("2026-12-01T12:00:00.000Z");
const machineA = EnvironmentId.make("machine-a");
const machineB = EnvironmentId.make("machine-b");

function row(environmentId: EnvironmentId, name: string): EnvironmentThreadShell {
  const id = ThreadId.make(name);
  return presentThreadShell(environmentId, {
    id,
    projectId: ProjectId.make("project"),
    title: name,
    providerInstanceId: ProviderInstanceId.make("codex"),
    modelSelection: { instanceId: ProviderInstanceId.make("codex"), model: "gpt-5.4" },
    runtimeMode: "full-access",
    interactionMode: "default",
    branch: null,
    worktreePath: null,
    activeProviderThreadId: null,
    lineage: { rootThreadId: id, parentThreadId: null, relationshipToParent: null },
    forkedFrom: null,
    createdBy: "user",
    creationSource: "mobile",
    latestRunId: null,
    activeRunId: null,
    status: "idle",
    pendingRuntimeRequest: null,
    latestVisibleMessage: null,
    latestUserMessageAt: NOW,
    hasActionableProposedPlan: false,
    itemCount: 1,
    visibleItemCount: 1,
    createdAt: NOW,
    updatedAt: NOW,
    archivedAt: null,
    settledOverride: null,
    settledAt: null,
    lastVisitedAt: null,
    deletedAt: null,
  });
}

const titles = (rows: ReadonlyArray<EnvironmentThreadShell>) => rows.map((thread) => thread.title);

describe("Home rows of machines whose shell is not read yet", () => {
  // Cold start: both machines' rows show from the cold-start cache.
  const cached = [row(machineA, "a-cached"), row(machineB, "b-1"), row(machineB, "b-2")];

  it("shows the cached rows while no machine has read its shell", () => {
    expect(titles(withCachedRowsForUnreadMachines([], cached, new Set([machineA, machineB])))).toEqual([
      "a-cached",
      "b-1",
      "b-2",
    ]);
  });

  it("keeps machine B's cached rows once machine A's shell is read and B's read is pending or failed", () => {
    const rows = [row(machineA, "a-live")];
    expect(titles(withCachedRowsForUnreadMachines(rows, cached, new Set([machineB])))).toEqual([
      "a-live",
      "b-1",
      "b-2",
    ]);
  });

  it("uses only a machine's own rows once its shell is read", () => {
    const rows = [row(machineA, "a-live"), row(machineB, "b-1")];
    const result = withCachedRowsForUnreadMachines(rows, cached, new Set());
    expect(titles(result)).toEqual(["a-live", "b-1"]);
    expect(result).toBe(rows);
  });

  it("never shows a cached row twice", () => {
    const rows = [row(machineB, "b-1")];
    expect(titles(withCachedRowsForUnreadMachines(rows, cached, new Set([machineB])))).toEqual([
      "b-1",
      "b-2",
    ]);
  });
});

