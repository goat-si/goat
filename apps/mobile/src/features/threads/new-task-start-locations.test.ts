import { describe, expect, it } from "vite-plus/test";
import { EnvironmentId } from "@goat2/contracts";
import {
  folderStartLocation,
  mergeNewTaskStartLocations,
  noProjectStartLocation,
  normalizeStartFolderPath,
  startLocationFromRef,
} from "./new-task-start-locations";

const env = EnvironmentId.make("env-lidge");
describe("new thread start locations", () => {
  it.each([
    [" /home/me/ ", "/home/me"],
    ["/", "/"],
    ["~", "~"],
    ["~/code/", "~/code"],
    ["~\\code\\", "~\\code"],
    ["C:\\", "C:\\"],
    ["C:////", "C:/"],
    ["C:/Users/me/", "C:/Users/me"],
    ["\\\\server\\share\\", "\\\\server\\share"],
  ])("normalizes %s", (raw, path) =>
    expect(normalizeStartFolderPath(raw)).toEqual({ ok: true, path }),
  );
  it.each([
    ["", "empty"],
    ["  ", "empty"],
    ["src", "not_absolute"],
    ["./x", "not_absolute"],
    ["C:relative", "not_absolute"],
  ])("rejects %s", (raw, reason) =>
    expect(normalizeStartFolderPath(raw)).toEqual({ ok: false, reason }),
  );
  it("round trips folder and no-project refs and rejects remote and unnormalized ids", () => {
    const scratch = noProjectStartLocation(env);
    const folder = folderStartLocation(env, "/srv/work");
    expect(startLocationFromRef({ environmentId: env, projectId: scratch.id })).toEqual(scratch);
    expect(startLocationFromRef({ environmentId: env, projectId: folder.id })).toEqual(folder);
    expect(
      startLocationFromRef({ environmentId: env, projectId: "goat2-folder:remote:abc" }),
    ).toBeNull();
    expect(
      startLocationFromRef({ environmentId: env, projectId: "goat2-folder:/srv/work/" }),
    ).toBeNull();
  });
  it("merges by environment and id with real projects winning", () => {
    const folder = folderStartLocation(env, "/srv/work");
    const real = { ...folder, title: "real" };
    const other = noProjectStartLocation(env);
    expect(folderStartLocation(env, "C:\\").title).toBe("C:\\");
    expect(mergeNewTaskStartLocations([real], [folder, other])).toEqual([real, other]);
  });
});
