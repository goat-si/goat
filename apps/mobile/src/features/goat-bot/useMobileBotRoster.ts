import { expectedOwner, logicalBot, poolProfiles, sameRoster } from "./mobilePoolOwner";
import { botRoster, botRosterGroups } from "@goat2/client-runtime/goatBot";
import type { BotProfile, EnvironmentId } from "@goat2/contracts";
import { RegistryContext, useAtomValue } from "@effect/atom-react";
import { Atom } from "effect/reactivity";
import { useCallback, useContext, useEffect, useMemo, useRef, useState } from "react";
import { environmentCatalog } from "../../connection/catalog";
import { queryDenied } from "../../persistence/queryDenied";
import { useSafeGT } from "../../i18n/safeGT";
import { useAppActive } from "../../lib/appState";
import { useDeadlinePassed } from "../../lib/clock";
import { useOptionalScreenActive as useScreenActive } from "../../lib/routeFocusContext";
import { useSyncExternalStoreWhileVisible } from "../../lib/useSyncExternalStoreWhileVisible";
import { KEPT_SUMMARY_TTL, summarize } from "./keptSummaryStore";
import { connectionRefusedAtom } from "./keptPerComputerStore";
import { channelEnvironment } from "../../state/channels";
import { useEnvironments } from "../../state/environments";
import { environmentPresentations } from "../../state/presentation";
import { useEnvironmentQuery } from "../../state/query";
import { pickMobileGoatBotHomeEnvironment } from "./goatBotHomeMode";
import { useMobileGoatBotHomeMode } from "./useMobileGoatBotHomeMode";
import { syncMobileGoatBotMembers } from "./mobileGoatBotMembers";
import { isComputerReadable, useComputerRefused, useComputerReadable, useComputerStartingOver, useKeptRead } from "./useKeptPerComputer";
import { useKeptBotSummary, type OfflineBotSummary } from "./useOfflineBotSummary";
import { useKeptPoolRoster } from "./useKeptPoolRoster";
import { useLastLiveHome, useOwnerQualifiedRead, usePoolHomeRows } from "./poolHomeSummary";
import { useReconnectGrace } from "../../state/reconnect-grace";

type SummaryRow = NonNullable<OfflineBotSummary["bots"]>["data"][number];
function summaryEntries(rows: readonly SummaryRow[]) {
  return [
    { kind: "main" as const, profile: rows.find((row) => row.role === "main") ?? null },
    ...rows
      .filter((row) => row.role === "member")
      .map((profile) => ({ kind: "member" as const, profile })),
  ];
}

