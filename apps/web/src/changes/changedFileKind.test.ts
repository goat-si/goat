// changedFileKind.ts: GOAT 1's cases (packages/shared/src/changedFileKind.test.ts), precedence cases, and a
// parity sweep comparing the local copy with the GOAT 1 module over the sample paths below.
import type { PullRequestChangeBreakdown } from "@goat2/contracts";
import * as v1 from "@goat2/shared/changedFileKind";
import { describe, expect, expectTypeOf, it } from "vitest";
import { classifyChangedFile, isTestChangedFile, summarizeChangedFiles, type ChangedFileKinds } from "./changedFileKind";

const PARITY_PATHS = [
  "",
  "/",
  "src/",
  "src/app.ts",
  "src/latest/index.ts",
  "src/contest.py",
  "src/inspection.ts",
  "src/generator.ts",
  "src/snapshot.ts",
  "src/minimal.ts",
  "pnpm-lock.yaml",
  "apps/web/package-lock.json",
  "Cargo.lock",
  "CARGO.LOCK",
  "go.sum",
  "uv.lock",
  "Gemfile.lock",
  "src/schema.generated.ts",
  "src/api.gen.ts",
  "lib/model.g.dart",
  "proto/service.pb.go",
  "py/service_pb2.py",
  "py/service_pb2_grpc.py",
  "cpp/service.pb.cc",
  "cpp/service.pb.h",
  "public/app.min.js",
  "public/app.min.css",
  "public/app.js.map",
  "public/app.css.map",
  "src/__generated__/schema.ts",
  "convex/_generated/api.d.ts",
  "Generated/Foo.swift",
  "src/__snapshots__/card.test.tsx.snap",
  "src/Foo.mock.ts",
  "src/Foo.Mocks.ts",
  "src/pr.fixture.json",
  "src/client.stub.go",
  "src/clock.fakes.ts",
  "src/MockTransport.ts",
  "src/mock.ts",
  "src/mocks_data.ts",
  "src/Fixture-set.json",
  "src/FakeClock.ts",
  "src/Fakes.ts",
  "src/Mockup.ts",
  "src/Stubborn.ts",
  "src/Fakery.ts",
  "test/fixtures/pr.json",
  "__mocks__/Button.stories.tsx",
  "pkg/testdata/input.txt",
  "Mocks/Thing.cs",
  "src/Button.test.tsx",
  "src/Button.spec.ts",
  "e2e/login.e2e.ts",
  "src/agent.eval.ts",
  "src/Button.stories.tsx",
  "src/Button.stories.mdx",
  "src\\Button.STORIES.TSX",
  "src/Button.stories.generated.ts",
  "pkg/foo_test.go",
  "lib/foo_spec.rb",
  "py/test_runner.py",
  "py/conftest.py",
  "vitest.setup.ts",
  "jest.setup.js",
  "src/FooTest.java",
  "src/FooTests.kt",
  "src/FooSpec.scala",
  "src/Latest.java",
  "src/footest.java",
  "src\\__tests__\\win.ts",
  "cypress/support/commands.ts",
  "evals/title-generation.ts",
  "Tests/Unit/Foo.swift",
  "spec/models/user.rb",
  ".storybook/main.ts",
  "README.md",
  "docs/guide.mdx",
  "CHANGELOG.markdown",
  "docs/index.rst",
  "docs/manual.adoc",
  "NOTES.TXT",
  "tests/README.md",
  "requirements.txt",
  "requirements-dev.txt",
  "constraints.txt",
  "CMakeLists.txt",
  "public/robots.txt",
  "llms.txt",
  "src/__tests__/schema.generated.ts",
  "tests/fixtures/pnpm-lock.yaml",
  "generated/mocks/client.test.ts",
  "tests/__mocks__/api.ts",
  "src/Foo.mock.test.ts",
  "fixtures/README.md",
  "docs/guide.test.md",
  "e2e/notes.txt",
  "docs/requirements.txt",
  "src/mockClock.ts",
  "src/MockClock.ts",
  "src/Footest.java",
  "src/mockup.ts",
];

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

describe("parity with GOAT 1 changedFileKind", () => {
  it("classifies every path the same way", () => {
    for (const path of PARITY_PATHS) {
      expect([path, classifyChangedFile(path)]).toEqual([path, v1.classifyChangedFile(path)]);
      expect([path, isTestChangedFile(path)]).toEqual([path, v1.isTestChangedFile(path)]);
    }
  });

  it("sums the same breakdown", () => {
    const files = PARITY_PATHS.map((path, index) => ({ path, additions: index + 1, deletions: index * 2 }));
    expect(summarizeChangedFiles(files)).toEqual(v1.summarizeChangedFiles(files));
    expect(summarizeChangedFiles([])).toEqual(v1.summarizeChangedFiles([]));
  });

  it("keeps the PullRequestChangeBreakdown shape", () => {
    // The contract's struct is readonly; the local type is the same shape with mutable buckets (summarizeChangedFiles adds into them).
    type ReadonlyKinds = { readonly [K in keyof ChangedFileKinds]: Readonly<ChangedFileKinds[K]> };
    expectTypeOf<ReadonlyKinds>().toEqualTypeOf<NonNullable<PullRequestChangeBreakdown>>();
  });
});
