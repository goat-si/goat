import { describe, expect, it } from "vitest";
import { classifyChangedFile, isTestChangedFile } from "./changedFileKind.ts";

describe("classifyChangedFile", () => {
  it("classifies Storybook files as tests without overriding generated or mock files", () => {
    for (const path of ["src/Button.stories.tsx", "src/Button.stories.mdx", "src\\Button.STORIES.TSX"]) {
      expect(classifyChangedFile(path)).toBe("tests");
    }
    expect(classifyChangedFile("src/Button.stories.generated.ts")).toBe("generated");
    expect(classifyChangedFile("__mocks__/Button.stories.tsx")).toBe("mocks");
    expect(classifyChangedFile(".storybook/main.ts")).toBe("code");
  });

  it.each([
    ["src/contest.py", "code"],
    ["test/fixtures/pr.json", "mocks"],
    ["src/MockTransport.ts", "mocks"],
    ["src/FakeClock.ts", "mocks"],
    ["src/Foo.Mock.ts", "mocks"],
    ["src/Mockup.ts", "code"],
    ["src/Stubborn.ts", "code"],
    ["pnpm-lock.yaml", "generated"],
    ["convex/_generated/api.d.ts", "generated"],
    ["src/agent.eval.ts", "tests"],
    ["evals/title-generation.ts", "tests"],
    ["README.md", "docs"],
    ["tests/README.md", "tests"],
  ] as const)("%s is %s", (path, kind) => {
    expect(classifyChangedFile(path)).toBe(kind);
  });
});

describe("kind precedence", () => {
  it.each([
    ["src/__tests__/schema.generated.ts", "generated"],
    ["tests/fixtures/pnpm-lock.yaml", "generated"],
    ["generated/mocks/client.test.ts", "generated"],
    ["tests/__mocks__/api.ts", "mocks"],
    ["src/Foo.mock.test.ts", "tests"],
    ["fixtures/README.md", "mocks"],
    ["docs/guide.test.md", "tests"],
    ["e2e/notes.txt", "tests"],
    ["docs/requirements.txt", "code"],
    ["src\\Generated\\Api.cs", "generated"],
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

  it("counts tests and mocks as test files", () => {
    expect(isTestChangedFile("src/a.test.ts")).toBe(true);
    expect(isTestChangedFile("src/a.mock.ts")).toBe(true);
    expect(isTestChangedFile("pnpm-lock.yaml")).toBe(false);
    expect(isTestChangedFile("README.md")).toBe(false);
  });
});
