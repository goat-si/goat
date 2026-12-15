import { expectedOwner, logicalBot, poolProfiles } from "./mobilePoolOwner";
import { botRoster, botRosterGroups } from "@goat2/client-runtime/goatBot";
import type { BotProfile } from "@goat2/contracts";
import { useEffect, useMemo, useRef, useState } from "react";
import { queryDenied } from "../../persistence/queryDenied";
import { useAppActive } from "../../lib/appState";
import { summarize } from "./keptSummaryStore";
import { channelEnvironment } from "../../state/channels";
import { useEnvironments } from "../../state/environments";
import { useEnvironmentQuery } from "../../state/query";
import { pickMobileGoatBotHomeEnvironment } from "./goatBotHomeMode";
import { useMobileGoatBotHomeMode } from "./useMobileGoatBotHomeMode";
import { syncMobileGoatBotMembers } from "./mobileGoatBotMembers";
import { useComputerRefused, useComputerReadable, useComputerStartingOver, useKeptRead } from "./useKeptPerComputer";
import { useKeptBotSummary, type OfflineBotSummary } from "./useOfflineBotSummary";

type SummaryRow = NonNullable<OfflineBotSummary["bots"]>["data"][number];
function summaryEntries(rows: readonly SummaryRow[]) {
  return [
    { kind: "main" as const, profile: rows.find((row) => row.role === "main") ?? null },
    ...rows
      .filter((row) => row.role === "member")
      .map((profile) => ({ kind: "member" as const, profile })),
  ];
}

function useMobileBotProfiles(botId?: string) {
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
  // A secondary forwards cards, but the Hub roster comes from a one-shot list_bots read.
  // Only reread the mounted owner key, never the secondary's ordinary roster or disk cache.
  const active = useAppActive();
  const remoteKey = list && owner && owner.nodeId !== environmentId
    ? JSON.stringify([environmentId, expectedOwner(owner)])
    : null;
  const refreshRemote = active && remoteKey && !profiles.isPending && !queryDenied(profiles.cause)
    ? profiles.refresh : null;
  // oxlint-disable-next-line goat/react-effect-budget -- Match Web poolMainBot's interval. Cancel on owner change, background or pending query.
  useEffect(() => {
    if (!refreshRemote) return;
    const timer = setInterval(refreshRemote, 60_000);
    return () => clearInterval(timer);
  }, [refreshRemote, list, remoteKey]);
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
  // A pending refresh still exposes the prior answer. Keep the chat mounted only if this
  // hook saw that exact answer settle under the same owner and it still passes the read gate.
  const [accepted, setAccepted] = useState<{
    readonly key: string;
    readonly answer: NonNullable<typeof listed>;
  } | null>(null);
  const sameAnswer = accepted !== null && accepted.key === remoteKey && accepted.answer === listed;
  const settled = profiles.successResult?.value;
  const refreshing = sameAnswer && profiles.isPending && profiles.isSuccess;
  if (remoteKey && settled && listed === settled) {
    if (!sameAnswer) setAccepted({ key: remoteKey, answer: settled });
  } else if (accepted && !refreshing) {
    setAccepted(null);
  }
  const live = (settled ?? (refreshing ? listed : null))?.bots;
  const bots = useMemo(() => {
    if (supportsProfiles === false || poolRoute === null) return undefined;
    if (!poolRoute) return listed?.bots;
    return live && listed ? poolProfiles(poolRoute, live) : undefined;
  }, [supportsProfiles, listed, live, poolRoute]);
  // A relay can return the main profile while a mapped member is still absent.
  // Only the elected owner's full set can establish that a member is missing.
  const incomplete = owner !== undefined && bots !== undefined &&
    bots.length < Object.keys(owner.roster).length;
  // A refused pairing removes the route. Keep its label for the denial only,
  // without using it as a roster or chat destination.
  const refusal = poolRoute === null
    ? home.environments.find((entry) => entry.environmentId === home.pickedEnvironmentId && entry.refused)
    : undefined;
  return {
    homeBotRef: home.botRef,
    poolRoute,
    owner,
    refusal,
    selected,
    environmentId,
    capabilities,
    connected,
    supportsMembers,
    profiles,
    kept,
    bots,
    incomplete,
    active,
    loadingHome: home.prefsLoading,
  };
}

