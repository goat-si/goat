import { describe, expect, it } from "vitest";
import { PR_DETAIL } from "./forgeUi.fixtures";
import { pullRequestIsHeld } from "./pullRequestHold";

describe("pull request hold detection", () => {
  it("recognizes normalized hold labels and rendered markdown directives", () => {
    expect(pullRequestIsHeld({ ...PR_DETAIL, summary: { ...PR_DETAIL.summary, labels: [{ name: "Don't merge", color: null }] } })).toBe(true);
    for (const body of ["HOLD: wait", "> **HOLD**: wait", "- HOLD: wait"]) expect(pullRequestIsHeld({ ...PR_DETAIL, body })).toBe(true);
  });
  it("does not treat fenced code or HTML comments as hold directives", () => {
    for (const body of ["```\nHOLD: example\n```", "<!-- HOLD: example -->", "not a HOLD directive"]) expect(pullRequestIsHeld({ ...PR_DETAIL, body })).toBe(false);
  });
});
