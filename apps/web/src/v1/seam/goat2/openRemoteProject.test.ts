import { afterEach, expect, it } from "vitest";
import type { Project } from "@goat2/contracts-rs";
import { openRemoteProject } from "./openRemoteProject";
import { __resetNewThreadDraftForTests, newThreadProject, readNewThreadDraft, setGoat2HostProjects } from "./newThreadDraft";

const project = (root: string): Project => ({ id: "same-id", title: root, workspaceRoot: root, defaultModelSelection: null, scripts: [], createdAt: "2026-01-01T00:00:00Z", updatedAt: "2026-01-01T00:00:00Z" });

afterEach(() => __resetNewThreadDraftForTests());

it("selects the owner's project when this machine has the same project id", () => {
  setGoat2HostProjects([project("/local")]);
  const machine = { nodeId: "remote", name: "Studio" };
  openRemoteProject(machine, "same-id", { projects: [project("/remote")], providers: [], worktreeProjectIds: [] });
  expect(readNewThreadDraft().machine).toEqual(machine);
  expect(newThreadProject().workspaceRoot).toBe("/remote");
});
