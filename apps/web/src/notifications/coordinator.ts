// P5-N: thread notifications for GOAT 2 (PRD part6/health.md 알림; docs/structure/71 §6 and owner O-5). A port of v1's
// startThreadNotifications (apps/web/src/components/ThreadNotificationCoordinator.tsx @ 916b5ccc1b2) and its bot alert
// presenter (components/goatBot/GoatBotAttentionNotifier.tsx:23-58) over GOAT 2's host cards, driving v1's own gate
// (ThreadNotificationCoordinator.logic.ts, lifted verbatim, through surfaces.ts) and v1's background announcer fold
// (backgroundThreadAnnouncement.ts, BackgroundThreadAnnouncer.tsx:33-83).
// GOAT 2 differences (recorded in docs/PROVENANCE.md):
// - Stopped runs: v1 read run.status and completionNotification (:582-584); GOAT 2 reads the card's latestRunOutcome
//   (cards.ts cardRunQuiet).
// - Thread notifications default to what needs the person; finished, failed and usage-limit alerts only with
//   "Needs you and results" (v1 notified every kind, logic.ts:177-183).
// - The thread on screen never alerts, sound included, while the window has focus (v1 played the sound anyway, :410-415).
// - One host, so one environment: no remote parents, owning-bot lookups or decision-feed approvals (:276-345, :589-680).
// - Bots' threads alert with v1's bot rules (needs_you / needs_you_and_results / off). While the host serves its
//   attention feed (subscribe_attention, docs/structure/71 I-2; HostClient.watchAttention), the alerts it covers come
//   from its events, as on Mobile: asks on a local bot's own thread and its direct workers, and those workers' finished
//   or failed runs (crates/goat2-host-core/src/bot/alerts.rs found/bot_for). Each event alerts once by its eventId; a
//   reconnect resumes after the newest sequence seen, and the history a cursorless subscription replays alerts only for
//   events that happened after the coordinator started. What the host feed does not cover keeps the card rules: relayed
//   bots on other machines, deeper workers, a bot's own failed run, and every bot alert on a host without the feed.
import { agentAlertScopeOf, DEFAULT_HOST_NOTIFICATION_SETTINGS, isMutedByQuietHours, ownedAlertLineage } from "@goat2/client";
import type { HostNotificationSettings } from "@goat2/contracts-rs";
import { webT } from "../i18n/index.ts";
import { cardsSettled } from "../host/store.ts";
import { goat2PerfHook } from "../host/perfHook.ts";
import type { BotProfile, ThreadCard } from "../host/wire.ts";
import type { CardChanges } from "../host/client.ts";
import type { AttentionBatch, AttentionWatcher } from "@goat2/client";
import type {
  V1BackgroundThreadMemory,
  V1BackgroundThreadSnapshot,
  V1NotificationGate,
  V1NotificationMode,
  v1Notifications,
} from "../surfaces.ts";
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
  resultsNotificationBody,
  resultsNotificationTitle,
  threadNotificationTitle,
  type BotAlerts,
  type BotAttentionKind,
  type CardAskMemory,
  type CardAttentionStatus,
  type CardObservation,
  type NotificationRoute,
  type ThreadAlerts,
} from "./cards.ts";
import { notificationPrefs, type NotificationSoundPresets } from "./prefs.ts";
import { alertBursts, botAlertSource, threadAlertSource, type AlertSource } from "./alertBurst.ts";
import { playPresetNotificationSound } from "./soundPresets.ts";

export type NotificationKit = Pick<
  typeof v1Notifications,
  "mode" | "hasDesktopNotifications" | "hasNotificationSound" | "playSound" | "tag" | "createGate" | "nextBackgroundAnnouncement"
> & {
  readonly subscribe?: typeof v1Notifications.subscribe;
};

/** What the coordinator reads from the host client (HostClient structurally). */
export interface NotificationSource {
  getSnapshot(): {
    readonly connection: string;
    readonly fromCache: boolean;
    readonly state: { readonly cards: Readonly<Record<string, ThreadCard>>; readonly bots: Readonly<Record<string, BotProfile>>; readonly cardsCaughtUp: boolean; readonly cardsSubId?: string | null; readonly cardsResets?: number; readonly machinesReplaying?: readonly string[] };
  };
  subscribe(listener: () => void): () => void;
  /** HostClient.watchCards: coalesced wakes with the cards changed since the last one, also while the window is hidden.
   * The app wires this (S19); a source without it (tests on the animation-frame wake) re-checks every card per wake. */
  watchCards?(listener: (changes: CardChanges) => void): () => void;
  /** HostClient.watchAttention: the host's bot attention events. A source without it alerts bots from cards only. */
  watchAttention?(watcher: AttentionWatcher): () => void;
  /** HostClient.watchNotificationDismissed (N-2): a request resolved or a thread was read on some surface. */
  watchNotificationDismissed?(cb: (frame: NotificationDismissal) => void): () => void;
}

/** What the coordinator reads from a host `notification_dismissed` frame (N-2). */
export interface NotificationDismissal {
  readonly threadId: string;
  readonly reason: "request_resolved" | "thread_read";
  readonly threadOpenAsks: number;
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
  show(
    title: string,
    options: {
      readonly body?: string;
      readonly tag: string;
      readonly silent?: boolean;
      readonly requireInteraction?: boolean;
      /** The thread the banner is about and whether it is a needs-you ask (N-2: dismissal across devices). */
      readonly threadId?: string;
      readonly ask?: boolean;
    },
    onClick: () => void,
  ): NotificationHandle | null;
  /** Closes the thread's notifications the desktop main process still holds (asks, or replies and completions). */
  dismiss?(threadId: string, kind: "ask" | "other"): void;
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
  /** Host-owned cross-surface notification settings (quiet hours, turn completion mode). */
  readonly hostNotifications?: () => HostNotificationSettings | undefined;
  /** Per-kind sound presets; defaults to the browser's notificationPrefs store. */
  readonly soundPresets?: () => NotificationSoundPresets;
  /** Threads on screen now: the thread in thread mode, a bot's chat, the worker in the right panel, split thread, or selected inbox item. */
  readonly openThreadIds: () => ReadonlyArray<string>;
  /** Whether the workspace is currently in Inbox mode (suppresses OS banners and completion sounds while focused). */
  readonly inboxFocused?: () => boolean;
  /** Opens a thread where its asks are answered (docs/structure/71: the inbox's rule). */
  readonly open: (threadId: string) => void;
  /** Speaks a background thread's status change (polite live region). */
  readonly announce: (text: string) => void;
}

