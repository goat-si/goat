import { describe, expect, it } from "vitest";

import {
  parseScopedProjectKey,
  parseScopedThreadKey,
  scopedThreadKey,
  scopeThreadRef,
  splitScopedKey,
} from "./scopedRefs.ts";

const plain = { environmentId: String, threadId: String, projectId: String };

describe("scoped refs", () => {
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
});
