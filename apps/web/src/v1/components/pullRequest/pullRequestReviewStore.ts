// Adapted from GOAT 1 pullRequestReviewStore.ts @ 916b5ccc1b2: scope includes machine, thread and revision.
import { create } from "zustand";
import { createJSONStorage, persist } from "zustand/middleware";
import type { PullRequestDiffRevision, PullRequestReviewCommentDraft } from "@goat2/contracts-rs";
import { resolveStorage } from "../../lib/storage";

export type PendingReviewComment = PullRequestReviewCommentDraft & { readonly id: string; readonly sourceRevision: PullRequestDiffRevision };
export type ReviewMoveSource = { readonly kind: "comment" | "working"; readonly revision: PullRequestDiffRevision; readonly signature: string; readonly id?: string };
export type WorkingReviewDraft = PullRequestReviewCommentDraft & { readonly sourceRevision: PullRequestDiffRevision; readonly editingId?: string; readonly submittedBody?: string; readonly moveSource?: ReviewMoveSource };
type ReviewGroup = { readonly scope: string; readonly revision: PullRequestDiffRevision; readonly comments: ReadonlyArray<PendingReviewComment>; readonly summary: string; readonly working?: WorkingReviewDraft };
type State = {
  readonly groups: Readonly<Record<string, ReviewGroup>>;
  add: (scope: string, comment: PendingReviewComment) => void;
  edit: (scope: string, revision: PullRequestDiffRevision, id: string, body: string) => void;
  remove: (scope: string, revision: PullRequestDiffRevision, id: string) => void;
  setSummary: (scope: string, revision: PullRequestDiffRevision, body: string) => void;
  setWorking: (scope: string, revision: PullRequestDiffRevision, draft: WorkingReviewDraft | null) => void;
  settle: (scope: string, revision: PullRequestDiffRevision, submitted: ReadonlyArray<PendingReviewComment>, body: string) => void;
  move: (scope: string, target: WorkingReviewDraft, body: string, id: string) => boolean;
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
    const move = record(rawWorking) ? rawWorking.moveSource : undefined;
    const validMove = move === undefined || (record(move) && (move.kind === "comment" || move.kind === "working") && typeof move.signature === "string" && (move.id === undefined || typeof move.id === "string") && record(move.revision) && typeof move.revision.baseSha === "string" && typeof move.revision.headSha === "string");
    const working = record(rawWorking) && validMove && typeof rawWorking.path === "string" && !!rawWorking.path && typeof rawWorking.body === "string" && (rawWorking.oldPath === undefined || typeof rawWorking.oldPath === "string") && (rawWorking.editingId === undefined || typeof rawWorking.editingId === "string") && (rawWorking.submittedBody === undefined || typeof rawWorking.submittedBody === "string") && position(rawWorking.position) && (rawWorking.startPosition === undefined || position(rawWorking.startPosition)) && record(rawWorking.sourceRevision) && rawWorking.sourceRevision.baseSha === revision.baseSha && rawWorking.sourceRevision.headSha === revision.headSha ? rawWorking as WorkingReviewDraft : undefined;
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
    const editing = group.comments.find((entry) => entry.id === group.working?.editingId && sent.get(entry.id) === JSON.stringify(entry));
    const comments = group.comments.filter((entry) => sent.get(entry.id) !== JSON.stringify(entry));
    const working = editing && group.working ? { ...group.working, submittedBody: editing.body } : group.working;
    const summary = group.summary === body ? "" : group.summary;
    return { groups: withGroup(state.groups, key, { ...group, comments, summary, ...(working ? { working } : {}) }) };
  }),
  move: (scope, target, body, id) => {
    let moved = false;
    set((state) => {
      const source = target.moveSource;
      if (!source || sameReviewRevision(source.revision, target.sourceRevision)) return state;
      const sourceKey = keyFor(scope, source.revision), targetKey = keyFor(scope, target.sourceRevision);
      const oldGroup = state.groups[sourceKey], newGroup = state.groups[targetKey];
      if (!oldGroup || !newGroup || JSON.stringify(newGroup.working) !== JSON.stringify(target)) return state;
      const oldValue = source.kind === "comment" ? oldGroup.comments.find((entry) => entry.id === source.id) : oldGroup.working;
      if (!oldValue || JSON.stringify(oldValue) !== source.signature) return state;
      if (source.kind === "working" && oldGroup.working?.submittedBody !== undefined && oldGroup.working.submittedBody === body) return state;
      const { working: _oldWorking, ...oldRest } = oldGroup;
      const from = source.kind === "comment" ? { ...oldGroup, comments: oldGroup.comments.filter((entry) => entry.id !== source.id) } : oldRest;
      const { working: _targetWorking, ...targetRest } = newGroup;
      const comment: PendingReviewComment = { id, path: target.path, ...(target.oldPath ? { oldPath: target.oldPath } : {}), position: target.position, ...(target.startPosition ? { startPosition: target.startPosition } : {}), body, sourceRevision: target.sourceRevision };
      moved = true;
      return { groups: withGroup(withGroup(state.groups, sourceKey, from), targetKey, { ...targetRest, comments: [...targetRest.comments, comment] }) };
    });
    return moved;
  },
}), { name: "goat2:pull-request-review-drafts:v1", storage: createJSONStorage(() => resolveStorage(typeof localStorage === "undefined" ? undefined : localStorage)), partialize: ({ groups }) => ({ groups }), merge: (persisted, current) => ({ ...current, groups: restoreGroups(persisted) }) }));
