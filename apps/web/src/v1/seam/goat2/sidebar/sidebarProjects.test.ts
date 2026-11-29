import { describe, expect, it, vi } from "vitest";
import type { Project } from "@goat2/contracts-rs";
import { environmentProjectsOf, scopedProjectKeysOf, sidebarProjectGroupsOf } from "./sidebarProjects.ts";

const at = "2026-11-29T00:00:00Z";
const project = (id: string, patch: Record<string, unknown> = {}) =>
  ({ id, title: id, workspaceRoot: "/Users/you/" + id, defaultModelSelection: null, scripts: [], createdAt: at, updatedAt: at, deletedAt: null, ...patch }) as unknown as Project;

describe("sidebar projects (host projects -> v1 project snapshots)", () => {
  it("decodes each project on its own: one v1 cannot read is skipped, the others stay", () => {
    const error = vi.spyOn(console, "error").mockImplementation(() => {});
    const newer = project("newer", { scripts: [{ id: "s", name: "Launch", command: "go", icon: "rocket", runOnWorktreeCreate: false }], defaultThreadEnvMode: "sandbox" });
    const out = environmentProjectsOf([project("api-server"), newer, project("web")]);
    expect(out.map((p) => p.id)).toEqual(["api-server", "web"]);
    expect(error).toHaveBeenCalledOnce();
    error.mockRestore();
  });
  it("leaves archived and deleted projects out", () => {
    expect(environmentProjectsOf([project("a", { archivedAt: at }), project("b", { deletedAt: at }), project("c")]).map((p) => p.id)).toEqual(["c"]);
  });
  it("reads a default model whose options are null as one without options (the wire allows null)", () => {
    const out = environmentProjectsOf([project("api-server", { defaultModelSelection: { instanceId: "codex", model: "gpt-6.1-terra", options: null } })]);
    expect(out.map((p) => p.id)).toEqual(["api-server"]);
    expect(out[0]!.defaultModelSelection).toEqual({ instanceId: "codex", model: "gpt-6.1-terra" });
  });
  it("groups projects and maps a chosen scope to their physical keys; no scope means every project", () => {
    const groups = sidebarProjectGroupsOf(environmentProjectsOf([project("api-server"), project("web")]));
    expect(groups.map((g) => g.displayName).sort()).toEqual(["api-server", "web"]);
    const web = groups.find((g) => g.displayName === "web")!;
    expect(scopedProjectKeysOf(groups, [])).toBeNull();
    expect([...scopedProjectKeysOf(groups, [web.projectKey])!]).toEqual([`${web.memberProjectRefs[0]!.environmentId}:web`]);
  });
});
