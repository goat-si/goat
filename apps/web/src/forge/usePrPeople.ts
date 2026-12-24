import { useSyncExternalStore } from "react";
import type { PullRequestLabelCandidateList, PullRequestReviewerCandidate } from "@goat2/contracts-rs";
import { webT } from "../i18n/index.ts";
import "../i18n/groups/prDetail.ts";
import { newId } from "../host/client.ts";
import { raise } from "../lib/raise.ts";
import type { ForgePort } from "./forgePort.ts";
import type { PrActionScope } from "./forgePrActionsPort.ts";
import type { usePrDiscussion } from "./usePrDiscussion.ts";
import { peopleStore, type LabelAttempt } from "./prPeopleStore.ts";
import { localizeForgeError } from "./localizeForgeError.ts";

const failureDetails = (error: unknown) => typeof error === "object" && error !== null ? error as { code?: string; reason?: string } : {};
const failureText = (error: unknown) => error instanceof Error ? localizeForgeError(error.message) : webT("pullRequestPanel.operationFailed");
function retainOverlayCandidates(incoming: PullRequestLabelCandidateList, previous: PullRequestLabelCandidateList | null, overlays: Readonly<Record<string, boolean>>): PullRequestLabelCandidateList {
  const names = new Set(incoming.candidates.map((entry) => entry.name));
  const retained = previous?.candidates.filter((entry) => overlays[entry.name] !== undefined && !names.has(entry.name)) ?? [];
  return retained.length ? { ...incoming, candidates: [...incoming.candidates, ...retained] } : incoming;
}

type PeopleStore = ReturnType<typeof peopleStore>;
type PeopleState = ReturnType<PeopleStore["get"]>;

// Outside the hook: React Compiler does not compile try/finally.
async function drainLabelQueue(
  { port, scope, scopeKey, store, update, refreshPermissions, readLabels, refreshLabelsAfterWrite }: {
    readonly port: ForgePort; readonly scope: PrActionScope; readonly scopeKey: string; readonly store: PeopleStore;
    readonly update: (change: (current: PeopleState) => PeopleState) => void;
    readonly refreshPermissions: () => ReturnType<NonNullable<ForgePort["getPrCapabilities"]>>;
    readonly readLabels: () => Promise<PullRequestLabelCandidateList>;
    readonly refreshLabelsAfterWrite: () => Promise<void>;
  },
) {
  if (store.get(scopeKey).running || store.get(scopeKey).uncertain) return;
  update((state) => ({ ...state, running: true }));
  try {
    while (store.get(scopeKey).queue.length) {
      const attempt = store.get(scopeKey).queue[0];
      if (!attempt) break;
      let sent = false;
      try {
        const current = await refreshPermissions();
        if (!port.supportsPrMethod?.("pull_request_set_labels") || !port.setPrLabels || current.capabilities.labels !== true || current.viewerPermissions.labels !== true) throw new Error(webT("pullRequestPanel.changingLabelsUnavailableForPr"));
        await port.setPrLabels({ ...scope, input: { labels: [attempt.name], applied: attempt.applied } }, attempt.id);
        sent = true;
        update((state) => ({ ...state, queue: state.queue.filter((entry) => entry.id !== attempt.id) }));
        await refreshLabelsAfterWrite();
      } catch (error: unknown) {
        const detail = failureDetails(error), unknown = detail.code === "unknown_outcome" || detail.reason === "unknown_outcome";
        if (unknown) {
          update((state) => ({ ...state, queue: [], overlays: { [attempt.name]: attempt.applied }, uncertain: true, message: `${webT("pullRequestPanel.labelUncertain")}${state.queue.some((entry) => entry.id !== attempt.id) ? ` ${webT("pullRequestPanel.laterQueuedNotSent")}` : ""}` }));
          try { const current = await refreshPermissions(); if (current.capabilities.labels !== true || current.viewerPermissions.labels !== true || !port.supportsPrMethod?.("pull_request_label_candidates")) throw new Error(webT("pullRequestPanel.labelCandidatesUnavailableForPr")); const labels = await readLabels(); store.nextRead(scopeKey, "labelRead"); update((state) => ({ ...state, labels: retainOverlayCandidates(labels, state.labels, state.overlays), labelError: null })); } catch (refreshError: unknown) { update((state) => ({ ...state, labelError: webT("pullRequestPanel.refreshLabelsFailed", { error: failureText(refreshError) }) })); }
        } else if (sent) {
          update((state) => ({ ...state, labelError: webT("pullRequestPanel.labelChangedRefreshFailed", { error: failureText(error) }), message: state.queue.length ? webT("pullRequestPanel.laterQueuedLabelsNotSent") : null }));
        } else {
          update((state) => ({ ...state, queue: [], overlays: {}, labelUnavailable: state.labelUnavailable || detail.reason === "owner_unavailable", message: `${failureText(error)}${detail.reason && detail.reason !== "owner_unavailable" ? ` (${detail.reason})` : ""}${state.queue.some((entry) => entry.id !== attempt.id) ? ` ${webT("pullRequestPanel.laterQueuedLabelsNotSent")}` : ""}` }));
          if (detail.reason !== "owner_unavailable") try { const current = await refreshPermissions(); if (current.capabilities.labels !== true || current.viewerPermissions.labels !== true || !port.supportsPrMethod?.("pull_request_label_candidates")) throw new Error(webT("pullRequestPanel.labelCandidatesUnavailableForPr")); const labels = await readLabels(); store.nextRead(scopeKey, "labelRead"); update((state) => ({ ...state, labels })); } catch (refreshError: unknown) { update((state) => ({ ...state, labelError: webT("pullRequestPanel.refreshLabelsFailed", { error: failureText(refreshError) }) })); }
        }
        break;
      }
    }
  } finally { update((state) => ({ ...state, running: false })); }
}

