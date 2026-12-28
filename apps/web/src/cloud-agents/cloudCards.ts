// Cloud sessions in the Threads sidebar: each one becomes a card, so the list's own rows, Priority ranking, search and Projects view show it
// as a thread. Only the sidebar's projection sees these cards (threads/thread-mode/sidebarCards.tsx): no host command does.
import { cloudThread, cloudThreadStatus } from "@goat2/client";
import type { CloudAgentSessionState, MachineRef, ThreadCard } from "@goat2/contracts-rs";
import { threadKey } from "../host/threadIdentity.ts";
import { cloudProviderMeta } from "./cloudProviders.ts";
import { cloudFirstLook, type CloudMarks, type CloudMarksByKey } from "./cloudMarks.ts";
import type { CloudSessionRow } from "./cloudSessions.ts";
import { pullRequestOf } from "./cloudPullRequest.ts";

type Cards = Readonly<Record<string, ThreadCard>>;
export const CLOUD_SESSION_KIND = "cloud_session";
/** The row's provider entry. A cloud account is not one of this machine's engines, so it has an id of its own. */
export const cloudInstanceId = (providerId: string): string => "cloud-" + providerId;

export interface CloudCardText { readonly untitled: (provider: string) => string }

const asks = { waiting_input: "question", budget_paused: "question", unknown: "question" } as Readonly<Record<string, string>>;

/** A session that works or asks stays in the list. One with an unknown outcome may never answer, so a person can put it away. */
export const cloudRowStays = (session: CloudAgentSessionState): boolean => session.lifecycle !== "unknown" && !["idle", "failed"].includes(cloudThreadStatus(session.lifecycle));

export function cloudCard(session: CloudAgentSessionState, machine: MachineRef | null, marks: CloudMarks | undefined, text: CloudCardText, firstLook: string | null = null): ThreadCard {
  const row = cloudThread(session, machine?.nodeId ?? null, { ...marks, visitedAt: marks?.visitedAt ?? firstLook });
  const instance = cloudInstanceId(session.providerId);
  const live = cloudRowStays(session);
  const pullRequest = pullRequestOf(session);
  return {
    id: row.key, kind: CLOUD_SESSION_KIND, title: marks?.title || session.title || text.untitled(cloudProviderMeta(session.providerId).label),
    projectId: null, botId: null, parent: null, launchedBy: null, ...(machine ? { machine } : {}),
    engine: { providerInstanceId: instance, modelSelection: { instanceId: instance, model: session.model || "default" }, runtimeMode: "full-access", cwd: "" },
    engineRef: null, status: row.status, needsYou: row.status === "needs_you" ? { kind: asks[session.lifecycle] ?? "question", summary: "" } : null, latestAnswerExcerpt: "",
    children: { running: 0, waiting: 0, total: 0 }, followUpMode: "followup",
    archivedAt: live ? null : marks?.archivedAt ?? null,
    createdAt: session.createdAt, latestUserMessageAt: row.promptedAt, updatedAt: session.completedAt ?? row.promptedAt,
    ...(session.completedAt ? { latestRunCompletedAt: session.completedAt } : {}),
    unread: row.unread,
    ...(marks?.pinnedAt ? { pinnedAt: marks.pinnedAt, ...(marks.pinOrderKey ? { pinOrderKey: marks.pinOrderKey } : {}) } : {}),
    settledOverride: live ? null : marks?.settledOverride ?? null, settledAt: live ? null : marks?.settledAt ?? null,
    ...(marks?.snoozedUntil ? { snoozedUntil: marks.snoozedUntil, snoozedAt: marks.snoozedAt ?? null } : {}),
    epoch: "", appliedSeq: 0, cardSeq: 0,
    ...(session.repository ? { repositoryKey: session.repository } : {}),
    ...(session.branch ? { workspace: { mode: "local", branch: session.branch } } : {}),
    ...(pullRequest ? { pullRequestLinks: [pullRequest] } : {}),
  } as unknown as ThreadCard;
}

/** One per mounted list. A session that did not change keeps its card, and the same inputs give the same map. */
export function createCloudCards() {
  const kept = new Map<string, { readonly session: CloudAgentSessionState; readonly marks: CloudMarks | undefined; readonly text: CloudCardText; readonly card: ThreadCard }>();
  let last: { readonly cards: Cards; readonly rows: ReadonlyArray<CloudSessionRow>; readonly marks: CloudMarksByKey; readonly text: CloudCardText; readonly searching: boolean; readonly all: Cards } | null = null;
  return (cards: Cards, rows: ReadonlyArray<CloudSessionRow>, marks: CloudMarksByKey, text: CloudCardText, searching = false): Cards => {
    if (rows.length === 0) return cards;
    if (last?.cards === cards && last.rows === rows && last.marks === marks && last.text === text && last.searching === searching) return last.all;
    const all: Record<string, ThreadCard> = { ...cards };
    const seen = new Set<string>();
    for (const { session, machine } of rows) {
      const { key } = cloudThread(session, machine?.nodeId ?? null);
      seen.add(key);
      const known = kept.get(key);
      const drawn = known?.session === session && known.marks === marks[key] && known.text === text ? known.card : cloudCard(session, machine, marks[key], text, cloudFirstLook());
      const card = known && known.card !== drawn && JSON.stringify(known.card) === JSON.stringify(drawn) ? known.card : drawn;
      kept.set(key, { session, marks: marks[key], text, card });
      // Search finds a session that was put away, so there is a way back to it.
      if (card.archivedAt === null) all[threadKey(card.id, machine)] = card;
      else if (searching) all[threadKey(card.id, machine)] = { ...card, archivedAt: null };
    }
    for (const key of [...kept.keys()]) if (!seen.has(key)) kept.delete(key);
    // A look at a provider that brought nothing new for the rows leaves the list as it is.
    const before = last?.all;
    const unchanged = before !== undefined && Object.keys(before).length === Object.keys(all).length && Object.entries(all).every(([key, card]) => before[key] === card);
    last = { cards, rows, marks, text, searching, all: unchanged ? before : all };
    return last.all;
  };
}
