import { ProjectId } from "@goat2/contracts";
import { GOAT2_ENVIRONMENT_ID } from "../../environment.ts";
import type { SidebarProjectSnapshot } from "../../sidebarProjectGrouping.ts";
import type { Goat2SidebarCard } from "../cardShell.ts";

export function makeCard(id: string, patch: Partial<Goat2SidebarCard> = {}): Goat2SidebarCard {
  return {
    id,
    kind: "user",
    title: `Thread ${id}`,
    projectId: "proj-alpha",
    parent: null,
    engine: {
      providerInstanceId: "codex",
      modelSelection: { instanceId: "codex", model: "gpt-6" },
      runtimeMode: "full-access",
      cwd: "/work/alpha",
    },
    status: "idle",
    needsYou: null,
    latestAnswerExcerpt: "",
    archivedAt: null,
    updatedAt: "2026-12-01T10:00:00.000Z",
    ...patch,
  };
}

export function makeProjectGroup(id: string, displayName: string, workspaceRoot: string): SidebarProjectSnapshot {
  return {
    id: ProjectId.make(id),
    environmentId: GOAT2_ENVIRONMENT_ID,
    title: displayName,
    workspaceRoot,
    defaultModelSelection: null,
    scripts: [],
    createdAt: "2026-12-01T00:00:00.000Z",
    updatedAt: "2026-12-01T00:00:00.000Z",
    projectKey: `repo:${id}`,
    displayName,
    groupedProjectCount: 1,
    environmentPresence: "local-only",
    allRemoteMembersAreDesktopLocal: true,
    allRemoteMembersAreWsl: false,
    memberProjects: [],
    memberProjectRefs: [{ environmentId: GOAT2_ENVIRONMENT_ID, projectId: ProjectId.make(id) }],
    remoteEnvironmentLabels: [],
    pinned: false,
    archived: false,
  } as unknown as SidebarProjectSnapshot;
}
