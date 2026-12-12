import { describe, expect, it, vi } from "vitest";
import type { Project } from "@goat2/contracts-rs";
import type { HostClient } from "./host/client.ts";
import { EMPTY_PROJECT_SCRIPT_INPUT } from "./components/projectScriptEditorModel";
import { squashAtomCommandFailure } from "~/runtime-overrides/client-runtime/state/runtime.ts";
import { projectScriptActions } from "./projectScriptActions";

const project = { id: "p", scripts: [{ id: "setup", name: "Setup", command: "old", icon: "play", runOnWorktreeCreate: true }] } as Project;
const input = { ...EMPTY_PROJECT_SCRIPT_INPUT, name: "Build", command: "pnpm build", runOnWorktreeCreate: true, waitForSetup: true };

describe("project script actions", () => {
  it("adds a script and releases the previous setup role", async () => {
    const command = vi.fn().mockResolvedValue({ ok: true });
    const actions = projectScriptActions({ command } as unknown as HostClient, project, [project], null);
    expect((await actions.add(input))._tag).toBe("Success");
    expect(command).toHaveBeenCalledWith({ type: "update_project", projectId: "p", scripts: [
      { ...project.scripts[0], runOnWorktreeCreate: false },
      { id: "build", name: "Build", command: "pnpm build", icon: "play", runOnWorktreeCreate: true, async: false },
    ] });
  });
  it("surfaces host refusals and does not silently save shortcuts", async () => {
    const command = vi.fn().mockResolvedValue({ ok: false, error: { message: "Host refused" } });
    const actions = projectScriptActions({ command } as unknown as HostClient, project, [project], null);
    const result = await actions.update("setup", input);
    expect(result._tag).toBe("Failure");
    if (result._tag === "Failure") expect(squashAtomCommandFailure(result)).toEqual(new Error("Host refused"));
    const shortcut = await actions.add({ ...input, keybinding: "mod+b" });
    expect(shortcut._tag).toBe("Failure");
    expect(command).toHaveBeenCalledTimes(1);
  });
});
