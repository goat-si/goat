import { expect, it } from "vitest";
import { collectDirectoryPaths, diffFileTreeModel } from "./diffFileTree.logic";

it("preserves directory prefixes and unique conflicting names", () => {
  expect(collectDirectoryPaths([])).toEqual([]);
  expect(collectDirectoryPaths(["a/b/c", "a/😀/x"])).toEqual(["a/", "a/b/", "a/😀/"]);
  const model = diffFileTreeModel(["a", "a/x", "a\u200b", "a\u200b\u200b"]);
  expect(model.modelPath("a")).toBe("a\u200b\u200b\u200b");
  expect(model.selectionPath(model.modelPath("a"))).toBe("a");
  expect(collectDirectoryPaths([`${"a/".repeat(1000)}file`])).toHaveLength(1000);
});
