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
  it("removes a submitted comment while retaining an unfinished edit separately", () => {
    const store = usePullRequestReviewStore.getState();
    store.add("scope", draft);
    store.setWorking("scope", revision, { path: draft.path, position: draft.position, sourceRevision: revision, editingId: draft.id, body: "Unfinished edit" });
    store.settle("scope", revision, [draft], "");
    const group = Object.values(usePullRequestReviewStore.getState().groups)[0];
    expect(group?.comments).toEqual([]);
    expect(group?.working?.body).toBe("Unfinished edit");
    expect(group?.working?.submittedBody).toBe("Before");
    store.setWorking("scope", revision, null);
    expect(Object.values(usePullRequestReviewStore.getState().groups)).toEqual([]);
  });
  it("moves only the unchanged source and preserves it on a mismatch", () => {
    const store = usePullRequestReviewStore.getState(), next = { baseSha: "base", headSha: "next" };
    store.add("scope", draft);
    const working = { path: "src/b.ts", position: { kind: "added" as const, newLine: 4 }, sourceRevision: next, body: "Moved", moveSource: { kind: "comment" as const, revision, id: draft.id, signature: JSON.stringify(draft) } };
    store.setWorking("scope", next, working);
    store.edit("scope", revision, draft.id, "Changed separately");
    expect(store.move("scope", working, "Moved", "new")).toBe(false);
    expect(Object.values(usePullRequestReviewStore.getState().groups).flatMap((group) => group.comments).map((entry) => entry.body)).toEqual(["Changed separately"]);
    expect(Object.values(usePullRequestReviewStore.getState().groups).find((group) => group.revision.headSha === "next")?.working?.body).toBe("Moved");
    store.edit("scope", revision, draft.id, "Before");
    expect(store.move("scope", working, "Moved", "new")).toBe(true);
    expect(Object.values(usePullRequestReviewStore.getState().groups).flatMap((group) => group.comments).map((entry) => [entry.id, entry.path, entry.sourceRevision.headSha])).toEqual([["new", "src/b.ts", "next"]]);
  });
  it("does not reanchor an unchanged in-progress edit of an already submitted comment", () => {
    const store = usePullRequestReviewStore.getState(), next = { baseSha: "base", headSha: "next" };
    store.add("scope", draft);
    store.setWorking("scope", revision, { path: draft.path, position: draft.position, sourceRevision: revision, editingId: draft.id, body: draft.body });
    store.settle("scope", revision, [draft], "");
    const source = Object.values(usePullRequestReviewStore.getState().groups).find((group) => group.revision.headSha === "head")?.working;
    if (!source) throw new Error("missing unfinished edit");
    const target = { path: "src/b.ts", position: { kind: "added" as const, newLine: 4 }, sourceRevision: next, body: source.body, moveSource: { kind: "working" as const, revision, signature: JSON.stringify(source) } };
    store.setWorking("scope", next, target);
    expect(store.move("scope", target, source.body, "duplicate")).toBe(false);
    expect(Object.values(usePullRequestReviewStore.getState().groups).flatMap((group) => group.comments)).toEqual([]);
    expect(store.move("scope", target, "Actually changed", "new")).toBe(true);
  });
});