function useMobileBotProfiles(botId?: string, rosterEnvironmentId?: string) {
  const registry = useContext(RegistryContext);
  const home = useMobileGoatBotHomeMode();
  // A single paired computer is unambiguous while its config loads. Never move a saved
  // or hand-picked Home, or change the chat sender's selection rules.
  const sole = home.environments.length === 1 ? home.environments[0] : undefined;
  const poolRoute = home.poolRoute;
  const selected =
    home.loaded === false || poolRoute === null
      ? null
      : poolRoute
        ? home.environments.find((env) => env.environmentId === poolRoute.environmentId)
        : (("source" in home && home.source !== undefined
            ? home.source
            : pickMobileGoatBotHomeEnvironment(
                home.environments,
                home.botRef,
                home.pickedEnvironmentId,
              )) ??
          (home.botRef == null &&
          home.pickedEnvironmentId == null &&
          (sole?.homeTarget?.settingsLoaded === false || sole?.supportsChannelLedger)
            ? sole
            : null));
  const environmentId = selected?.environmentId ?? null;
  const { presentationById } = useEnvironments();
  const capabilities =
    environmentId === null
      ? undefined
      : presentationById.get(environmentId)?.serverConfig?.environment.capabilities;
  const connected = selected?.connected === true;
  const supportsProfiles = capabilities?.goatBotProfiles;
  const supportsMembers = capabilities?.goatBotMembers === true;
  // The query family keys reads by the complete input. A late answer from a previous
  // owner or roster revision cannot replace this one, even when a device comes back.
  const owner = poolRoute?.owner;
  const enabled = connected && supportsProfiles !== false &&
    (supportsProfiles === true || (botId !== undefined && supportsMembers));
  const list = useMemo(
    () => environmentId !== null && enabled
      ? channelEnvironment.listBots({
          environmentId,
          input: {
            ...(supportsMembers ? { includeDeleted: true } : {}),
            ...(owner ? { expectedPoolOwner: expectedOwner(owner) } : {}),
          },
        })
      : null,
    [environmentId, enabled, supportsMembers, owner],
  );
  const profiles = useEnvironmentQuery(list);
  const ownerIds = useMemo(() => (owner && environmentId !== null && poolRoute ? [environmentId, poolRoute.sourceId] : NO_IDS),
    [owner, environmentId, poolRoute]);
  useOwnerQualifiedRead(owner ? list : null, ownerIds, profiles.isPending);
  // A secondary forwards cards, but the Hub roster comes from a one-shot list_bots read.
  // Only reread the mounted owner key, never the secondary's ordinary roster or disk cache.
  const active = useAppActive();
  const screenActive = useScreenActive();
  const remote = owner !== undefined && owner.nodeId !== environmentId;
  const selection = useMemo(() => JSON.stringify([
    environmentId, supportsMembers, home.pickedEnvironmentId, home.botRef?.threadId,
    poolRoute && [poolRoute.sourceId, poolRoute.mainId, expectedOwner(poolRoute.owner), poolRoute.owner.roster],
  ]), [environmentId, supportsMembers, home.pickedEnvironmentId, home.botRef?.threadId, poolRoute]);
  // Only the opaque reference leaves this hook. The Home check closes over both
  // applied readings, including replacement sessions with identical owner counters.
  const isHomeCurrent = home.isHomeCurrent;
  const newSession = () => ({ isHomeCurrent, selection, list, token: {} });
  const [session, setSession] = useState(newSession);
  const currentSession = session.isHomeCurrent === isHomeCurrent && session.selection === selection && session.list === list
    ? session : newSession();
  if (session !== currentSession) setSession(currentSession);
  const rosterSession = currentSession.token;
  // The per-computer cache has no cluster or generation key. Even a directly
  // paired Hub has a different list query from an ordinary computer preview.
  // Never let those two answers overwrite each other on every cache update.
  const { data: listed, display: kept } = useKeptRead(
    "bots",
    environmentId,
    profiles,
    !connected,
    poolRoute === undefined ? "normal" : "live-only",
    owner,
  );
  // A refetch can share its value with a previous session. Remember both identities
  // without holding profiles alive after a refusal. A new settlement may reuse data.
  const [accepted, setAccepted] = useState<{
    readonly session: object | null;
    readonly selection: string;
    readonly query: WeakSet<object>;
    readonly botId: string | undefined;
    readonly rosterEnvironmentId: string | undefined;
    readonly result: WeakSet<object>;
    readonly answer: WeakSet<object>;
    readonly expires: number;
  } | null>(null);
  const result = profiles.successResult;
  const staleResult = result !== null && accepted !== null && accepted.result.has(result) &&
    accepted.session !== rosterSession;
  const settled = result !== null && !staleResult && listed === result.value;
  const expired = useDeadlinePassed(profiles.isPending ? accepted?.expires ?? null : null);
  const refreshing = profiles.isPending && profiles.isSuccess && !expired && listed !== null &&
    accepted?.session === rosterSession && accepted.botId === botId &&
    accepted.rosterEnvironmentId === rosterEnvironmentId && accepted.answer.has(listed);
  const mapped = useMemo(() =>
    poolRoute && listed && (settled || refreshing) ? poolProfiles(poolRoute, listed.bots) : undefined,
    [poolRoute, listed, settled, refreshing]);
  // A relay can return the main profile while a mapped member is still absent.
  // Only the elected owner's full set can establish that a member is missing.
  const incomplete = owner !== undefined && mapped !== undefined &&
    mapped.length < Object.keys(owner.roster).length;
  if (list && mapped && !incomplete && settled && (!accepted?.result.has(result) ||
      accepted.botId !== botId || accepted.rosterEnvironmentId !== rosterEnvironmentId)) {
    setAccepted({
      session: rosterSession, selection, query: new WeakSet([list]), botId, rosterEnvironmentId,
      result: new WeakSet([result]), answer: new WeakSet([listed]),
      expires: result.timestamp + KEPT_SUMMARY_TTL,
    });
  } else if (accepted?.session && !(mapped && !incomplete)) {
    setAccepted({ ...accepted, session: null });
  }
  const warm = useKeptPoolRoster(poolRoute, selection, settled && !incomplete ? mapped : undefined,
    settled ? result.timestamp : undefined, isHomeCurrent, owner ? list : null);
  const retainedChat = refreshing && !remote && !incomplete ? mapped : undefined;
  const retained = retainedChat ?? (!queryDenied(profiles.cause) && !refreshing &&
    (profiles.error !== null || profiles.isPending || incomplete || staleResult) ? warm : undefined);
  const bots = supportsProfiles === false || poolRoute === null ? undefined
    : !poolRoute ? listed?.bots
    : incomplete || retainedChat ? undefined : mapped;
  const isReadCurrent = useCallback(() => {
    if (environmentId === null || poolRoute === null || !isHomeCurrent() ||
        !isComputerReadable(registry, environmentId, false, owner)) return false;
    if (!poolRoute) return true;
    if (!list || registry.get(connectionRefusedAtom(poolRoute.sourceId)) ||
        !registry.get(environmentCatalog.catalogValueAtom).entries.has(poolRoute.sourceId)) return false;
    const live = registry.get(environmentPresentations.presentationsAtom);
    const source = live.get(poolRoute.sourceId);
    const destination = live.get(environmentId);
    const support = destination?.serverConfig?.environment.capabilities;
    if (source?.connection.phase !== "connected" ||
        source.serverConfig?.environment.capabilities.channelLedger !== true ||
        support?.channelLedger !== true ||
        destination?.connection.phase !== "connected" || support?.goatBotProfiles !== true ||
        (support.goatBotMembers === true) !== supportsMembers ||
        (remote && live.has(poolRoute.owner.nodeId as typeof environmentId))) return false;
    return true;
  }, [environmentId, poolRoute, isHomeCurrent, registry, owner, list, supportsMembers, remote]);
  // The owner-qualified query can outlive its connection. A retired settlement
  // identifies the exact read to repeat, never content or permission to act.
  const revalidated = useRef<object | null>(null);
  const revalidate = active && staleResult && list && listed === result.value &&
    accepted.selection === selection && accepted.query.has(list) ? profiles.refresh : null;
  // oxlint-disable-next-line goat/react-effect-budget -- Recheck once on session replacement, shared with mounted chat readers.
  useEffect(() => {
    if (!revalidate || !poolRoute || !list || revalidated.current === rosterSession || !isReadCurrent()) return;
    revalidated.current = rosterSession;
    // A sibling may already have replaced this settlement in the same commit.
    if (registry.get(list) === result) revalidate();
  }, [revalidate, poolRoute, list, rosterSession, isReadCurrent, registry, result]);
  const refreshRemote = screenActive && list && remote && !staleResult && !profiles.isPending && !queryDenied(profiles.cause)
    ? profiles.refresh : null;
  // oxlint-disable-next-line goat/react-effect-budget -- Match Web poolMainBot's interval. Cancel on owner change, background, off-screen or pending query.
  useEffect(() => {
    if (!screenActive || !refreshRemote) return;
    const timer = setInterval(refreshRemote, 60_000);
    return () => clearInterval(timer);
  }, [screenActive, refreshRemote, rosterSession]);
  const isRosterCurrent = () => {
    if (!isReadCurrent()) return false;
    if (!poolRoute) return true;
    if (!list || !bots) return false;
    const current = registry.get(list);
    if (current._tag !== "Success" || current.value !== listed) return false;
    return current.waiting
      ? remote && accepted?.session === rosterSession && Date.now() < accepted.expires
      : current === result && Date.now() < current.timestamp + KEPT_SUMMARY_TTL;
  };
  // A refused pairing removes the route. Keep its label for the denial only,
  // without using it as a roster or chat destination.
  const refusal = poolRoute === null
    ? home.environments.find((entry) => entry.environmentId === (home.refusedId ?? home.pickedEnvironmentId) && entry.refused)
    : undefined;
  // The computer the phone chose as Home, kept while its Pool route waits or drops. Its kept
  // roster is display data; every action still goes through the live route above. With no computer
  // picked, a Home resolves live only while it is connected, so a dropped Home falls back to the one
  // that resolved live last.
  const liveHomeSourceId = poolRoute ? poolRoute.sourceId
    : poolRoute === null ? ("source" in home ? home.source?.environmentId ?? null : null)
    : environmentId;
  const lastLiveHome = useLastLiveHome(liveHomeSourceId);
  const homeSourceId = liveHomeSourceId ??
    (home.botRef == null && home.pickedEnvironmentId == null ? lastLiveHome : null);
  const homeSource = homeSourceId === null ? undefined
    : home.environments.find((entry) => entry.environmentId === homeSourceId);
  return {
    homeBotRef: home.botRef,
    poolRoute,
    owner,
    refusal,
    selected,
    environmentId,
    selection,
    homeSourceId,
    homeSource,
    homeEnvironments: home.environments,
    capabilities,
    connected,
    supportsMembers,
    profiles,
    list,
    kept,
    bots,
    retained,
    retainedChat,
    rosterSession,
    isRosterCurrent,
    staleResult,
    matchedMain: mapped !== undefined && mapped.length > 0,
    incomplete,
    active,
    loadingHome: home.prefsLoading === true,
    // Before a Home is chosen (or while a route waits on its Hub), any candidate machine still
    // dialing means the roster is waiting on a connection, not on a computer that did not answer.
    machinesConnecting: home.environments.some((entry) => !entry.refused && entry.connecting === true),
    selectingHome: !selected && home.environments.some((entry) =>
      !entry.refused && entry.homeTarget?.settingsLoaded === false),
  };
}

