import { describe, expect, it } from "vitest";
import { isSafeRevealPath } from "./computerUseViewModel.ts";

describe("reveal paths", () => {
  it("accepts absolute POSIX and drive paths and rejects UNC, traversal, flags, streams and control characters", () => {
    expect(isSafeRevealPath("/Applications/GOAT.app", "macos")).toBe(true);
    expect(isSafeRevealPath("C:/GOAT/helper.exe", "windows")).toBe(true);
    for (const bad of ["//host/share", "/a/../b", "-rf", "relative/p", "/a\nb"]) expect(isSafeRevealPath(bad)).toBe(false);
    expect(isSafeRevealPath("C:\\a:stream", "windows")).toBe(false);
    expect(isSafeRevealPath("C:\\GOAT\\x.exe", "macos")).toBe(false);
  });
});
