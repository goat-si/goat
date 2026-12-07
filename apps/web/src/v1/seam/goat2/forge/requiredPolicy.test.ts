import { describe, expect, it } from "vitest";
import { mergeRequiredContexts } from "./pullRequestPresentation";

const check = { name: "ci", status: "success" as const, description: null, url: "https://github.com/a/b/actions/runs/1" };
const policy = (appId: number | null, checkAppId?: number) => ({ state: "complete" as const, contexts: [{ name: "ci", appId }], checkApps: checkAppId === undefined ? [] : [{ name: "ci", url: check.url, appId: checkAppId }] });
const missing = (checks: ReturnType<typeof mergeRequiredContexts>) => checks.filter((item) => item.placeholder === true);

describe("app-scoped required check matching", () => {
  it("requires proof for an app-scoped check with an unknown required bit", () => {
    expect(missing(mergeRequiredContexts([check], undefined, policy(7)))).toHaveLength(1);
    expect(missing(mergeRequiredContexts([check], undefined, policy(7, 8)))).toHaveLength(1);
    expect(missing(mergeRequiredContexts([check], undefined, policy(7, 7)))).toHaveLength(0);
    expect(missing(mergeRequiredContexts([{ ...check, required: true }], undefined, policy(7)))).toHaveLength(0);
    expect(missing(mergeRequiredContexts([check], undefined, policy(null)))).toHaveLength(0);
  });
  it("does not conflate duplicate names or duplicate reported identities", () => {
    const requirements = { state: "complete" as const, contexts: [{ name: "ci", appId: 7 }, { name: "ci", appId: 8 }], checkApps: [{ name: "ci", url: check.url, appId: 7 }] };
    expect(missing(mergeRequiredContexts([check], undefined, requirements))).toHaveLength(1);
    expect(missing(mergeRequiredContexts([check, check], undefined, policy(7, 7)))).toHaveLength(1);
    expect(missing(mergeRequiredContexts([{ ...check, required: true }], undefined, { ...requirements, checkApps: [] }))).toHaveLength(2);
  });
});
