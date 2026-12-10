import { describe, expect, it } from "vitest";

import {
  parseScopedProjectKey,
  parseScopedThreadKey,
  scopedProjectKey,
  scopedThreadKey,
  scopeProjectRef,
  scopeThreadRef,
  splitScopedKey,
} from "./scopedRefs.ts";

const plain = { environmentId: String, threadId: String, projectId: String };

describe("scoped refs", () => {
  it("writes a key as environment, colon, local id", () => {
    expect(scopedThreadKey(scopeThreadRef("env-1", "thread-1"))).toBe("env-1:thread-1");
    expect(scopedProjectKey(scopeProjectRef("env-1", "project-1"))).toBe("env-1:project-1");
  });

  it("splits at the first colon, so a local id may hold more colons", () => {
    expect(splitScopedKey("env:thread:with:colons")).toEqual({ environmentId: "env", localId: "thread:with:colons" });
    expect(parseScopedThreadKey(scopedThreadKey(scopeThreadRef("env", "a:b")), plain)).toEqual({ environmentId: "env", threadId: "a:b" });
  });

  it("rejects keys with an empty side or no separator", () => {
    for (const key of ["", "env", ":thread", "env:", ":"]) {
      expect(splitScopedKey(key)).toBeNull();
      expect(parseScopedThreadKey(key, plain)).toBeNull();
      expect(parseScopedProjectKey(key, plain)).toBeNull();
    }
  });

  it("builds each id with the caller's maker", () => {
    const make = { environmentId: (raw: string) => `E(${raw})`, projectId: (raw: string) => `P(${raw})` };
    expect(parseScopedProjectKey("env:proj", make)).toEqual({ environmentId: "E(env)", projectId: "P(proj)" });
  });

  it("keys a ref that carries both ids by its project id, as v1 did", () => {
    const both = { environmentId: "env", threadId: "thread", projectId: "project" };
    expect(scopedThreadKey(both)).toBe("env:project");
    expect(scopedProjectKey(both)).toBe("env:project");
  });
});
