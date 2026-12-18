import { describe, expect, it, vi } from "vitest";

vi.mock("@pierre/diffs/worker/worker.js?worker", () => ({
  default: class FakeWorker {
    terminate() {}
  },
}));

import { DIFF_VIEW_UNSAFE_CSS } from "./StyledDiffCodeView";

describe("StyledDiffCodeView expand-gated @starting-style", () => {
  it("gates @starting-style opacity and transition to explicit expand custom properties with no-op defaults", () => {
    expect(DIFF_VIEW_UNSAFE_CSS).toContain("var(--goat-diff-expand-transition, none)");
    expect(DIFF_VIEW_UNSAFE_CSS).toContain("var(--goat-diff-expand-start-opacity, 1)");
    expect(DIFF_VIEW_UNSAFE_CSS).not.toMatch(/@starting-style\s*\{[\s\S]*?opacity:\s*0\s*;/);
  });
});
