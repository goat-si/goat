import { describe, expect, it } from "vitest";
import * as shell from "./surfaces.shell.ts";
import * as barrel from "./surfaces.ts";

// P14-5 (devlog 2026-12-13-p14-5-web-entry-bundle-diet): entry modules import the shell seam and lazy code imports the
// barrel, so both must hand out the very same objects: one deferred surface (its loaded state, its preload), one V1
// location behind setV1Location and setV1Navigator, one lazy component.
describe("surfaces.shell.ts", () => {
  it("every export is the barrel's same object", () => {
    const names = Object.keys(shell);
    expect(names.length).toBeGreaterThan(90);
    for (const name of names) expect((barrel as Record<string, unknown>)[name], name).toBe((shell as Record<string, unknown>)[name]);
  });

  it("a deferred surface preloaded through the shell is loaded for the barrel", async () => {
    await shell.V1ThreadRightPanel.preload();
    await expect(barrel.V1ThreadRightPanel.preload()).resolves.toBeUndefined();
    expect(barrel.V1ThreadRightPanel).toBe(shell.V1ThreadRightPanel);
  });
});
