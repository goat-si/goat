import { describe, expect, it } from "vite-plus/test";
import { resolveProviderInteractionMode } from "./legacy-plan-mode";

describe("host Plan support", () => {
  it("ignores an old Plan draft when the provider omits the capability", () => {
    expect(resolveProviderInteractionMode({}, "plan")).toBe("default");
  });
});
