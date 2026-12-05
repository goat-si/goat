// Adapted from GOAT 1 pullRequestReviewStore.ts @ 916b5ccc1b2: scope includes machine, thread and revision.
import { create } from "zustand";
import { createJSONStorage, persist } from "zustand/middleware";
import type { PullRequestDiffRevision, PullRequestReviewCommentDraft } from "@goat2/contracts-rs";
import { resolveStorage } from "../../lib/storage";

export type PendingReviewComment = PullRequestReviewCommentDraft & { readonly id: string; readonly sourceRevision: PullRequestDiffRevision };
export type WorkingReviewDraft = PullRequestReviewCommentDraft & { readonly sourceRevision: PullRequestDiffRevision; readonly editingId?: string };
type ReviewGroup = { readonly scope: string; readonly revision: PullRequestDiffRevision; readonly comments: ReadonlyArray<PendingReviewComment>; readonly summary: string; readonly working?: WorkingReviewDraft };
type State = {
  readonly groups: Readonly<Record<string, ReviewGroup>>;
  add: (scope: string, comment: PendingReviewComment) => void;
  edit: (scope: string, revision: PullRequestDiffRevision, id: string, body: string) => void;
  remove: (scope: string, revision: PullRequestDiffRevision, id: string) => void;
  setSummary: (scope: string, revision: PullRequestDiffRevision, body: string) => void;
  setWorking: (scope: string, revision: PullRequestDiffRevision, draft: WorkingReviewDraft | null) => void;
  settle: (scope: string, revision: PullRequestDiffRevision, submitted: ReadonlyArray<PendingReviewComment>, body: string) => void;
};
const keyFor = (scope: string, revision: PullRequestDiffRevision) => JSON.stringify([scope, revision.baseSha, revision.headSha]);
const empty = (scope: string, revision: PullRequestDiffRevision): ReviewGroup => ({ scope, revision, comments: [], summary: "" });
function withGroup(groups: State["groups"], key: string, group: ReviewGroup): State["groups"] {
  const next = { ...groups };
  if (!group.comments.length && !group.summary && !group.working) delete next[key]; else next[key] = group;
  return next;
}
export const sameReviewRevision = (a: PullRequestDiffRevision, b: PullRequestDiffRevision) => a.baseSha === b.baseSha && a.headSha === b.headSha;
const record = (value: unknown): value is Record<string, unknown> => typeof value === "object" && value !== null && !Array.isArray(value);
const line = (value: unknown) => typeof value === "number" && Number.isSafeInteger(value) && value > 0;
function position(value: unknown): boolean {
  if (!record(value)) return false;
  if (value.kind === "added") return line(value.newLine);
  if (value.kind === "deleted") return line(value.oldLine);
  return value.kind === "context" && line(value.oldLine) && line(value.newLine) && (value.side === "left" || value.side === "right");
}
function restoreGroups(value: unknown): Record<string, ReviewGroup> {
  const groups: Record<string, ReviewGroup> = {};
  if (!record(value) || !record(value.groups)) return groups;
  for (const candidate of Object.values(value.groups)) {
    if (!record(candidate) || typeof candidate.scope !== "string" || !record(candidate.revision) || typeof candidate.revision.baseSha !== "string" || typeof candidate.revision.headSha !== "string" || !candidate.revision.baseSha || !candidate.revision.headSha || !Array.isArray(candidate.comments) || typeof candidate.summary !== "string") continue;
    const revision = { baseSha: candidate.revision.baseSha, headSha: candidate.revision.headSha };
    const comments = candidate.comments.filter((comment): comment is PendingReviewComment => record(comment) && typeof comment.id === "string" && typeof comment.path === "string" && !!comment.path && typeof comment.body === "string" && (comment.oldPath === undefined || typeof comment.oldPath === "string") && position(comment.position) && (comment.startPosition === undefined || position(comment.startPosition)) && record(comment.sourceRevision) && comment.sourceRevision.baseSha === revision.baseSha && comment.sourceRevision.headSha === revision.headSha);
    const rawWorking = candidate.working;
    const working = record(rawWorking) && typeof rawWorking.path === "string" && !!rawWorking.path && typeof rawWorking.body === "string" && (rawWorking.oldPath === undefined || typeof rawWorking.oldPath === "string") && (rawWorking.editingId === undefined || typeof rawWorking.editingId === "string") && position(rawWorking.position) && (rawWorking.startPosition === undefined || position(rawWorking.startPosition)) && record(rawWorking.sourceRevision) && rawWorking.sourceRevision.baseSha === revision.baseSha && rawWorking.sourceRevision.headSha === revision.headSha ? rawWorking as WorkingReviewDraft : undefined;
    groups[keyFor(candidate.scope, revision)] = { scope: candidate.scope, revision, comments, summary: candidate.summary, ...(working ? { working } : {}) };
  }
  return groups;
}
export const usePullRequestReviewStore = create<State>()(persist((set) => ({
  groups: {},
  add: (scope, comment) => set((state) => { const key = keyFor(scope, comment.sourceRevision), group = state.groups[key] ?? empty(scope, comment.sourceRevision); return { groups: { ...state.groups, [key]: { ...group, comments: [...group.comments, comment] } } }; }),
  edit: (scope, revision, id, body) => set((state) => { const key = keyFor(scope, revision), group = state.groups[key]; return group ? { groups: { ...state.groups, [key]: { ...group, comments: group.comments.map((entry) => entry.id === id ? { ...entry, body } : entry) } } } : state; }),
  remove: (scope, revision, id) => set((state) => { const key = keyFor(scope, revision), group = state.groups[key]; return group ? { groups: withGroup(state.groups, key, { ...group, comments: group.comments.filter((entry) => entry.id !== id) }) } : state; }),
  setSummary: (scope, revision, summary) => set((state) => { const key = keyFor(scope, revision), group = state.groups[key] ?? empty(scope, revision); return { groups: withGroup(state.groups, key, { ...group, summary }) }; }),
  setWorking: (scope, revision, working) => set((state) => { const key = keyFor(scope, revision), group = state.groups[key] ?? empty(scope, revision); const { working: _previous, ...rest } = group; return { groups: withGroup(state.groups, key, working ? { ...rest, working } : rest) }; }),
  settle: (scope, revision, submitted, body) => set((state) => {
    const key = keyFor(scope, revision), group = state.groups[key];
    if (!group) return state;
    const sent = new Map(submitted.map((entry) => [entry.id, JSON.stringify(entry)]));
    const comments = group.comments.filter((entry) => entry.id === group.working?.editingId || sent.get(entry.id) !== JSON.stringify(entry));
    const summary = group.summary === body ? "" : group.summary;
    return { groups: withGroup(state.groups, key, { ...group, comments, summary }) };
  }),
}), { name: "goat2:pull-request-review-drafts:v1", storage: createJSONStorage(() => resolveStorage(typeof localStorage === "undefined" ? undefined : localStorage)), partialize: ({ groups }) => ({ groups }), merge: (persisted, current) => ({ ...current, groups: restoreGroups(persisted) }) }));
