import { describe, expect, it, vi } from "vitest";
import type { HostClient } from "../../../../host/client.ts";
import { openPaletteProject } from "./openPaletteProject.ts";

const project = { id: "p", title: "new", workspaceRoot: "/new", defaultModelSelection: null, scripts: [], createdAt: "now", updatedAt: "now", deletedAt: null };
const missing = { ok: false, error: { code: "not_found", reason: "workspace_root_not_found", message: "missing" } };
const client = (command: ReturnType<typeof vi.fn>) => ({ command }) as unknown as Pick<HostClient, "command">;

describe("palette project creation", () => {
  it("creates only after a missing folder when requested", async () => {
    const command = vi.fn().mockResolvedValueOnce(missing).mockResolvedValueOnce({ ok: true, value: { projectCreated: project } });
    expect(await openPaletteProject(client(command), "/new", { createIfMissing: true, title: "new" })).toEqual({ project, created: true });
    expect(command.mock.calls).toEqual([[{ type: "open_project_folder", workspaceRoot: "/new" }], [{ type: "create_project", workspaceRoot: "/new", title: "new", createWorkspaceRootIfMissing: true }]]);
  });
  it("opens existing projects without creating", async () => {
    const command = vi.fn().mockResolvedValue({ ok: true, value: { projectOpened: { project, created: false } } });
    expect(await openPaletteProject(client(command), "/new", { createIfMissing: true, title: "new" })).toEqual({ project, created: false });
    expect(command).toHaveBeenCalledTimes(1);
  });
  it("returns refusals and never creates without the flag", async () => {
    const command = vi.fn().mockResolvedValueOnce(missing).mockResolvedValueOnce({ ok: false, error: { code: "unavailable", reason: "other", message: "denied" } });
    expect(await openPaletteProject(client(command), "/new")).toEqual({ error: "missing" });
    expect(await openPaletteProject(client(command), "/new", { createIfMissing: true, title: "new" })).toEqual({ error: "denied" });
    expect(command).toHaveBeenCalledTimes(2);
  });
});
