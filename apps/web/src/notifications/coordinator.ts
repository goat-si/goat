// P5-N: thread notifications for GOAT 2 (PRD part6/health.md 알림; structure/71 §6 and owner O-5). A port of v1's
// startThreadNotifications (apps/web/src/components/ThreadNotificationCoordinator.tsx @ 916b5ccc1b2) and its bot alert
// presenter (components/goatBot/GoatBotAttentionNotifier.tsx:23-58) over GOAT 2's host cards, driving v1's own gate
// (ThreadNotificationCoordinator.logic.ts, lifted verbatim, through @v1/surfaces) and v1's background announcer fold
// (backgroundThreadAnnouncement.ts, BackgroundThreadAnnouncer.tsx:33-83).
// GOAT 2 differences (recorded in docs/PROVENANCE.md):
// - Stopped runs: v1 read run.status and completionNotification (:582-584); GOAT 2 reads the card's latestRunOutcome
//   (cards.ts cardRunQuiet).
// - Thread notifications default to what needs the person; finished, failed and usage-limit alerts only with
//   "Needs you and results" (v1 notified every kind, logic.ts:177-183).
// - The thread on screen never alerts, sound included, while the window has focus (v1 played the sound anyway, :410-415).
// - One host, so one environment: no remote parents, owning-bot lookups or decision-feed approvals (:276-345, :589-680).
// - Bots' threads alert from card changes with v1's bot rules (needs_you / needs_you_and_results / off); the host
//   attention feed (structure/71 I-2) is not served yet.
import type { BotProfile, ThreadCard } from "../host/wire.ts";
import type {
  V1BackgroundThreadMemory,
  V1BackgroundThreadSnapshot,
  V1NotificationGate,
  V1NotificationMode,
  v1Notifications,
} from "@v1/surfaces";
import {
  allowsBotAlert,
  allowsThreadAlert,
  botAttentionKind,
  botAttentionTitle,
  cardRunQuiet,
  cardSnoozed,
  cardSnoozedForNotification,
  notificationRoute,
  observeCard,
  threadNotificationTitle,
  type BotAlerts,
  type CardAskMemory,
  type CardAttentionStatus,
  type CardObservation,
  type NotificationRoute,
  type ThreadAlerts,
} from "./cards.ts";

export type NotificationKit = Pick<
  typeof v1Notifications,
  "mode" | "hasDesktopNotifications" | "hasNotificationSound" | "playSound" | "tag" | "createGate" | "nextBackgroundAnnouncement"
>;

/** What the coordinator reads from the host client (HostClient structurally). */
export interface NotificationSource {
  getSnapshot(): {
    readonly connection: string;
    readonly fromCache: boolean;
    readonly state: { readonly cards: Readonly<Record<string, ThreadCard>>; readonly bots: Readonly<Record<string, BotProfile>>; readonly cardsCaughtUp: boolean };
  };
  subscribe(listener: () => void): () => void;
}

export interface NotificationHandle {
  close(): void;
}

/** The page the coordinator runs in (the DOM in the app, fakes in tests). */
export interface NotificationEnv {
  now(): number;
  /** The window is visible and has focus (v1 document.visibilityState === "visible" && document.hasFocus()). */
  focused(): boolean;
  /** Windows drops toast clicks after a toast moves into Notification Center (v1 :488-489). */
  windows(): boolean;
  permission(): "granted" | "denied" | "default" | "unsupported";
  /** Shows a system notification, or null when the platform refuses it. */
  show(title: string, options: { readonly body?: string; readonly tag: string; readonly silent?: boolean; readonly requireInteraction?: boolean }, onClick: () => void): NotificationHandle | null;
  /** Brings the app window forward (window.focus + the desktop shell's revealWindow). */
  reveal(): void;
  /** Called when the window gains focus; returns the unsubscribe. */
  onFocus(listener: () => void): () => void;
}

