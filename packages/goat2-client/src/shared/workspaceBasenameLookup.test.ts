import { expect, it } from "vitest";
import { pickProjectLinkMatch, pickWorkspaceLinkMatch } from "./workspaceBasenameLookup.ts";

const cwd = "C:\\work\\repo";
const file = (path: string) => ({ kind: "file" as const, path });

it("resolves a unique Windows chat link suffix with mixed separators and casing", () => {
  const entries = [file("packages/app/src/Main.ts")];
  expect(pickWorkspaceLinkMatch("SRC\\main.ts", cwd, entries)).toBe("packages/app/src/Main.ts");
  expect(pickWorkspaceLinkMatch("SRC/main.ts", "/work/repo", entries)).toBeNull();
  expect(pickWorkspaceLinkMatch("SRC/main.ts", cwd, [...entries, file("other/src/main.ts")])).toBeNull();
});

it("prefers exact spelling and leaves ambiguous Windows subproject links unresolved", () => {
  const entries = [file("src/Main.ts"), file("src/main.ts")];
  expect(pickWorkspaceLinkMatch("repo/src/main.ts", cwd, entries)).toBe("src/main.ts");
  expect(pickWorkspaceLinkMatch("repo/src/MAIN.ts", cwd, entries)).toBeNull();
  expect(pickProjectLinkMatch("repo/src/MAIN.ts", [{ root: cwd, entries }])).toBeNull();
});