/** Disk rows are display metadata only. Only full answers can authorize chat or management. */
export function useMobileBotRoster(options?: { readonly includeSlack?: boolean }) {
  const includeSlack = options?.includeSlack !== false;
  const {
    homeBotRef,
    poolRoute,
    owner,
    refusal,
    selected,
    environmentId,
    capabilities,
    connected,
    supportsMembers,
    profiles,
    kept,
    bots,
    incomplete,
    active,
    loadingHome,
  } = useMobileBotProfiles();
  const denied = queryDenied(profiles.cause);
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
  const groups = useMemo(() => botRosterGroups(bots ?? EMPTY_LISTED_BOTS), [bots]);
  const full = useMemo(
    () => botRoster({ supportsProfiles: supportsProfilesFlag, bots }),
    [supportsProfilesFlag, bots],
  );
  const display = useMemo(
    () =>
      summary?.bots
        ? { summary, bots: summaryEntries(summary.bots.data) }
        : { summary: null, bots: summary === undefined || loadingHome ? [] : full },
    [summary, loadingHome, full],
  );
  const readable = useComputerReadable(environmentId, false, owner);
  const restarting = useComputerStartingOver(
    profiles.error != null ? environmentId : null,
    owner,
  );
  const retried = useRef<string | null>(null);
  const retryKey = environmentId === null ? null :
    JSON.stringify([environmentId, owner ? expectedOwner(owner) : null]);
  const retry =
    (readable || restarting) && !denied && (profiles.error !== null || incomplete) && !profiles.isPending
      ? profiles.refresh
      : null;
  const settled = profiles.successResult !== null && !incomplete;
  // A previous Hub's answer may be entirely filtered out on cutover. Never
  // schedule work for the new owner on the strength of those unrelated rows.
  const automaticRetry = incomplete && !groups.main ? null : retry;
  // oxlint-disable-next-line goat/react-effect-budget -- Retry an incomplete or failed read once per active Home and revision. Cancel on background, unmount or refusal.
  useEffect(() => {
    if (!active || !connected || settled) {
      retried.current = null;
      return;
    }
    if (!automaticRetry || !retryKey || retried.current === retryKey) return;
    const timer = setTimeout(() => {
      retried.current = retryKey;
      automaticRetry();
    }, 2_000);
    return () => clearTimeout(timer);
  }, [active, connected, retryKey, automaticRetry, settled]);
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
    homeBotRef,
    poolRoute,
    // The read-only panel can paint warm profiles before its separate ask summary arrives.
    offlineRows,
    restoring: summary === undefined || loadingHome,
    // Fleet presence is independent of the selected Home and its owner-bound read.
    waitingForRoster: !refusal && !denied &&
      (incomplete || poolRoute === null || (profiles.isPending && !summary?.bots && bots === undefined)),
    readable,
    groups,
    supportsMembers,
    supportsTemplates: capabilities?.goatBotTemplates === true,
    supportsPackages: capabilities?.goatBotPackages === true,
    /** No computer, or none of its capabilities read yet: not taken as an older server. */
    membersUnknown: capabilities === undefined,
    connected,
    connecting: selected?.connecting === true,
    computerLabel: selected?.label ?? null,
    environmentId,
    slackEnabled:
      includeSlack && readable && slack.data?.some((connection) => connection.enabled) === true,
    error: profiles.isPending ? null : profiles.error,
    canRetryBots: retry !== null,
    /** Every bot the list holds, hidden and deleted included; null before it has answered. */
    listedBots: bots ?? null,
    /** Reads the bot list again; null while a read is under way or none has answered yet. */
    refreshBots: profiles.data !== null && !profiles.isPending ? profiles.refresh : null,
    /** Reads the bot list again after it failed; always offered beside its error. */
    retryBots: profiles.refresh,
  };
}

const EMPTY_LISTED_BOTS: ReadonlyArray<BotProfile> = [];

/**
 * The member bot a GoatBot screen names, deleted ones included; null for main. Also the main
 * bot's profile, which names the main chat, and the computer's listed bots for `@` tagging.
 * Reads the roster's own query. A named member the roster does not know is reported missing only
 * once the roster has answered, so it never falls back to main.
 */
export function useMobileGoatBotMember(botId: string | undefined, rosterEnvironmentId?: string) {
  const { selected, environmentId, capabilities, profiles, bots, connected, poolRoute, refusal, incomplete } = useMobileBotProfiles(botId);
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
  const member =
    botId === undefined || unsupported
      ? null
      : (listedBots.find((bot) => bot.role === "member" && bot.botId === physical) ?? null);
  return {
    member,
    retryMember: connected && !moved && !refused && !refusal && !unsupported &&
      !profiles.isPending && (incomplete || profiles.error != null) ? profiles.refresh : null,
    main: botRosterGroups(listedBots).main,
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
