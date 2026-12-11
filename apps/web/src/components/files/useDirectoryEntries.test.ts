// Lane P3-F seam: which folders the Files tree watches.
import { expect, it } from "vitest";
import { openWatchSet } from "./useDirectoryEntries";

it("watches the root and listed open folders whose ancestors are all open", () => {
  const listed = new Set(["src", "src/lib", "docs", "docs/a", "pkg/inner"]);
  expect(openWatchSet(["src/", "src/lib/", "docs/a/", "pkg/inner/", "never-listed/"], (p) => listed.has(p))).toEqual([
    "",
    "src",
    "src/lib",
  ]);
  expect(openWatchSet([], () => true)).toEqual([""]);
});