/** Disk rows are display metadata only. Only full answers can authorize chat or management. */
export function useMobileBotRoster(options?: {
  readonly includeSlack?: boolean;
  /** The Home grid disables actions on retained rows. Management never opts in. */
  readonly retainForDisplay?: boolean;
}) {
  const gt = useSafeGT();
  const includeSlack = options?.includeSlack !== false;
  const {
    homeBotRef,
    poolRoute,
    owner,
    refusal,
    selected,
    environmentId,
    selection,
    homeSourceId,
    homeSource,
    homeEnvironments,
    capabilities,
    connected,
    supportsMembers,
    profiles,
    list,
    kept,
    bots,
    retained,
    rosterSession,
    isRosterCurrent,
    staleResult,
    matchedMain,
    incomplete,
    active,
    loadingHome,
    machinesConnecting,
    selectingHome,
  } = useMobileBotProfiles();
  const registry = useContext(RegistryContext);
  const refused = useComputerRefused(environmentId) || queryDenied(profiles.cause);
  const denied = refused || !!refusal;
  const restored = useKeptBotSummary(
    environmentId,
    poolRoute === undefined && environmentId !== null &&
      bots === undefined &&
      capabilities?.goatBotProfiles !== false &&
      kept === null &&
      !denied,
    true,
  );
  const summary: OfflineBotSummary | null | undefined = useMemo(
    () =>
      poolRoute === undefined && kept && environmentId && capabilities?.goatBotProfiles !== false
        ? {
            environmentId,
            bots: {
              kind: "bots",
              scope: kept.scope,
              readAt: kept.readAt,
              data: summarize.bots(kept.value),
            },
            asks: null,
          }
        : restored,
    [poolRoute, kept, environmentId, capabilities?.goatBotProfiles, restored],
  );
  const supportsProfilesFlag = capabilities?.goatBotProfiles !== false;
  // Applied cards can populate a cold grid before the Hub has proved every
  // member. Never use this preview for chat, management or member removal.
  const readable = useComputerReadable(environmentId, false, owner);
  const canPreview = options?.retainForDisplay === true && !denied && readable && supportsProfilesFlag && !bots;
  const preview = canPreview && !retained ? poolRoute?.preview : undefined;
  // A hidden workspace tab stops listening to the Pool roster preview and reads it again on return.
  const snapshot = useSyncExternalStoreWhileVisible(
    preview?.subscribe ?? noSubscription,
    preview?.getSnapshot ?? noPreview,
  );
  const liveRows = useMemo(() => poolRoute && snapshot && sameRoster(snapshot.owner, poolRoute.owner)
    ? poolProfiles(poolRoute, snapshot.bots) : undefined, [poolRoute, snapshot]);
  const displayBots = canPreview ? retained ?? (liveRows?.length ? liveRows : undefined) : bots;
  // The Home grid alone may paint the Home's last verified Pool roster: on cold start before the
  // socket connects, while the route waits or drops, and through a resumed session's first read.
  // A bot leaves only with the next complete live answer. A standalone Home's own disk summary
  // goes first.
  const homeRows = usePoolHomeRows(
    options?.retainForDisplay === true && !denied && supportsProfilesFlag && bots === undefined &&
      (poolRoute !== undefined || (summary !== undefined && !summary?.bots)) ? homeSourceId : null,
  );
  const cachedHome: OfflineBotSummary | null = useMemo(
    () => homeRows !== null && homeSourceId !== null && !retained && !summary?.bots
      ? {
          environmentId: homeSourceId,
          bots: { kind: "bots", scope: "home", readAt: homeRows.readAt, data: homeRows.rows },
          asks: null,
        }
      : null,
    [homeRows, homeSourceId, retained, summary],
  );
  const displayOnlyRefresh = cachedHome !== null || (displayBots !== undefined && displayBots !== bots);
  // A drop the supervisor keeps retrying stays quiet; one it does not retry says so after the
  // window. A Hub reached through its own pairing has to be reachable too.
  const homeTarget = homeRows !== null && homeRows.destination !== homeSourceId
    ? homeEnvironments.find((entry) => entry.environmentId === homeRows.destination) : undefined;
  const homeDown = [homeSource, homeTarget].some((entry) =>
    entry !== undefined && !entry.connected && entry.connecting !== true);
  const homeQuiet = useReconnectGrace(cachedHome !== null && homeDown);
  const selectedQuiet = useReconnectGrace(
    selected != null && !selected.connected && selected.connecting !== true,
  );
  const problem = typeof profiles.cause === "object" && profiles.cause !== null ? profiles.cause as {
    reason?: unknown; rosterProblem?: unknown;
  } : null;
  const rosterFailure = typeof problem?.rosterProblem === "string" || problem?.reason === "delivery_failed" ||
    profiles.error === "Could not deliver the channel message.";
  const restarting = useComputerStartingOver(
    profiles.error != null ? environmentId : null,
    owner,
  );
  const retry =
    (readable || restarting) && !denied && (profiles.error !== null || incomplete || staleResult) && !profiles.isPending
      ? profiles.refresh
      : null;
  const settled = profiles.successResult !== null && !incomplete && !staleResult;
  // A previous Hub's answer may be entirely filtered out on cutover. Never
  // schedule work for the new owner on the strength of those unrelated rows.
  const automaticRetry = staleResult || (incomplete && !matchedMain) ? null : retry;
  // A failed read gets a short series of automatic retries per query (keyed by owner and revision) and
  // Home selection; an incomplete answer gets one immediate recheck. Every mounted reader shares one
  // count, reset when the app leaves the foreground, the computer disconnects or a read settles. A Home
  // session replaced while none of those happen keeps a spent count: its failure stays, with Try again.
  // While a retry is still ahead the roster reads as loading: a slow or dropped first read must not
  // flash a failure the next attempt is about to replace.
  const retryLedger = list ? automaticRetries(list) : NO_RETRIES;
  const spent = useAtomValue(retryLedger);
  const retriesUsed = spent?.selection === selection ? spent.used : 0;
  const retryBudget = incomplete ? 1 : AUTOMATIC_RETRY_DELAYS_MS.length;
  const retryAhead = active && connected && !settled && automaticRetry !== null && retriesUsed < retryBudget;
  const loadingBots = profiles.isPending || retryAhead;
  const listError = loadingBots ? null : !rosterFailure ? profiles.error
    : problem?.rosterProblem === "timeout" ? gt("Bots did not answer in time.")
    : problem?.rosterProblem === "unreachable" ? gt("Could not reach the computer.")
    : problem?.rosterProblem === "syncing" ? gt("Syncing your bots and recent activity.")
    : gt("Could not load bots. Try again.");
  const error = listError ?? (cachedHome !== null && homeDown && !homeQuiet
    ? gt("Could not reach the computer.") : null);
  const restoring = summary === undefined || loadingHome;
  const rosterPending = !denied && !error && !summary?.bots && displayBots === undefined && !cachedHome &&
    (restoring || selectingHome || poolRoute === null || incomplete || staleResult ||
      profiles.isPending || ((connected || selected?.connecting === true) && supportsProfilesFlag));
  const groups = useMemo(() => botRosterGroups(bots ?? EMPTY_LISTED_BOTS), [bots]);
  const full = useMemo(
    () => botRoster({ supportsProfiles: supportsProfilesFlag, bots: displayBots }),
    [supportsProfilesFlag, displayBots],
  );
  const display = useMemo(
    () =>
      cachedHome
        ? { summary: cachedHome, bots: summaryEntries(cachedHome.bots?.data ?? []) }
        : summary?.bots
          ? { summary, bots: summaryEntries(summary.bots.data) }
          : { summary: null, bots: restoring || rosterPending || denied || (poolRoute && !displayBots) ? [] : full },
    [cachedHome, summary, restoring, rosterPending, denied, poolRoute, displayBots, full],
  );
  // oxlint-disable-next-line goat/react-effect-budget -- Retry an incomplete or failed read within its budget per active Home and revision. Cancel on background, unmount or refusal.
  useEffect(() => {
    if (!active || !connected || settled) {
      if (registry.get(retryLedger) !== null) registry.set(retryLedger, null);
      return;
    }
    if (!automaticRetry || retriesUsed >= retryBudget) return;
    const run = () => {
      registry.set(retryLedger, { selection, used: retriesUsed + 1 });
      // Another mounted reader can have started this same query earlier in this
      // commit. Refresh replaces the in-flight request, so check the atom now.
      if (list && registry.get(list).waiting) return;
      automaticRetry();
    };
    if (incomplete) return run();
    const timer = setTimeout(run, AUTOMATIC_RETRY_DELAYS_MS[retriesUsed]);
    return () => clearTimeout(timer);
  }, [active, connected, rosterSession, automaticRetry, settled, incomplete, registry, list, retryLedger, retriesUsed, retryBudget, selection]);
  // oxlint-disable-next-line goat/react-effect-budget -- Keep the environment's send queue to the members the roster lists as active.
  useEffect(() => {
    if (environmentId !== null && supportsMembers && bots !== undefined)
      syncMobileGoatBotMembers(environmentId, bots);
  }, [environmentId, supportsMembers, bots]);
  const slack = useEnvironmentQuery(
    includeSlack && environmentId !== null && connected && capabilities?.slackChannel === true
      ? channelEnvironment.slackSettings({ environmentId, input: {} })
      : null,
  );
  const offlineRows = useMemo(
    () =>
      !connected && bots !== undefined ? full.flatMap((row) => row.profile ?? []) : undefined,
    [connected, bots, full],
  );
  return {
    ...display,
    rosterSession,
    isRosterCurrent: () => !displayOnlyRefresh && isRosterCurrent(),
    displayOnlyRefresh,
    rosterPending,
    refusedBy: refusal ? refusal.label ?? refusal.environmentId
      : refused ? selected?.label ?? environmentId : null,
    homeBotRef,
    poolRoute,
    // The read-only panel can paint warm profiles before its separate ask summary arrives.
    offlineRows,
    restoring,
    // Fleet presence is independent of the selected Home and its owner-bound read.
    waitingForRoster: rosterPending,
    readable,
    groups,
    supportsMembers,
    supportsTemplates: capabilities?.goatBotTemplates === true,
    supportsPackages: capabilities?.goatBotPackages === true,
    /** No computer, or none of its capabilities read yet: not taken as an older server. */
    membersUnknown: capabilities === undefined,
    connected,
    // Inside the quiet window a dropped Home reads as reconnecting, never as offline.
    connecting: selected?.connecting === true || selectedQuiet,
    computerLabel: selected?.label ?? null,
    environmentId,
    slackEnabled:
      includeSlack && readable && slack.data?.some((connection) => connection.enabled) === true,
    error,
    canRetryBots: retry !== null,
    /** A bot list read is under way or an automatic retry is still ahead: a waiting roster is loading, not failed. */
    loadingBots,
    /** A candidate Home machine is still connecting (the selected one, or any before one is chosen). */
    machinesConnecting,
    /** Every bot the list holds, hidden and deleted included; null before it has answered. */
    listedBots: bots ?? null,
    /** Reads the bot list again; null while a read is under way or none has answered yet. */
    refreshBots: profiles.data !== null && !profiles.isPending ? profiles.refresh : null,
    /** Reads the bot list again after it failed; always offered beside its error. */
    retryBots: profiles.refresh,
  };
}