export interface NotificationDeps {
  readonly kit: NotificationKit;
  readonly source: NotificationSource;
  readonly env: NotificationEnv;
  readonly threadAlerts: () => ThreadAlerts;
  readonly botAlerts: () => BotAlerts;
  /** Threads on screen now: the thread in thread mode, a bot's chat, the worker in the right panel. */
  readonly openThreadIds: () => ReadonlyArray<string>;
  /** Opens a thread where its asks are answered (structure/71: the inbox's rule). */
  readonly open: (threadId: string) => void;
  /** Speaks a background thread's status change (polite live region). */
  readonly announce: (text: string) => void;
}

interface State extends CardObservation {
  readonly card: ThreadCard;
  readonly route: NotificationRoute;
  readonly status: CardAttentionStatus | null;
}

const RUN_STATUS: Record<string, V1BackgroundThreadSnapshot["runStatus"]> = { queued: "queued", running: "running", needs_you: "running", failed: "failed" };

/** How the last finished run ended, for the announcer (v1 runOutcomeText: "Done", "Failed", "Stopped"). A stopped or
 * interrupted run says "Stopped", never "Done" (v1 announced interrupted and cancelled runs as stopped); an unknown
 * outcome (settled after a restart, or a newer value) says nothing; an absent outcome on an older card keeps "Done". */
function finishedRunStatus(card: ThreadCard): V1BackgroundThreadSnapshot["runStatus"] {
  if (!card.latestRunCompletedAt) return null;
  const outcome = card.latestRunOutcome;
  if (outcome == null || outcome === "completed") return "completed";
  if (outcome === "failed") return "failed";
  if (outcome === "interrupted" || outcome === "stopped_by_person") return "interrupted";
  return null;
}

