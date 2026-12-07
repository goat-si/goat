import { describe, expect, it, vi } from "vitest";
import type { HostClient } from "../../../../host/client.ts";
import { __resetPaletteProjectKeysForTests, openPaletteProject } from "./openPaletteProject.ts";

const project = { id: "p", title: "new", workspaceRoot: "/new", defaultModelSelection: null, scripts: [], createdAt: "now", updatedAt: "now", deletedAt: null };
const missing = { ok: false, error: { code: "not_found", reason: "workspace_root_not_found", message: "missing" } };
const client = (command: ReturnType<typeof vi.fn>) => ({ command }) as unknown as Pick<HostClient, "command">;

describe("palette project creation", () => {
  it("creates only after a missing folder when requested", async () => {
    const command = vi.fn().mockResolvedValueOnce(missing).mockResolvedValueOnce({ ok: true, value: { projectCreated: project } });
    expect(await openPaletteProject(client(command), "/new", { createIfMissing: true, title: "new" })).toEqual({ project, created: true });
    expect(command.mock.calls).toEqual([[{ type: "open_project_folder", workspaceRoot: "/new" }, expect.any(String)], [{ type: "create_project", workspaceRoot: "/new", title: "new", createWorkspaceRootIfMissing: true }, expect.any(String)]]);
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
  // Lane RP review P2: an add whose outcome is unknown (the link to the other machine dropped after sending) keeps its
  // request key, so adding the same folder again replays the host's answer instead of adding it twice.
  it("adds the same folder again under the same key after an unknown outcome, and a fresh key after a known one", async () => {
    __resetPaletteProjectKeysForTests();
    const machine = { nodeId: "cc-07", name: "cc-07" };
    const unknown = { ok: false, error: { code: "unknown_outcome", reason: "unknown_outcome", message: "cc-07 may have added this project; add it again to check" } };
    const command = vi.fn()
      .mockResolvedValueOnce(unknown)
      .mockResolvedValueOnce({ ok: true, value: { projectOpened: { project, created: true } } })
      .mockResolvedValueOnce({ ok: true, value: { projectOpened: { project, created: false } } });
    expect(await openPaletteProject(client(command), "/new", undefined, machine)).toEqual({ error: "cc-07 may have added this project; add it again to check" });
    expect(await openPaletteProject(client(command), "/new", undefined, machine)).toEqual({ project, created: true });
    await openPaletteProject(client(command), "/new", undefined, machine);
    const keys = command.mock.calls.map((call) => call[1]);
    expect(command.mock.calls[0]![0]).toEqual({ type: "open_project_folder", workspaceRoot: "/new", machine });
    expect(keys[1]).toBe(keys[0]);
    expect(keys[2]).not.toBe(keys[0]);
  });
  // Review r2 P2s: a Create & Add with an unknown outcome is sent again first under its key; a send refused here before
  // anything left (not connected) keeps the key of the unknown one.
  it("replays an uncertain create first and keeps an uncertain key through a refusal that sent nothing", async () => {
    __resetPaletteProjectKeysForTests();
    const machine = { nodeId: "cc-07", name: "cc-07" };
    const unknown = { ok: false, error: { code: "unknown_outcome", reason: "unknown_outcome", message: "may have" } };
    const offline = { ok: false, error: { code: "unavailable", reason: "not_connected", message: "Not connected to the host." } };
    const command = vi.fn()
      .mockResolvedValueOnce(missing)
      .mockResolvedValueOnce(unknown)
      .mockResolvedValueOnce(offline)
      .mockResolvedValueOnce({ ok: true, value: { projectCreated: project } });
    const add = () => openPaletteProject(client(command), "/new", { createIfMissing: true, title: "new" }, machine);
    expect(await add()).toEqual({ error: "may have" });
    expect(await add()).toEqual({ error: "Not connected to the host." });
    expect(await add()).toEqual({ project, created: true });
    const calls = command.mock.calls.map(([frame, key]) => [frame.type, key]);
    expect(calls.map(([type]) => type)).toEqual(["open_project_folder", "create_project", "create_project", "create_project"]);
    expect(calls[2]![1]).toBe(calls[1]![1]);
    expect(calls[3]![1]).toBe(calls[1]![1]);
  });
});
