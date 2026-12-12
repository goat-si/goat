import { describe, expect, it } from "vitest";
import { useNavigate } from "./npm-shims/tanstack-react-router";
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

  it("a location set through the shell is the one a navigator installed through the barrel resolves against", () => {
    const seen: unknown[] = [];
    barrel.setV1Navigator((next) => { seen.push(next); });
    shell.setV1Location({ pathname: "/settings/general", hash: "", search: { scope: "all" } });
    void useNavigate()({ hash: "snooze-options", hashScrollIntoView: false });
    expect(seen).toEqual([{ pathname: "/settings/general", hash: "snooze-options", search: { scope: "all" }, hashOnly: true }]);
  });
});