export function startThreadNotifications(deps: NotificationDeps): () => void {
  const { kit, source, env } = deps;
  // v1 trackNotification (:124-133): one system notification per tag; all close when the window gains focus.
  const pending = new Map<string, NotificationHandle>();
  const track = (tag: string, handle: NotificationHandle) => {
    pending.get(tag)?.close();
    pending.set(tag, handle);
  };
  const clearPending = () => {
    for (const handle of pending.values()) handle.close();
    pending.clear();
  };

  let previous = new Map<string, State>();
  const asks = new Map<string, CardAskMemory>();
  let announcements: V1BackgroundThreadMemory = new Map();
  let lastCards: object | null = null;
  let paused = true;
  let stopped = false;

  const viewing = (threadId: string) => env.focused() && deps.openThreadIds().includes(threadId);

  const show = (title: string, options: Parameters<NotificationEnv["show"]>[1], threadId: string, tracked: boolean) => {
    const handle = env.show(title, options, () => {
      handle?.close();
      pending.delete(options.tag);
      env.reveal();
      deps.open(threadId);
    });
    if (handle && tracked) track(options.tag, handle);
  };

  // v1 present (:396-504), GOAT 2 rules above.
  const presentThread = (state: State, kind: "input" | "completion") => {
    const { card, status } = state;
    if (!allowsThreadAlert(deps.threadAlerts(), kind, status) || viewing(card.id)) return;
    const mode: V1NotificationMode = kit.mode();
    if (kit.hasNotificationSound(mode)) {
      void kit.playSound(kind, () => !stopped && kit.hasNotificationSound(kit.mode()));
    }
    if (!kit.hasDesktopNotifications(mode) || env.focused() || env.permission() !== "granted") return;
    // A usage limit shown as the newest request is not the ask this alert is about: its text is left out.
    const summary = (status === "approval" || status === "input") && card.needsYou?.kind !== "usage_limit" ? card.needsYou?.summary : undefined;
    show(
      threadNotificationTitle(kind, status),
      {
        body: summary ? summary + " · " + card.title : card.title,
        tag: kit.tag(card.id),
        silent: true,
        requireInteraction: kind === "completion" && env.windows(),
      },
      card.id,
      true,
    );
  };

  // v1 createGoatBotAttentionPresenter (GoatBotAttentionNotifier.tsx:23-58): no sound setting, shown unless the person is
  // on that thread, only with permission; one tag per event.
  const presentBot = (state: State, kind: "input" | "completion") => {
    const { card, status, route } = state;
    if (route.kind !== "bot") return;
    const event = botAttentionKind(route, card, kind, status);
    if (event === null || !allowsBotAlert(deps.botAlerts(), event) || viewing(card.id)) return;
    if (env.permission() !== "granted") return;
    const identity = kind === "completion" ? String(state.completedAt) : (state.attention ?? "");
    show(botAttentionTitle(route.botName, event), { tag: "goat2:" + card.id + ":" + event + ":" + identity }, card.id, false);
  };

  const gate: V1NotificationGate<string> = kit.createGate<string>((threadId, kind) => {
    if (stopped) return;
    const state = previous.get(threadId);
    if (!state) return;
    if (state.route.kind === "bot") presentBot(state, kind);
    else presentThread(state, kind);
  });

  // v1 observeThreads (:506-587) over cards; the host's cards are live only after cards_caught_up (v1: a live shell).
  const observe = () => {
    if (stopped) return;
    const snapshot = source.getSnapshot();
    const { cards, bots } = snapshot.state;
    if (snapshot.connection !== "open" || !snapshot.state.cardsCaughtUp || snapshot.fromCache) {
      if (!paused) gate.pause();
      paused = true;
      return;
    }
    if (cards === lastCards && !paused) return;
    // After an outage every card is looked at again against what was last seen (v1 entry.reconnecting).
    const reconnecting = paused;
    paused = false;
    lastCards = cards;
    const next = new Map<string, State>();
    const changed: Array<[State | undefined, State]> = [];
    for (const card of Object.values(cards)) {
      const route = notificationRoute(card, cards, bots);
      if (route === null) continue;
      const prior = previous.get(card.id);
      if (!reconnecting && prior?.card === card && prior.route.kind === route.kind) {
        next.set(card.id, prior);
        continue;
      }
      const seen = observeCard(card, asks.get(card.id));
      asks.set(card.id, seen.memory);
      const state: State = { ...seen.observation, card, route, status: seen.status };
      next.set(card.id, state);
      changed.push([prior, state]);
    }
    previous = next;
    for (const id of asks.keys()) if (!next.has(id)) asks.delete(id);
    gate.retain(new Set(next.keys()));
    const now = env.now();
    for (const [prior, state] of changed) {
      gate.observe(state.card.id, prior, state, {
        archived: state.card.archivedAt !== null,
        quiet: cardRunQuiet(state.card),
        snoozed: cardSnoozedForNotification(state.card, state.completedAt, now),
      });
    }
    announce(now);
  };

  // v1 startBackgroundThreadAnnouncements (BackgroundThreadAnnouncer.tsx:40-63): open threads and snoozed threads stay
  // quiet (the open threads are passed as snoozed: the v1 fold takes one open thread, GOAT 2 can show two).
  const announce = (now: number) => {
    const open = new Set(deps.openThreadIds());
    const snapshots: V1BackgroundThreadSnapshot[] = [];
    for (const state of previous.values()) {
      const { card, status } = state;
      if (card.archivedAt !== null) continue;
      const request = status === "approval" ? "approval" : status === "input" ? "input" : null;
      snapshots.push({
        key: card.id,
        title: card.title,
        request,
        requestId: request === null ? null : (state.requestId ?? null),
        runId: card.latestRunCompletedAt ?? null,
        runStatus: RUN_STATUS[card.status] ?? finishedRunStatus(card),
        activeRunId: null,
        snoozed: open.has(card.id) || cardSnoozed(card, now),
      });
    }
    const result = kit.nextBackgroundAnnouncement(announcements, snapshots, null);
    announcements = result.memory;
    if (result.announcement !== null) deps.announce(result.announcement);
  };

  const unsubscribe = source.subscribe(observe);
  const stopFocus = env.onFocus(clearPending);
  observe();
  return () => {
    stopped = true;
    unsubscribe();
    stopFocus();
    gate.clear();
    clearPending();
  };
}