const noSubscription = () => () => {};
// Two automatic retries after a failed read (three attempts in all), the second one later.
const AUTOMATIC_RETRY_DELAYS_MS = [2_000, 4_000] as const;
// Automatic retries already spent on one bot list query, for one Home selection, since it last answered.
type SpentRetries = { readonly selection: string; readonly used: number } | null;
const automaticRetries = Atom.family((_list: object) => Atom.make<SpentRetries>(null));
const NO_RETRIES = Atom.make<SpentRetries>(null);
const NO_IDS: readonly EnvironmentId[] = [];
const noPreview = () => null;
const EMPTY_LISTED_BOTS: ReadonlyArray<BotProfile> = [];

/**
 * The member bot a GoatBot screen names, deleted ones included; null for main. Also the main
 * bot's profile, which names the main chat, and the computer's listed bots for `@` tagging.
 * Reads the roster's own query. A named member the roster does not know is reported missing only
 * once the roster has answered, so it never falls back to main.
 */
export function useMobileGoatBotMember(
  botId: string | undefined,
  rosterEnvironmentId?: string,
  options?: { readonly keepMainChat: boolean },
) {
  const {
    selected, environmentId, capabilities, profiles, bots, connected, poolRoute, refusal,
    incomplete, staleResult, retainedChat, isRosterCurrent,
  } = useMobileBotProfiles(botId, rosterEnvironmentId);
  // Hold a logical selection while the elected owner remaps physical ids. A different
  // cluster or a missing mapping must never silently open a namesake.
  const request = JSON.stringify([rosterEnvironmentId, botId]);
  const owner = poolRoute?.owner;
  const differentComputer = rosterEnvironmentId !== undefined && rosterEnvironmentId !== environmentId;
  const logical = owner && botId && !differentComputer ? logicalBot(owner, botId) : undefined;
  const initial = logical && owner ? { request, cluster: owner.clusterId, logical } : null;
  const [held, setHeld] = useState(initial);
  // Capture only the first confirmed mapping for a request. A status refresh
  // must not replace it with a new bot that now has the old physical ID.
  const previous = held?.request === request ? held : initial;
  if (previous !== held) setHeld(previous);
  const moved = differentComputer && !previous;
  const physical = previous
    ? owner?.clusterId === previous.cluster ? owner.roster[previous.logical] : undefined
    : botId;
  const refused = useComputerRefused(environmentId) || queryDenied(profiles.cause);
  const unsupported =
    capabilities?.goatBotProfiles === false || capabilities?.goatBotMembers === false;
  const listedBots = moved ? EMPTY_LISTED_BOTS : (bots ?? EMPTY_LISTED_BOTS);
  // Keep only the already-open conversation. The model menu also reads main,
  // but it never opts in. A new bot request has no prior settlement.
  const keepChat = botId === undefined ? options?.keepMainChat === true : !unsupported;
  const conversation = !moved && keepChat && retainedChat
    ? retainedChat : listedBots;
  const member =
    botId === undefined || unsupported
      ? null
      : (conversation.find((bot) => bot.role === "member" && bot.botId === physical) ?? null);
  return {
    member,
    directRoster: poolRoute?.owner.nodeId === environmentId
      ? { refreshing: retainedChat !== undefined, isCurrent: isRosterCurrent }
      : undefined,
    retryMember: connected && !moved && !refused && !refusal && !unsupported &&
      !profiles.isPending && (incomplete || staleResult || profiles.error != null) ? profiles.refresh : null,
    main: botRosterGroups(conversation).main,
    listedBots,
    refusedBy: refusal && (!rosterEnvironmentId || rosterEnvironmentId === refusal.environmentId || previous)
      ? (refusal.label ?? refusal.environmentId)
      : !moved && refused ? (selected?.label ?? environmentId) : null,
    missing:
      botId !== undefined &&
      member === null &&
      (unsupported ||
        (moved && environmentId !== null) ||
        (bots !== undefined && !incomplete && (!connected || (!profiles.isPending && profiles.isSuccess)))),
  };
}
