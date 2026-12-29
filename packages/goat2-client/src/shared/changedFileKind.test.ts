import { describe, expect, it } from "vitest";
import { classifyChangedFile } from "./changedFileKind.ts";

describe("classifyChangedFile", () => {
  it("classifies Storybook files as tests without overriding generated or mock files", () => {
    for (const path of ["src/Button.stories.tsx", "src/Button.stories.mdx", "src\\Button.STORIES.TSX"]) {
      expect(classifyChangedFile(path)).toBe("tests");
    }
    expect(classifyChangedFile("src/Button.stories.generated.ts")).toBe("generated");
    expect(classifyChangedFile("__mocks__/Button.stories.tsx")).toBe("mocks");
    expect(classifyChangedFile(".storybook/main.ts")).toBe("code");
  });
});

describe("kind precedence", () => {
  it.each([
    ["src\\Generated\\Api.cs", "generated"],
    ["tests/__mocks__/api.ts", "mocks"],
    ["generated/mocks/client.test.ts", "generated"],
  ] as const)("%s is %s", (path, kind) => {
    expect(classifyChangedFile(path)).toBe(kind);
  });

  it("keeps the case-sensitive name rules", () => {
    expect(classifyChangedFile("src/mockClock.ts")).toBe("mocks");
    expect(classifyChangedFile("src/mockup.ts")).toBe("code");
    expect(classifyChangedFile("src/MockClock.ts")).toBe("mocks");
    expect(classifyChangedFile("src/FooTest.java")).toBe("tests");
    expect(classifyChangedFile("src/Footest.java")).toBe("code");
  });
});