interface State extends CardObservation {
  readonly key: string;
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

/** v1 BackgroundThreadSnapshot for a card (BackgroundThreadAnnouncer.tsx:45-58): open threads and snoozed threads stay
 * quiet (open threads are passed as snoozed: the v1 fold takes one open thread, GOAT 2 can show two). */
function announcerSnapshot(state: State, open: ReadonlySet<string>, now: number): V1BackgroundThreadSnapshot {
  const { card, status } = state;
  const request = status === "approval" ? "approval" : status === "input" ? "input" : null;
  return {
    key: state.key,
    title: card.title,
    request,
    requestId: request === null ? null : (state.requestId ?? null),
    runId: card.latestRunCompletedAt ?? null,
    runStatus: RUN_STATUS[card.status] ?? finishedRunStatus(card),
    activeRunId: null,
    snoozed: open.has(state.key) || cardSnoozed(card, now),
  };
}

/** Every card field the notification decision reads is the same (cards.ts observeCard, cardAttentionStatus,
 * cardNeedsYouCount, cardSnoozed*, cardRunQuiet, notificationRoute), so re-checking the card would observe exactly what
 * was seen: skipping it is safe whatever its cardSeq or log position (a cards reset renumbers cardSeqs; the frozen-clock
 * demo host can change a card without moving appliedSeq or updatedAt; review P1 on 5336407). Plain field compares, no
 * JSON. The title and summary are re-read from the new card object, which replaces the old one in the kept state. */
const sameForNotifications = (a: ThreadCard, b: ThreadCard) =>
  a.status === b.status &&
  a.needsYou?.kind === b.needsYou?.kind &&
  a.needsYou?.summary === b.needsYou?.summary &&
  (a.openAsks ?? 0) === (b.openAsks ?? 0) &&
  (a.openResends ?? 0) === (b.openResends ?? 0) &&
  a.needsYouAt === b.needsYouAt &&
  a.latestRunCompletedAt === b.latestRunCompletedAt &&
  a.latestRunOutcome === b.latestRunOutcome &&
  a.updatedAt === b.updatedAt &&
  a.archivedAt === b.archivedAt &&
  a.snoozedUntil === b.snoozedUntil &&
  a.snoozedAt === b.snoozedAt &&
  a.kind === b.kind &&
  a.botId === b.botId &&
  a.sideChatOf === b.sideChatOf &&
  a.parent?.threadId === b.parent?.threadId;

/** The most needs-you banners one thread keeps to close when its asks close (bot asks each get their own banner). */
const ASK_BANNERS_PER_THREAD = 8;

const sameRoute = (a: NotificationRoute, b: NotificationRoute) =>
  a.kind === "thread" ? b.kind === "thread" : b.kind === "bot" && a.botId === b.botId && a.botName === b.botName && a.own === b.own;

/** Attention event ids kept to drop a repeated event (a re-sent page, a resumed subscription overlapping the last). */
const SEEN_ATTENTION_EVENTS = 2048;
/** An attention event and the card change it stands for may arrive in either order: one this recent covers the card. */
const ATTENTION_MATCH_MS = 60_000;
/** Newest ask kinds the host writes no attention event for (alerts.rs found: a resend hold, a usage limit). */
const NO_ATTENTION_EVENT: ReadonlySet<string> = new Set(["resend", "usage_limit"]);
const ATTENTION_KINDS: ReadonlySet<string> = new Set<BotAttentionKind>(["question", "approval", "sign_in", "failed", "finished"]);
const isAttentionKind = (kind: string): kind is BotAttentionKind => ATTENTION_KINDS.has(kind);

/**
 * #5671: a card the coordinator sees for the first time is a thread it watched being born when this host made it after
 * the coordinator's first live look (one clock on the desktop; a remote host's clock behind ours only keeps the old
 * silence) and no completion on it predates it (a fork or handoff copies its source's). Remote machines' cards never
 * count: a machine coming online brings its history.
 */
function bornWhileWatching(card: ThreadCard, liveSince: number | null): boolean {
  if (liveSince === null || card.machine) return false;
  const created = card.createdAt ? Date.parse(card.createdAt) : Number.NaN;
  if (!Number.isFinite(created) || created < liveSince) return false;
  const completed = card.latestRunCompletedAt ? Date.parse(card.latestRunCompletedAt) : Number.NaN;
  return !Number.isFinite(completed) || completed >= created;
}

const alertSourceOf = ({ key, card, route }: State): AlertSource =>
  route.kind === "bot" ? botAlertSource(route.botId, route.botName, card.machine?.nodeId) : threadAlertSource(key, card.title);

export function startThreadNotifications(deps: NotificationDeps): () => void {
  const { kit, source, env } = deps;
  const startedAt = env.now();
  // v1 trackNotification (:124-133): one system notification per tag; all close when the window gains focus.
  const pending = new Map<string, NotificationHandle>();
  /** Before a banner takes its tag: the desktop closes banners by an id made from the tag, so closing the old one after
   * the new one is up would close the new one. */
  const closeReplaced = (tag: string) => {
    const replaced = pending.get(tag);
    if (!replaced) return;
    pending.delete(tag);
    replaced.close();
    dropAsk(replaced);
  };
  const clearPending = () => {
    for (const handle of pending.values()) {
      handle.close();
      dropAsk(handle);
    }
    pending.clear();
  };
  // The needs-you banners each thread has up (its thread banner and its bot ask banners). They close once the thread's
  // card says no ask is open: answered here, on another device or by the agent, the host's card reaches every device
  // (this machine's cards and the cards relayed from other machines), so the banner goes everywhere (PRD part6 done
  // condition 8). v1 left a banner until focus or a mode change. A card carries ask counts, not request ids, so a banner
  // stays while any ask of its thread is open. Only banners still up are kept: one closed by focus, a mode change, a
  // click or a newer banner with its tag is forgotten (light check P2 on b02bc3d7c), and a thread keeps at most
  // ASK_BANNERS_PER_THREAD (its newest).
  const askBanners = new Map<string, Set<NotificationHandle>>();
  const askOwner = new Map<NotificationHandle, { readonly threadId: string; readonly tag: string }>();
  const dropAsk = (handle: NotificationHandle) => {
    const owner = askOwner.get(handle);
    if (!owner) return;
    askOwner.delete(handle);
    const set = askBanners.get(owner.threadId);
    set?.delete(handle);
    if (set?.size === 0) askBanners.delete(owner.threadId);
  };
  const rememberAsk = (threadId: string, tag: string, handle: NotificationHandle | null) => {
    if (!handle) return;
    let set = askBanners.get(threadId);
    if (!set) askBanners.set(threadId, (set = new Set()));
    set.add(handle);
    askOwner.set(handle, { threadId, tag });
    if (set.size > ASK_BANNERS_PER_THREAD) {
      const oldest = set.values().next();
      if (!oldest.done) dropAsk(oldest.value);
    }
  };
  /** Closes the thread's request banners, all but `keep`. */
  const closeAsks = (threadId: string, keep?: NotificationHandle) => {
    const set = askBanners.get(threadId);
    if (!set) return;
    if (keep && set.has(keep)) askBanners.set(threadId, new Set([keep]));
    else askBanners.delete(threadId);
    for (const handle of set) {
      if (handle === keep) continue;
      const tag = askOwner.get(handle)?.tag;
      askOwner.delete(handle);
      handle.close();
      if (tag !== undefined && pending.get(tag) === handle) pending.delete(tag);
    }
  };
  const asking = (state: State) => state.status === "approval" || state.status === "input";

  let previous = new Map<string, State>();
  const asks = new Map<string, CardAskMemory>();
  // The background announcer's per-thread memory (v1 BackgroundThreadMemory entries), stepped per changed card.
  const announced = new Map<string, unknown>();
  let lastCards: object | null = null;
  let lastBots: object | null = null;
  let lastSubId: string | null = null;
  let lastResets: number | null = null;
  // When the first live look happened (#5671): threads this host creates after it are ones the coordinator saw being born.
  let liveSince: number | null = null;
  let botIndexFor: object | null = null;
  let botIndexCache: ReadonlyMap<string, BotProfile> = new Map();
  /** Bot profiles by their own thread, built once per bots map (review P2 on 99350ad). */
  const botIndex = (bots: Readonly<Record<string, BotProfile>>) => {
    if (bots !== botIndexFor) {
      botIndexFor = bots;
      botIndexCache = new Map(Object.values(bots).map((b) => [b.sessionThreadId, b]));
    }
    return botIndexCache;
  };
  let paused = true;
  let stopped = false;
  // The host serves subscribe_attention (assumed from the subscription until it is refused).
  let hostAttention = false;
  const seenEvents = new Set<string>();
  // Card alerts left to the host's feed, per thread, until its event arrives; shown by the card rules if the feed is
  // refused (also after the card arrived first, as on a reconnect) or reports a gap. heardAt: a thread's last event.
  const deferred = new Map<string, "input" | "completion">();
  const heardAt = new Map<string, number>();
  // A gap was reported and the pages after it are still arriving: held card alerts wait for the burst to end.
  let gapPending = false;

  const viewing = (threadId: string) => env.focused() && deps.openThreadIds().includes(threadId);
  const viewingInbox = () => env.focused() && (deps.inboxFocused?.() ?? false);

  // Each tracked banner's thread (N-2), so a read elsewhere closes its reply and completion banners.
  const tagThread = new Map<string, string>();
  const closeThreadBanners = (threadId: string) => {
    for (const [tag, handle] of [...pending]) {
      if (tagThread.get(tag) !== threadId || askOwner.has(handle)) continue;
      pending.delete(tag);
      tagThread.delete(tag);
      handle.close();
    }
  };
  const onDismissed = (frame: NotificationDismissal) => {
    if (frame.reason === "thread_read") {
      closeThreadBanners(frame.threadId);
      env.dismiss?.(frame.threadId, "other");
    } else if (frame.threadOpenAsks === 0) {
      closeAsks(frame.threadId);
      env.dismiss?.(frame.threadId, "ask");
    }
  };
  const show = (title: string, options: Parameters<NotificationEnv["show"]>[1], threadId: string, tracked: boolean) => {
    if (tracked) closeReplaced(options.tag);
    const handle = env.show(title, { ...options, threadId }, () => {
      handle?.close();
      pending.delete(options.tag);
      if (handle) dropAsk(handle);
      env.reveal();
      deps.open(threadId);
    });
    if (handle && tracked) {
      pending.set(options.tag, handle);
      tagThread.set(options.tag, threadId);
    }
    return handle;
  };

  const LONG_TURN_THRESHOLD_MS = 60_000;
  const runStartedAt = new Map<string, number>();
  const lastRunDurationMs = new Map<string, number>();
  const readHostNotifications = () => deps.hostNotifications?.() ?? DEFAULT_HOST_NOTIFICATION_SETTINGS;
  const scopeAllows = (id: string) => {
    if (agentAlertScopeOf(readHostNotifications()) === "all") return true;
    const { cards, bots } = source.getSnapshot().state;
    return ownedAlertLineage(id, cards, bots);
  };
  const quietMuted = (kind: "needs_you" | "bot_reply" | "turn_completed" | "turn_failed") =>
    isMutedByQuietHours(readHostNotifications(), kind, new Date(env.now()));
  const turnCompletionAllowed = (
    key: string,
    kind: "input" | "completion",
    status: CardAttentionStatus | null,
  ): boolean => {
    const mode = readHostNotifications().turnCompleteMode;
    if (kind === "completion") {
      if (mode === "off") return false;
      if (mode === "long_only" && status !== "failed") {
        return (lastRunDurationMs.get(key) ?? 0) >= LONG_TURN_THRESHOLD_MS;
      }
      return true;
    }
    if (status === "failed" && mode === "off") return false;
    return true;
  };
  // Whether a thread banner may show now: banners on, window not in front (or turnCompleteMode === "always" for completions), permission.
  const threadBannerOk = (kind: "input" | "completion" = "input") =>
    kit.hasDesktopNotifications(kit.mode()) &&
    (!env.focused() || (kind === "completion" && readHostNotifications().turnCompleteMode === "always" && !viewingInbox())) &&
    env.permission() === "granted";
  // Owner exception 1 (docs/design/os-side-effects.md): bot banners still show when thread notifications are off,
  // silent, unless the person is already viewing that thread or actively triaging Inbox.
  const botBannerOk = () => !viewingInbox() && env.permission() === "granted";

  const readSoundPresets = deps.soundPresets ?? (() => notificationPrefs.soundPresets());
  /** False when the person turned this sound off. */
  const playSound = (kind: "input" | "completion"): boolean => {
    const presets = readSoundPresets();
    const preset = kind === "completion" ? presets.completed : presets.needsInput;
    if (preset === "none") return false;
    const shouldPlay = () => {
      if (stopped || !kit.hasNotificationSound(kit.mode())) return false;
      const current = readSoundPresets();
      return (kind === "completion" ? current.completed : current.needsInput) !== "none";
    };
    void playPresetNotificationSound(preset, kind, shouldPlay, kit.playSound, {
      preferFallbackForDefault: true,
      deduplicate: true,
    });
    return true;
  };

  // A source the person muted (alertBurst.ts): results stay silent. A request that waits for the person keeps a silent
  // banner, one per waiting thread, and keeps its sound when no banner came up (window in front, Inbox open, banners off,
  // refused), so none is lost.
  const muted = (from: AlertSource) => alertBursts.isMuted(from.key, env.now());
  /** Counts what the person really got: a sound, a banner or both. */
  const delivered = (from: AlertSource, got: boolean) => {
    if (got && !muted(from)) alertBursts.record(from, env.now());
  };

  // v1 present (:396-504), GOAT 2 rules above.
  const presentThread = (state: State, kind: "input" | "completion") => {
    if (!scopeAllows(state.key)) return;
    const { status } = state;
    if (!allowsThreadAlert(deps.threadAlerts(), kind, status) || viewing(state.key)) return;
    if (!turnCompletionAllowed(state.key, kind, status)) return;
    const quietKind =
      kind === "input" && asking(state)
        ? "needs_you"
        : status === "failed"
          ? "turn_failed"
          : "turn_completed";
    if (quietMuted(quietKind)) return;
    const from = alertSourceOf(state);
    const quiet = muted(from);
    if (quiet && quietKind !== "needs_you") return;
    const mode: V1NotificationMode = kit.mode();
    const seen = threadBannerOk(kind) && threadBanner(state, kind) !== null;
    const heard = kit.hasNotificationSound(mode) && !(kind === "completion" && viewingInbox()) && !(quiet && seen) && playSound(kind);
    delivered(from, heard || seen);
  };
  const threadBanner = (state: State, kind: "input" | "completion"): NotificationHandle | null => {
    const { card, status } = state;
    const hidePreviews = readHostNotifications().hidePreviews === true;
    // A usage limit shown as the newest request is not the ask this alert is about: its text is left out.
    const summary = (status === "approval" || status === "input") && card.needsYou?.kind !== "usage_limit" ? card.needsYou?.summary : undefined;
    const body = hidePreviews ? webT("appError.hiddenPreview") : summary ? summary + " · " + card.title : card.title;
    const tag = kit.tag(state.key);
    const handle = show(
      threadNotificationTitle(kind, status),
      {
        body,
        tag,
        silent: true,
        requireInteraction: env.windows(),
        ask: kind === "input" && asking(state),
      },
      state.key,
      true,
    );
    if (kind === "input" && asking(state)) rememberAsk(state.key, tag, handle);
    return handle;
  };

  // v1 createGoatBotAttentionPresenter (GoatBotAttentionNotifier.tsx:23-58): silent OS banner under botAlerts,
  // hashed 16-hex tag so Windows never drops long tags, tracked for window-focus cleanup.
  const presentBot = (state: State, kind: "input" | "completion") => {
    if (!scopeAllows(state.key)) return;
    const { card, status, route } = state;
    if (route.kind !== "bot") return;
    const event = botAttentionKind(route, card, kind, status);
    if (event === null || !allowsBotAlert(deps.botAlerts(), event) || viewing(state.key)) return;
    const quietKind = kind === "input" && asking(state) ? "needs_you" : "bot_reply";
    if (quietMuted(quietKind)) return;
    const from = alertSourceOf(state);
    const quiet = muted(from);
    if (quiet && quietKind !== "needs_you") return;
    // v1 let the OS play its default sound on bot banners; GOAT plays its own sound under the person's sound mode instead,
    // and the banner stays silent (OS-SOUND, docs/design/os-side-effects.md).
    const banner = botBannerOk() ? botBanner(state, kind) : null;
    // Each request has its own tag, so a muted thread's earlier banner makes way once the new one is up: one per thread.
    if (quiet && banner) closeAsks(state.key, banner);
    const heard = kit.hasNotificationSound(kit.mode()) && !(kind === "completion" && viewingInbox()) && !(quiet && banner) && playSound(kind);
    delivered(from, heard || banner !== null);
  };
  const botBanner = (state: State, kind: "input" | "completion"): NotificationHandle | null => {
    const { card, status, route } = state;
    if (route.kind !== "bot") return null;
    const event = botAttentionKind(route, card, kind, status);
    if (event === null) return null;
    const identity = kind === "completion" ? String(state.completedAt) : (state.attention ?? "");
    const tag = kit.tag("goat2:" + state.key + ":" + event + ":" + identity);
    // silent: the OS sound would bypass the person's sound setting (OS-SOUND); presentBot plays GOAT's own sound.
    // v1 apps/web/src/components/goatBot/GoatBotAttentionNotifier.tsx:36-39 left the OS sound on.
    const handle = show(
      botAttentionTitle(route.botName, event),
      { tag, silent: true, requireInteraction: env.windows(), ask: kind === "input" && asking(state) },
      state.key,
      true,
    );
    if (kind === "input" && asking(state)) rememberAsk(state.key, tag, handle);
    return handle;
  };

  // Results (finished, failed, usage limit; a bot's finished or failed) the first pass after an outage finds are held
  // here and shown together (owner 2026-11-29: a long outage gives at most one summary banner for results, never one per
  // thread; v1 showed one per thread). Needs-you asks always show on their own.
  let heldResults: Array<{ readonly state: State; readonly kind: "input" | "completion" }> | null = null;
  const isResult = (state: State, kind: "input" | "completion") => {
    if (kind === "completion") return true;
    return state.status === "failed" || state.status === "limited";
  };
  // Would this result be shown on its own right now (alert settings, the thread on screen)? Mirrors present*.
  const resultAllowed = ({ state, kind }: { readonly state: State; readonly kind: "input" | "completion" }) => {
    if (!scopeAllows(state.key)) return false;
    if (viewing(state.key) || muted(alertSourceOf(state))) return false;
    if (state.route.kind === "bot") {
      if (quietMuted("bot_reply")) return false;
      const event = botAttentionKind(state.route, state.card, kind, state.status);
      return event !== null && allowsBotAlert(deps.botAlerts(), event);
    }
    if (!turnCompletionAllowed(state.key, kind, state.status)) return false;
    if (quietMuted(state.status === "failed" ? "turn_failed" : "turn_completed")) return false;
    return allowsThreadAlert(deps.threadAlerts(), kind, state.status);
  };
  const flushResults = (held: ReadonlyArray<{ readonly state: State; readonly kind: "input" | "completion" }>) => {
    const allowed = held.filter(resultAllowed);
    // Sound: one completion sound for the results allowed (thread or bot), as one result would play (review P1 on fa50473:
    // sound and banners are decided separately). Suppressed while triaging Inbox.
    const heard = allowed.length > 0 && !viewingInbox() && kit.hasNotificationSound(kit.mode()) && playSound("completion");
    // Banners: each result by its own rule (thread: banners on, window not in front; bot: permission); the summary
    // counts, names and opens only those.
    const threadOk = threadBannerOk();
    const botOk = botBannerOk();
    const banners = allowed.filter(({ state }) => (state.route.kind === "bot" ? botOk : threadOk));
    // One alert for each source in it, however many of its results it holds.
    const countOnce = (items: typeof allowed) => {
      for (const from of new Map(items.map(({ state }) => { const own = alertSourceOf(state); return [own.key, own]; })).values()) delivered(from, true);
    };
    if (heard) countOnce(allowed);
    const first = banners[0];
    if (first === undefined) return;
    if (banners.length === 1) {
      const banner = (first.state.route.kind === "bot" ? botBanner : threadBanner)(first.state, first.kind);
      if (!heard && banner) countOnce(banners);
      return;
    }
    const count = (match: (item: { readonly state: State; readonly kind: "input" | "completion" }) => boolean) => banners.filter(match).length;
    const summaryTitle = resultsNotificationTitle(
      count(({ kind }) => kind === "completion"),
      count(({ state, kind }) => kind !== "completion" && state.status === "failed"),
      count(({ state, kind }) => kind !== "completion" && state.status === "limited"),
    );
    const titles = banners.map(({ state }) => state.card.title);
    const hidePreviews = readHostNotifications().hidePreviews === true;
    const summary = show(
      summaryTitle,
      { body: hidePreviews ? webT("appError.hiddenPreview") : resultsNotificationBody(titles), tag: "goat2:results:" + env.now(), silent: true },
      first.state.key,
      true,
    );
    if (!heard && summary) countOnce(banners);
  };

  /** Whether the host's attention feed alerts this card change itself (see the header), so the card rules stay quiet. */
  const hostAlerts = (state: State, kind: "input" | "completion") => {
    if (!hostAttention || state.route.kind !== "bot" || state.card.machine !== undefined) return false;
    const event = botAttentionKind(state.route, state.card, kind, state.status);
    if (event === null) return false;
    if (event !== "finished" && event !== "failed") {
      const newest = state.card.needsYou?.kind;
      if (newest === undefined || NO_ATTENTION_EVENT.has(newest)) return false;
    }
    const parent = state.card.parent?.threadId;
    const worker = !state.route.own && parent !== undefined && botIndex(source.getSnapshot().state.bots).has(parent);
    return event === "finished" || event === "failed" ? worker : state.route.own || worker;
  };
  /** Shows by the card rules what was left to the feed and is still true (an ask still open). */
  const flushDeferred = () => {
    const held = [...deferred];
    deferred.clear();
    for (const [threadId, kind] of held) {
      const state = previous.get(threadId);
      if (!state || state.route.kind !== "bot" || (kind === "input" && !asking(state))) continue;
      presentBot(state, kind);
    }
  };

  /** One attention frame: each ask on its own banner, results (finished, failed) as one summary when several arrive
   * together (a resumed subscription after an outage), one sound per kind. v1 GoatBotAttentionNotifier rules. */
  const presentAttention = (batch: AttentionBatch) => {
    if (stopped) return;
    const mode = deps.botAlerts();
    const now = env.now();
    const cards = source.getSnapshot().state.cards;
    const asks: Array<{ readonly event: AttentionBatch["events"][number]; readonly kind: BotAttentionKind; readonly quiet: boolean }> = [];
    const results: Array<{ readonly event: AttentionBatch["events"][number]; readonly kind: BotAttentionKind }> = [];
    for (const event of batch.events) {
      if (!scopeAllows(event.threadId)) continue;
      if (agentAlertScopeOf(readHostNotifications()) === "owned_only") {
        const bot = source.getSnapshot().state.bots[event.botId];
        if (!bot || (bot.trustOrigin !== undefined && bot.trustOrigin !== "local_owner") || bot.archivedAt != null) continue;
      }
      if (seenEvents.has(event.eventId)) continue;
      // History a cursorless subscription replays: only what happened since this coordinator started is news.
      if (batch.replay && !(Date.parse(event.occurredAt) >= startedAt)) continue;
      seenEvents.add(event.eventId);
      if (seenEvents.size > SEEN_ATTENTION_EVENTS) seenEvents.delete(seenEvents.values().next().value as string);
      deferred.delete(event.threadId);
      heardAt.delete(event.threadId);
      heardAt.set(event.threadId, now);
      if (heardAt.size > SEEN_ATTENTION_EVENTS) heardAt.delete(heardAt.keys().next().value as string);
      // An archived thread stays quiet; a snoozed one only for results (the card gate's rules).
      const card = cards[event.threadId];
      const result = event.kind === "finished" || event.kind === "failed";
      if (card && (card.archivedAt !== null || (result && cardSnoozed(card, now)))) continue;
      if (!isAttentionKind(event.kind) || !allowsBotAlert(mode, event.kind) || viewing(event.threadId)) continue;
      if (quietMuted(result ? "bot_reply" : "needs_you")) continue;
      const quiet = muted(botAlertSource(event.botId, event.botName));
      if (!result) asks.push({ event, kind: event.kind, quiet });
      else if (!quiet) results.push({ event, kind: event.kind });
    }
    // Events the host lost: what the card rules left to them is shown from the cards, once the pages after the gap have
    // all arrived (an ask whose event is on a later page is covered by it).
    if (batch.gap !== null) gapPending = true;
    if (gapPending && batch.caughtUp) {
      gapPending = false;
      flushDeferred();
    }
    const sound = kit.hasNotificationSound(kit.mode());
    const bannerOk = botBannerOk();
    const bannered = new Set<string>();
    let askSound = false;
    for (const { event, kind, quiet } of asks) {
      const tag = kit.tag("goat2:attention:" + event.eventId);
      const banner = bannerOk ? show(botAttentionTitle(event.botName, kind), { tag, silent: true, requireInteraction: env.windows(), ask: true }, event.threadId, true) : null;
      rememberAsk(event.threadId, tag, banner);
      if (quiet && banner) closeAsks(event.threadId, banner);
      if (!quiet || !banner) askSound = true;
      if (!banner) continue;
      bannered.add(event.botId);
      delivered(botAlertSource(event.botId, event.botName), true);
    }
    // The one sound of a batch is one alert for each bot in it that got no banner.
    const countHeard = (events: typeof results) => {
      for (const [botId, botName] of new Map(events.map(({ event }) => [event.botId, event.botName]))) if (!bannered.has(botId)) delivered(botAlertSource(botId, botName), true);
    };
    if (sound && askSound && playSound("input")) countHeard(asks);
    bannered.clear();
    const resultHeard = sound && results.length > 0 && !viewingInbox() && playSound("completion");
    if (resultHeard) countHeard(results);
    const first = results[0];
    if (first === undefined || !bannerOk) return;
    if (results.length === 1) {
      const banner = show(
        botAttentionTitle(first.event.botName, first.kind),
        { tag: kit.tag("goat2:attention:" + first.event.eventId), silent: true, requireInteraction: env.windows() },
        first.event.threadId,
        true,
      );
      if (!resultHeard && banner) countHeard(results);
      return;
    }
    const finished = results.filter((r) => r.kind === "finished").length;
    const failed = results.length - finished;
    const title = resultsNotificationTitle(finished, failed, 0);
    const titles = results.map((r) => cards[r.event.threadId]?.title ?? r.event.botName);
    const hidePreviews = readHostNotifications().hidePreviews === true;
    const summary = show(
      title,
      {
        body: hidePreviews ? webT("appError.hiddenPreview") : resultsNotificationBody(titles),
        tag: kit.tag("goat2:attention:results:" + env.now()),
        silent: true,
        requireInteraction: env.windows(),
      },
      first.event.threadId,
      true,
    );
    if (!resultHeard && summary) countHeard(results);
  };

  // One v1 gate per thread (review P1/P2 on 99350ad): v1's gate forgets threads only through retain(keys), which walks
  // all it holds; with one per thread, a thread that leaves (or is recreated under its id) just drops its gate, so no
  // pass walks the others. Same v1 gate, same rules, keyed by one thread each.
  const gates = new Map<string, V1NotificationGate<string>>();
  const onGate = (threadId: string, kind: "input" | "completion") => {
    if (stopped) return;
    const state = previous.get(threadId);
    if (!state) return;
    if (hostAlerts(state, kind)) {
      const heard = heardAt.get(threadId);
      if (heard === undefined || env.now() - heard > ATTENTION_MATCH_MS) deferred.set(threadId, kind);
      return;
    }
    if (heldResults && isResult(state, kind)) {
      heldResults.push({ state, kind });
      return;
    }
    if (state.route.kind === "bot") presentBot(state, kind);
    else presentThread(state, kind);
  };
  const gateFor = (threadId: string) => {
    let gate = gates.get(threadId);
    if (!gate) {
      gate = kit.createGate<string>(onGate);
      gates.set(threadId, gate);
    }
    return gate;
  };
  /** Forget a thread entirely: its gate, ask generation and announcer memory. */
  const forget = (threadId: string) => {
    gates.get(threadId)?.clear();
    gates.delete(threadId);
    asks.delete(threadId);
    announced.delete(threadId);
    deferred.delete(threadId);
    runStartedAt.delete(threadId);
    lastRunDurationMs.delete(threadId);
    closeAsks(threadId);
  };

  /** The changed cards leave every other card's route as it was: each was seen before (no arrival, no departure of a
   * card that notified) and kept its kind, parent, bot and, for a bot's own thread, its title (notificationRoute reads
   * these of a worker's ancestors). A side chat never notifies and is never anyone's route, so it may come and go. */
  const routeSafe = (ids: ReadonlySet<string>, cards: Readonly<Record<string, ThreadCard>>) => {
    for (const id of ids) {
      const card = cards[id];
      const prior = previous.get(id);
      if (!card) {
        if (prior) return false;
        continue;
      }
      if (!prior) {
        if (card.sideChatOf) continue;
        return false;
      }
      const was = prior.card;
      if (was.kind !== card.kind || was.botId !== card.botId || was.parent?.threadId !== card.parent?.threadId || was.sideChatOf !== card.sideChatOf) return false;
      if (card.kind === "bot" && was.title !== card.title) return false;
    }
    return true;
  };

  // v1 observeThreads (:506-587) over cards; the host's cards are live only after cards_caught_up (v1: a live shell).
  // changes: what HostClient.watchCards says changed since the last wake; absent (a plain subscribe), every card is
  // looked at.
  // mesh-30 (PRD perf.md #14): a measuring page times each re-check (host/perfHook.ts); nothing runs without its hook.
  const observe = (changes?: CardChanges) => {
    const perf = goat2PerfHook();
    if (!perf) return observeNow(changes);
    const t0 = performance.now();
    observeNow(changes);
    perf("notifications.recheck", { ms: performance.now() - t0 });
  };
  const observeNow = (changes?: CardChanges) => {
    if (stopped) return;
    const snapshot = source.getSnapshot();
    const { cards, bots } = snapshot.state;
    // Settled, not just caught up (R-D): while a machine's cards are sent again after its reset they are briefly missing;
    // pausing keeps their gates and history, and the re-check after it notifies only for what really changed.
    if (snapshot.connection !== "open" || !cardsSettled(snapshot.state) || snapshot.fromCache) {
      // v1 paused the gate here to stop background-wake grace timers; GOAT 2 cards have no background wakes
      // (observeCard sets backgroundWake false), so the gates hold no timers and nothing walks them.
      paused = true;
      return;
    }
    if (cards === lastCards && bots === lastBots && !paused && (snapshot.state.cardsSubId ?? null) === lastSubId && (snapshot.state.cardsResets ?? 0) === lastResets) return;
    // After an outage every card is compared with what was last seen in one pass (v1 entry.reconnecting, :536-544). A
    // card the host did not change keeps its object across a cursor resume, so it is skipped by identity; a cards reset
    // sends fresh objects, which are looked at again and notify only for what really changed (PRD perf.md #14: O(T),
    // no JSON comparisons, no banners from re-evaluation itself). v1 re-observed every thread to restart paused
    // background-wake timers; GOAT 2 cards have no background wakes.
    // A new cards subscription is a reconnect even when the wakes coalesced the outage away (review P1 on bfc8673), and
    // so is a cards_reset the host sends on the same subscription after the client fell behind (ws/mod.rs cards_reset,
    // too_far_behind): the client counts accepted resets (review P1 on 9203d13).
    const subId = snapshot.state.cardsSubId ?? null;
    const resets = snapshot.state.cardsResets ?? 0;
    const resubscribed = (lastSubId !== null && subId !== lastSubId) || (lastResets !== null && resets !== lastResets);
    lastSubId = subId;
    lastResets = resets;
    const afterOutage = paused || resubscribed;
    paused = false;
    const baseline = lastCards !== null;
    const botsSame = bots === lastBots;
    lastCards = cards;
    lastBots = bots;
    const now = env.now();
    liveSince ??= now;
    // #5671: a live change the card watcher names card by card (not a reset, a replay or the first look).
    const namedLive = changes !== undefined && !changes.all && baseline && !afterOutage ? changes.ids : null;
    const open = new Set(deps.openThreadIds());
    const botsByThread = botIndex(bots);
    const changed: Array<[State | undefined, State, boolean, boolean]> = [];
    const spoken: string[] = [];
    /** One card: its route resolved against the current cards and bots; skipped when the same object or every field the
     * decision reads is unchanged; otherwise observed, queued for its gate and stepped through the announcer. Returns
     * the state to keep, or null for a card that never notifies (a side chat). */
    const visit = (key: string, card: ThreadCard, prior: State | undefined): State | null => {
      // The same id with another log epoch is a new thread (the store recreated it): nothing of the old one carries over,
      // but it is a thread the person was already shown, so an ask it opened (even before its first card reached us,
      // during an outage) still notifies once (review P1 on ef7fe8a).
      let recreated = false;
      if (prior && prior.card.epoch !== card.epoch) {
        forget(key);
        prior = undefined;
        recreated = true;
      }
      const route = notificationRoute(card, cards, bots, botsByThread);
      if (route === null) return null;
      if (prior && (prior.card === card || sameForNotifications(prior.card, card))) {
        return prior.card === card && sameRoute(prior.route, route) ? prior : { ...prior, card, route };
      }
      const seen = observeCard(card, asks.get(key));
      asks.set(key, seen.memory);
      if (card.status === "running") {
        if (!runStartedAt.has(key)) runStartedAt.set(key, now);
      } else {
        const started = runStartedAt.get(key);
        if (started !== undefined) {
          lastRunDurationMs.set(key, Math.max(0, now - started));
          runStartedAt.delete(key);
        }
      }
      const state: State = { ...seen.observation, key, card, route, status: seen.status };
      // #5671: a thread born while watching whose first card already finished (or asks) is one whose run we missed.
      const born = prior === undefined && !recreated && namedLive !== null && namedLive.has(key) && bornWhileWatching(card, liveSince);
      // Its run was never seen running: "long turns only" reads the duration from the card's own times.
      if (born && state.completedAt !== null && card.createdAt) lastRunDurationMs.set(key, Math.max(0, state.completedAt - Date.parse(card.createdAt)));
      changed.push([prior, state, recreated, born]);
      // The background announcer, stepped for this card only: v1's fold (backgroundThreadAnnouncement.ts:76-113) on
      // the thread's own memory; an unchanged card cannot announce, so it is not stepped (v1 refolded every thread).
      if (card.archivedAt !== null) {
        announced.delete(key);
      } else {
        const memory = announced.has(key) ? new Map([[key, announced.get(key)]]) : new Map<string, unknown>();
        const step = kit.nextBackgroundAnnouncement(memory, [announcerSnapshot(state, open, now)], null);
        announced.set(key, step.memory.get(key));
        if (step.announcement !== null && (asking(state) || !muted(alertSourceOf(state)))) spoken.push(step.announcement);
      }
      return state;
    };
    // Live, between outages, the watcher names the cards that changed (owner 2026-11-30: a thread streaming next to
    // 10,000 cards must not cost a pass over all of them per wake): only those are visited, when nothing another card's
    // route reads moved (the bots, a card arriving or leaving, a card's own kind, parent, bot or a bot's title).
    if (changes && !changes.all && !afterOutage && baseline && botsSame && routeSafe(changes.ids, cards)) {
      for (const id of changes.ids) {
        const card = cards[id];
        if (!card) continue; // a side chat that left (onlyRouteSafe: nothing that notified)
        const state = visit(id, card, previous.get(id));
        if (state) previous.set(id, state);
        else previous.delete(id);
      }
    } else {
      // One pass over the cards (PRD perf.md #14, reviews on fa50473, 6fafef4, 99350ad): a card the pass meets is struck
      // from the previous map, so what is left there is exactly what left the host, forgotten by key; nothing walks all
      // cards or all gates again. No JSON comparisons.
      const leaving = previous;
      const next = new Map<string, State>();
      for (const [key, card] of Object.entries(cards)) {
        const prior = leaving.get(key);
        if (prior) leaving.delete(key);
        const state = visit(key, card, prior);
        if (state) next.set(key, state);
      }
      // What is left in the previous map left the host (deleted threads, a thread missing reset): forgotten by key.
      for (const id of leaving.keys()) forget(id);
      previous = next;
    }
    if (changed.length === 0) return;
    for (const [, state] of changed) if (!asking(state)) closeAsks(state.key);
    heldResults = afterOutage ? [] : null;
    for (const [prior, state, recreated, born] of changed) {
      const gate = gateFor(state.key);
      const options = {
        archived: state.card.archivedAt !== null,
        quiet: cardRunQuiet(state.card),
        snoozed: cardSnoozedForNotification(state.card, state.completedAt, now),
      };
      if (recreated) {
        // Prime the fresh gate with the thread "seen, nothing open" at its current run (a first sighting marks that run
        // handled, so an older completion stays quiet), then observe it: an open ask is fresh and notifies once.
        const primed: State = { ...state, attention: null, requestId: null };
        gate.observe(state.key, undefined, primed, options);
        gate.observe(state.key, primed, state, options);
      } else if (born) {
        // Seen running with nothing open first, so its first completion or ask alerts once by the usual rules.
        const primed: State = { ...state, attention: null, requestId: null, settled: false, completedAt: null };
        gate.observe(state.key, undefined, primed, options);
        gate.observe(state.key, primed, state, options);
      } else {
        gate.observe(state.key, prior, state, options);
      }
    }
    const held = heldResults;
    heldResults = null;
    if (held && held.length > 0) flushResults(held);
    if (spoken.length > 0) deps.announce(spoken.join(". "));
  };

  const unsubscribe = source.watchCards ? source.watchCards(observe) : source.subscribe(() => observe());
  const stopAttention = source.watchAttention?.({
    events: presentAttention,
    served: (served) => {
      hostAttention = served;
      if (!served) {
        gapPending = false;
        flushDeferred();
      }
    },
  });
  const stopDismissed = source.watchNotificationDismissed?.(onDismissed);
  const stopFocus = env.onFocus(clearPending);
  // v1 applyMode (ThreadNotificationCoordinator.tsx:715-725): clear pending desktop notifications when the mode changes.
  let appliedMode = kit.mode();
  const stopMode = kit.subscribe?.(() => {
    const nextMode = kit.mode();
    if (nextMode === appliedMode) return;
    appliedMode = nextMode;
    clearPending();
  });
  observe();
  return () => {
    stopped = true;
    unsubscribe();
    stopAttention?.();
    stopDismissed?.();
    stopFocus();
    stopMode?.();
    for (const gate of gates.values()) gate.clear();
    gates.clear();
    clearPending();
  };
}