export function usePrPeople(port: ForgePort, scope: PrActionScope, scopeKey: string, discussion: ReturnType<typeof usePrDiscussion>) {
  const store = peopleStore(port);
  const snapshot = useSyncExternalStore((listener) => store.subscribe(scopeKey, listener), () => store.get(scopeKey), () => store.get(scopeKey));
  const update = (change: (current: typeof snapshot) => typeof snapshot) => store.update(scopeKey, change);
  const loadReviewers = async (query?: string) => {
    if (!port.getPrReviewerCandidates) return;
    const kind = query ? "searchRead" : "reviewerRead", token = store.nextRead(scopeKey, kind);
    update((state) => query ? { ...state, searchQuery: query, search: null, searchLoading: true, searchError: null } : { ...state, reviewerLoading: true, reviewerError: null });
    try {
      const result = await port.getPrReviewerCandidates({ ...scope, input: query ? { query } : {} });
      if (!store.isCurrentRead(scopeKey, kind, token)) return;
      update((state) => query ? { ...state, searchQuery: query, search: result, searchLoading: false } : { ...state, reviewers: result, reviewerLoading: false });
    } catch (error: unknown) {
      if (!store.isCurrentRead(scopeKey, kind, token)) return;
      const unavailable = failureDetails(error).reason === "owner_unavailable";
      update((state) => query ? { ...state, searchLoading: false, searchError: failureText(error), reviewerUnavailable: state.reviewerUnavailable || unavailable } : { ...state, reviewerLoading: false, reviewerError: failureText(error), reviewerUnavailable: state.reviewerUnavailable || unavailable });
    }
  };
  const readLabels = async () => {
    if (!port.getPrLabelCandidates) throw new Error(webT("pullRequestPanel.labelCandidatesUnavailable"));
    return port.getPrLabelCandidates({ ...scope, input: {} });
  };
  const loadLabels = async () => {
    const token = store.nextRead(scopeKey, "labelRead");
    update((state) => ({ ...state, labelLoading: true, labelError: null }));
    try { const labels = await readLabels(); if (store.isCurrentRead(scopeKey, "labelRead", token)) update((state) => ({ ...state, labels: retainOverlayCandidates(labels, state.labels, state.overlays), labelLoading: false })); }
    catch (error: unknown) { if (store.isCurrentRead(scopeKey, "labelRead", token)) update((state) => ({ ...state, labelLoading: false, labelError: failureText(error), labelUnavailable: state.labelUnavailable || failureDetails(error).reason === "owner_unavailable" })); }
  };
  const refreshPermissions = async () => {
    if (!port.getPrCapabilities) throw new Error(webT("pullRequestPanel.permissionsUnavailableShort"));
    return port.getPrCapabilities(scope);
  };
  const refreshLabelsAfterWrite = async () => {
    const current = await refreshPermissions();
    if (current.capabilities.labels !== true || current.viewerPermissions.labels !== true || !port.supportsPrMethod?.("pull_request_label_candidates")) throw new Error(webT("pullRequestPanel.labelCandidatesUnavailableForPr"));
    const labels = await readLabels();
    // Any outstanding read began before the write and must not replace this answer.
    store.nextRead(scopeKey, "labelRead");
    update((state) => {
      const names = new Set(labels.candidates.map((entry) => entry.name));
      const overlays: Record<string, boolean> = state.uncertain ? { ...state.overlays } : Object.fromEntries(state.queue.map((attempt) => [attempt.name, attempt.applied]));
      if (labels.truncated) for (const [name, applied] of Object.entries(state.overlays)) if (!names.has(name)) overlays[name] = applied;
      const unlisted = !state.uncertain && Object.keys(overlays).some((name) => !names.has(name) && !state.queue.some((attempt) => attempt.name === name));
      return { ...state, labels: retainOverlayCandidates(labels, state.labels, overlays), labelLoading: false, labelError: null, overlays, message: state.uncertain ? state.message : unlisted ? webT("pullRequestPanel.labelTruncatedCheckPr") : state.queue.length ? state.message : null };
    });
  };
  const drain = () => drainLabelQueue({ port, scope, scopeKey, store, update, refreshPermissions, readLabels, refreshLabelsAfterWrite });
  const toggleLabel = (name: string, applied: boolean) => {
    const current = store.get(scopeKey);
    if (current.uncertain || current.labelUnavailable || current.labelError) return;
    const attempt: LabelAttempt = { name, applied, id: newId() };
    update((state) => ({ ...state, queue: [...state.queue, attempt], overlays: { ...state.overlays, [name]: applied }, message: null }));
    void drain();
  };
  const requestReviewer = async (candidate: Pick<PullRequestReviewerCandidate, "id" | "kind" | "isRequested">) => {
    const ok = await discussion.reviewers({ reviewers: [{ id: candidate.id, kind: candidate.kind }], requested: !candidate.isRequested });
    if (ok) { try { const current = await refreshPermissions(); if (!current.capabilities.reviewers.request || !current.capabilities.reviewers.listCandidates || !current.viewerPermissions.requestReviewers || !port.supportsPrMethod?.("pull_request_reviewer_candidates")) raise(new Error(webT("prDetail.reviewerCandidatesUnavailable"))); await loadReviewers(); if (snapshot.searchQuery && current.capabilities.reviewers.searchCandidates) await loadReviewers(snapshot.searchQuery); } catch (error: unknown) { update((state) => ({ ...state, reviewerError: failureText(error) })); } }
  };
  const retryLabels = async () => {
    try { await refreshLabelsAfterWrite(); if (!store.get(scopeKey).uncertain) await drain(); }
    catch (error: unknown) { update((state) => ({ ...state, labelError: webT("pullRequestPanel.refreshLabelsFailed", { error: failureText(error) }) })); }
  };
  const acknowledgeLabels = async () => {
    if (!store.get(scopeKey).uncertain || store.get(scopeKey).running) return;
    try {
      const current = await refreshPermissions();
      if (current.capabilities.labels !== true || current.viewerPermissions.labels !== true || !port.supportsPrMethod?.("pull_request_label_candidates")) raise(new Error(webT("pullRequestPanel.labelCandidatesUnavailableForPr")));
      const labels = await readLabels(); store.nextRead(scopeKey, "labelRead");
      update((state) => ({ ...state, labels, overlays: {}, uncertain: false, message: null, labelError: null }));
    } catch (error: unknown) { update((state) => ({ ...state, labelError: webT("pullRequestPanel.refreshLabelsFailed", { error: failureText(error) }) })); }
  };
  return { ...snapshot, loadReviewers, loadLabels, retryLabels, acknowledgeLabels, toggleLabel, requestReviewer };
}
