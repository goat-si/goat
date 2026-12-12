// @ts-check
// The path helpers every scoped rule relies on, with Windows and POSIX paths.

import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { isJsxPath, isTestPath, isUnderPrefix, relativeLintPath, toPosixPath } from "../src/lib/files.js";

describe("toPosixPath", () => {
  it("turns backslashes into slashes", () => {
    assert.equal(toPosixPath("apps\\mobile\\src\\x.ts"), "apps/mobile/src/x.ts");
    assert.equal(toPosixPath("/repo/apps/x.ts"), "/repo/apps/x.ts");
  });
});

describe("relativeLintPath", () => {
  it("makes a POSIX file relative to the lint directory", () => {
    assert.equal(relativeLintPath("/home/ci/goat/apps/web/src/A.tsx", "/home/ci/goat"), "apps/web/src/A.tsx");
    assert.equal(relativeLintPath("/home/ci/goat/apps/web/src/A.tsx", "/home/ci/goat/"), "apps/web/src/A.tsx");
  });

  it("makes a Windows file relative, ignoring the case of the drive letter", () => {
    assert.equal(relativeLintPath("C:\\work\\goat\\apps\\web\\src\\A.tsx", "C:\\work\\goat"), "apps/web/src/A.tsx");
    assert.equal(relativeLintPath("c:\\work\\goat\\apps\\web\\src\\A.tsx", "C:\\work\\goat"), "apps/web/src/A.tsx");
  });

  it("keeps the whole path for a file outside the lint directory or a sibling with a longer name", () => {
    assert.equal(relativeLintPath("D:\\other\\apps\\x.ts", "C:\\work\\goat"), "D:/other/apps/x.ts");
    assert.equal(relativeLintPath("/home/ci/goat-old/apps/x.ts", "/home/ci/goat"), "/home/ci/goat-old/apps/x.ts");
    assert.equal(relativeLintPath("/home/ci/goat/apps/x.ts", undefined), "/home/ci/goat/apps/x.ts");
  });

  it("compares POSIX directories with their case", () => {
    assert.equal(relativeLintPath("/Home/ci/goat/apps/x.ts", "/home/ci/goat"), "/Home/ci/goat/apps/x.ts");
  });
});

describe("isUnderPrefix", () => {
  const prefixes = ["apps/mobile/src/", "./packages/client-runtime/"];

  it("matches relative and absolute paths on both platforms", () => {
    assert.equal(isUnderPrefix("apps/mobile/src/lib/a.ts", prefixes), true);
    assert.equal(isUnderPrefix("apps\\mobile\\src\\lib\\a.ts", prefixes), true);
    assert.equal(isUnderPrefix("C:/work/goat/packages/client-runtime/src/a.ts", prefixes), true);
    assert.equal(isUnderPrefix("C:\\work\\goat\\packages\\client-runtime\\src\\a.ts", prefixes), true);
  });

  it("matches whole path segments only", () => {
    assert.equal(isUnderPrefix("otherapps/mobile/src/a.ts", prefixes), false);
    assert.equal(isUnderPrefix("apps/mobile/srcs/a.ts", prefixes), false);
    assert.equal(isUnderPrefix("apps/mobile/src", prefixes), false);
  });

  it("accepts a prefix written with backslashes", () => {
    assert.equal(isUnderPrefix("apps/web/src/features/x.ts", ["apps\\web\\src\\features\\"]), true);
  });
});

describe("isTestPath", () => {
  it("recognizes tests, harnesses and fixtures", () => {
    for (const path of [
      "apps/web/src/a.test.tsx",
      "apps/web/src/a.browser.test.tsx",
      "apps/web/e2e/real.spec.ts",
      "packages/client-runtime/src/rpc/client.testkit.ts",
      "apps/web/src/host/client.test-utils.ts",
      "apps/mobile/src/features/goat-bot/useMobileGoatBotSession.testHarness.tsx",
      "packages/client-runtime/src/rpc/sessionTestHarness.ts",
      "apps/mobile/src/testing/memoryNativeHarness.tsx",
      "apps\\mobile\\src\\__tests__\\a.ts",
      "tools/oxlint-plugin-goat2/tests/helpers.js",
    ]) {
      assert.equal(isTestPath(path), true, path);
    }
  });

  it("leaves shipping code alone", () => {
    for (const path of ["apps/web/src/latest.ts", "apps/web/src/contest/Board.tsx", "packages/client-runtime/src/rpc/client.ts"]) {
      assert.equal(isTestPath(path), false, path);
    }
  });
});

describe("isJsxPath", () => {
  it("is true for .jsx and .tsx only", () => {
    assert.equal(isJsxPath("a/B.tsx"), true);
    assert.equal(isJsxPath("a/B.jsx"), true);
    assert.equal(isJsxPath("a/b.ts"), false);
  });
});
