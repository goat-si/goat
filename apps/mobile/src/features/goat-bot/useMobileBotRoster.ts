import { botRoster, botRosterGroups } from "@goat2/client-runtime/goatBot";
import type { BotProfile } from "@goat2/contracts";
import { useEffect, useRef } from "react";
import { queryDenied } from "../../persistence/queryDenied";
import { useAppActive } from "../../lib/appState";
import { summarize } from "./keptSummaryStore";
import { channelEnvironment } from "../../state/channels";
import { useEnvironments } from "../../state/environments";
import { useEnvironmentQuery } from "../../state/query";
import { pickMobileGoatBotHomeEnvironment } from "./goatBotHomeMode";
import { useMobileGoatBotHomeMode } from "./useMobileGoatBotHomeMode";
import { syncMobileGoatBotMembers } from "./mobileGoatBotMembers";
import { useComputerReadable, useComputerStartingOver, useKeptRead } from "./useKeptPerComputer";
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
  const selected =
    home.loaded === false
      ? null
      : (pickMobileGoatBotHomeEnvironment(
          home.environments,
          home.botRef,
          home.pickedEnvironmentId,
        ) ??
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
  const profiles = useEnvironmentQuery(
    environmentId !== null &&
      connected &&
      supportsProfiles !== false &&
      (supportsProfiles === true || (botId !== undefined && supportsMembers))
      ? channelEnvironment.listBots({
          environmentId,
          input: supportsMembers ? { includeDeleted: true } : {},
        })
      : null,
  );
  const { data: listed, display: kept } = useKeptRead("bots", environmentId, profiles, !connected);
  const bots = supportsProfiles === false ? undefined : listed?.bots;
  return {
    selected,
    environmentId,
    capabilities,
    connected,
    supportsMembers,
    profiles,
    kept,
    bots,
    loadingHome: home.prefsLoading,
  };
}

/** Disk rows are display metadata only. Only full answers can authorize chat or management. */
export function useMobileBotRoster() {
  const {
    selected,
    environmentId,
    capabilities,
    connected,
    supportsMembers,
    profiles,
    kept,
    bots,
    loadingHome,
  } = useMobileBotProfiles();
  const denied = queryDenied(profiles.cause);
  const restored = useKeptBotSummary(
    environmentId,
    environmentId !== null &&
      bots === undefined &&
      capabilities?.goatBotProfiles !== false &&
      kept === null &&
      !denied,
    true,
  );
  const summary: OfflineBotSummary | null | undefined =
    kept && environmentId && capabilities?.goatBotProfiles !== false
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
      : restored;
  const full = botRoster({ supportsProfiles: capabilities?.goatBotProfiles !== false, bots });
  const display = summary?.bots
    ? { summary, bots: summaryEntries(summary.bots.data) }
    : { summary: null, bots: summary === undefined || loadingHome ? [] : full };
  const readable = useComputerReadable(environmentId);
  const restarting = useComputerStartingOver(profiles.error != null ? environmentId : null);
  const active = useAppActive();
  const retried = useRef<string | null>(null);
  const retry =
    (readable || restarting) && !denied && profiles.error !== null && !profiles.isPending
      ? profiles.refresh
      : null;
  const settled = profiles.successResult !== null;
  // oxlint-disable-next-line goat/react-effect-budget -- One retry per active Home after a transport failure. Cancel on background, unmount or refusal.
  useEffect(() => {
    if (!active || !connected || settled) {
      retried.current = null;
      return;
    }
    if (!retry || !environmentId || retried.current === environmentId) return;
    const timer = setTimeout(() => {
      retried.current = environmentId;
      retry();
    }, 2_000);
    return () => clearTimeout(timer);
  }, [active, connected, environmentId, retry, settled]);
  // oxlint-disable-next-line goat/react-effect-budget -- Keep the environment's send queue to the members the roster lists as active.
  useEffect(() => {
    if (environmentId !== null && supportsMembers && bots !== undefined)
      syncMobileGoatBotMembers(environmentId, bots);
  }, [environmentId, supportsMembers, bots]);
  const slack = useEnvironmentQuery(
    environmentId !== null && connected && capabilities?.slackChannel === true
      ? channelEnvironment.slackSettings({ environmentId, input: {} })
      : null,
  );
  return {
    ...display,
    // The read-only panel can paint warm profiles before its separate ask summary arrives.
    offlineRows:
      !connected && bots !== undefined ? full.flatMap((row) => row.profile ?? []) : undefined,
    restoring: summary === undefined || loadingHome,
    readable,
    groups: botRosterGroups(bots ?? []),
    supportsMembers,
    supportsTemplates: capabilities?.goatBotTemplates === true,
    supportsPackages: capabilities?.goatBotPackages === true,
    /** No computer, or none of its capabilities read yet: not taken as an older server. */
    membersUnknown: capabilities === undefined,
    connected,
    connecting: selected?.connecting === true,
    computerLabel: selected?.label ?? null,
    environmentId,
    slackEnabled: readable && slack.data?.some((connection) => connection.enabled) === true,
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
  const { environmentId, capabilities, profiles, bots, connected } = useMobileBotProfiles(botId);
  const moved = rosterEnvironmentId !== undefined && rosterEnvironmentId !== environmentId;
  const unsupported =
    capabilities?.goatBotProfiles === false || capabilities?.goatBotMembers === false;
  const listedBots = moved ? EMPTY_LISTED_BOTS : (bots ?? EMPTY_LISTED_BOTS);
  const member =
    botId === undefined || unsupported
      ? null
      : (listedBots.find((bot) => bot.role === "member" && bot.botId === botId) ?? null);
  return {
    member,
    main: botRosterGroups(listedBots).main,
    listedBots,
    missing:
      botId !== undefined &&
      member === null &&
      (unsupported ||
        (moved && environmentId !== null) ||
        (bots !== undefined && (!connected || (!profiles.isPending && profiles.isSuccess)))),
  };
}
