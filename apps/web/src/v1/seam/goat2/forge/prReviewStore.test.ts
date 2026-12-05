import { afterEach, describe, expect, it } from "vitest";
import { usePullRequestReviewStore } from "../../../components/pullRequest/pullRequestReviewStore";

const revision = { baseSha: "base", headSha: "head" };
const draft = { id: "one", sourceRevision: revision, path: "src/a.ts", position: { kind: "added" as const, newLine: 1 }, body: "Before" };
afterEach(() => usePullRequestReviewStore.setState({ groups: {} }));
describe("review draft scope and completion", () => {
  it("keeps edits and later drafts when the submitted snapshot settles", () => {
    const store = usePullRequestReviewStore.getState();
    store.add("machine-a:thread-a:pr-a", draft); store.setSummary("machine-a:thread-a:pr-a", revision, "Old summary");
    store.edit("machine-a:thread-a:pr-a", revision, "one", "Edited while pending");
    store.add("machine-a:thread-a:pr-a", { ...draft, id: "two", body: "Later draft" });
    store.setSummary("machine-a:thread-a:pr-a", revision, "New summary");
    store.settle("machine-a:thread-a:pr-a", revision, [draft], "Old summary");
    const group = Object.values(usePullRequestReviewStore.getState().groups)[0];
    expect(group?.comments.map((entry) => entry.body)).toEqual(["Edited while pending", "Later draft"]);
    expect(group?.summary).toBe("New summary");
  });
  it("keeps other scopes and revisions separate", () => {
    const store = usePullRequestReviewStore.getState();
    store.add("machine-a:thread-a:pr-a", draft);
    store.add("machine-b:thread-a:pr-a", { ...draft, id: "remote" });
    store.add("machine-a:thread-a:pr-a", { ...draft, id: "new-revision", sourceRevision: { ...revision, headSha: "new" } });
    store.settle("machine-a:thread-a:pr-a", revision, [draft], "");
    const groups = Object.values(usePullRequestReviewStore.getState().groups);
    expect(groups.find((group) => group.scope === "machine-b:thread-a:pr-a")?.comments[0]?.id).toBe("remote");
    expect(groups.find((group) => group.revision.headSha === "new")?.comments[0]?.id).toBe("new-revision");
  });
  it("retains an unfinished edit of a submitted comment", () => {
    const store = usePullRequestReviewStore.getState();
    store.add("scope", draft);
    store.setWorking("scope", revision, { path: draft.path, position: draft.position, sourceRevision: revision, editingId: draft.id, body: "Unfinished edit" });
    store.settle("scope", revision, [draft], "");
    const group = Object.values(usePullRequestReviewStore.getState().groups)[0];
    expect(group?.comments[0]?.id).toBe(draft.id);
    expect(group?.working?.body).toBe("Unfinished edit");
  });
});
