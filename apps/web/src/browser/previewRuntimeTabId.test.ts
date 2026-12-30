import { EnvironmentId, ThreadId } from "@goat2/contracts";
import { describe, expect, it } from "vitest";

import { previewRuntimeTabId } from "./previewRuntimeTabId";

describe("previewRuntimeTabId", () => {
  it("names a different runtime tab after the server epoch changes", () => {
    const ref = {
      environmentId: EnvironmentId.make("environment-a"),
      threadId: ThreadId.make("thread-a"),
    };
    const runtimeTabId = previewRuntimeTabId(ref, "epoch-a", "tab_1");

    expect(previewRuntimeTabId(ref, "epoch-a", "tab_1")).toBe(runtimeTabId);
    expect(previewRuntimeTabId(ref, "epoch-b", "tab_1")).not.toBe(runtimeTabId);
  });
});
