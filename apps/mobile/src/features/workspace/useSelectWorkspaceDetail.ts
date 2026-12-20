import { setFocusedEstablishmentEnvironment } from "@goat2/client-runtime/connection";
import { EnvironmentId, ThreadId } from "@goat2/contracts";
import { useNavigation } from "@react-navigation/native";
import { useEffect } from "react";
import {
  holdRoutePreloads,
  parkWhileRoutePreloadsHeld,
  preloadConversationRouteScreen,
  type ConversationRouteName,
} from "../../deferred-route-screens";
import type { MobilePoolRoute } from "../../state/goatBotHomeEnvironment";
import type { ResolvedGoatBotTarget } from "../../state/prepare-conversation";
import {
  isEnvironmentConnectionRefused,
  prepareGoatBotConversation,
  readPassiveGoatBotTargetContext,
  resolvePassiveBotTarget,
  startOpeningEnvironmentThread,
} from "../../state/threads";
import { useAdaptiveWorkspaceLayout } from "../layout/adaptive-workspace-context";
import {
  noteCommittedDetailPrep,
  registerWorkspaceDetailPreloader,
  selectWorkspaceDetail,
  workspaceDetailPrepKey,
  type WorkspaceDetail,
  type WorkspaceDetailSheet,
} from "./workspace-detail-selection";

const first = (value: string | readonly string[] | undefined) =>
  typeof value === "string" ? value : value?.[0];

function poolRouteKeyOf(route: MobilePoolRoute | null | undefined): string {
  if (route === undefined) return "legacy";
  if (route === null) return "waiting";
  const { clusterId, generation, rosterRevision, nodeId } = route.owner;
  return JSON.stringify([route.sourceId, route.environmentId, clusterId, generation, rosterRevision, nodeId]);
}

export interface WorkspaceDetailTapSnapshot {
  readonly homeEnvironmentId: EnvironmentId | null;
  readonly poolRouteKey: string;
  readonly explicitRosterEnvironmentId: string | null;
  readonly resolvedTarget: ResolvedGoatBotTarget;
  readonly threadEnvironmentId: string | null;
}

/**
 * Captures the resolved target identity at tap time (including normal main/member taps without
 * `rosterEnvironmentId`, multi-chat/task routes, and cross-computer member destinations) so delayed
 * navigation can re-resolve against the current roster projection and abort on owner/remap/refusal.
 */
export function captureWorkspaceDetailTapSnapshot(
  detail: WorkspaceDetail,
): WorkspaceDetailTapSnapshot {
  if (detail.name === "GoatBot") {
    const params = detail.params as
      | { readonly taskId?: string; readonly botId?: string; readonly rosterEnvironmentId?: string }
      | undefined;
    const context = readPassiveGoatBotTargetContext();
    return {
      homeEnvironmentId: context.homeEnvironmentId,
      poolRouteKey: poolRouteKeyOf(context.poolRoute),
      explicitRosterEnvironmentId: params?.rosterEnvironmentId ?? null,
      resolvedTarget: resolvePassiveBotTarget(params),
      threadEnvironmentId: null,
    };
  }
  if (detail.name === "Thread") {
    return {
      homeEnvironmentId: null,
      poolRouteKey: "thread",
      explicitRosterEnvironmentId: null,
      resolvedTarget: { kind: "unresolved" },
      threadEnvironmentId: first(detail.params?.environmentId) ?? null,
    };
  }
  return {
    homeEnvironmentId: null,
    poolRouteKey: "other",
    explicitRosterEnvironmentId: null,
    resolvedTarget: { kind: "unresolved" },
    threadEnvironmentId: null,
  };
}

/** Revalidates a tap's resolved destination against the current roster projection immediately before delayed navigation executes. */
export function isWorkspaceDetailTapStillValid(
  detail: WorkspaceDetail,
  snapshot: WorkspaceDetailTapSnapshot,
): boolean {
  if (detail.name === "PullRequest") return true;
  const params =
    detail.name === "GoatBot"
      ? (detail.params as
          | { readonly taskId?: string; readonly botId?: string; readonly rosterEnvironmentId?: string }
          | undefined)
      : undefined;
  const isMainBotTap =
    detail.name === "GoatBot" &&
    params?.botId === undefined &&
    params?.taskId === undefined &&
    params?.rosterEnvironmentId === undefined;
  if (snapshot.resolvedTarget.kind === "blocked" && !isMainBotTap) return false;
  const context = readPassiveGoatBotTargetContext();
  const catalog = context.catalog;
  if (detail.name === "Thread") {
    const env = snapshot.threadEnvironmentId;
    if (!env) return true;
    const envId = EnvironmentId.make(env);
    if (catalog !== null && catalog.isReady && !catalog.entries.has(envId)) return false;
    return !isEnvironmentConnectionRefused(envId);
  }
  const nowPoolRoute = context.poolRoute;
  const nowPoolKey = poolRouteKeyOf(nowPoolRoute);
  const nowHome = context.homeEnvironmentId;
  // Both explicit roster taps and normal taps must abort if home computer or Pool owner drifted.
  if (nowPoolKey !== snapshot.poolRouteKey || nowHome !== snapshot.homeEnvironmentId) {
    return false;
  }
  const nowTarget: ResolvedGoatBotTarget = resolvePassiveBotTarget(params);
  // The main GOAT Bot tile stays pressable while offline/reconnecting/refused/unconfigured so
  // GoatBotScreen can render its availability & recovery UI instead of stranding split view on
  // WorkspaceEmptyDetail. Still abort if home/pool drifted or if a blocked tap morphed into a
  // live target while deferred.
  if (isMainBotTap && snapshot.resolvedTarget.kind === "blocked") {
    return nowTarget.kind === "blocked";
  }
  if (!context.poolRouteLive) {
    return (
      isMainBotTap &&
      snapshot.resolvedTarget.kind === "unresolved" &&
      nowTarget.kind === "unresolved"
    );
  }
  if (snapshot.explicitRosterEnvironmentId !== null) {
    const envId = EnvironmentId.make(snapshot.explicitRosterEnvironmentId);
    if (catalog !== null && catalog.isReady && !catalog.entries.has(envId)) return false;
    if (isEnvironmentConnectionRefused(envId)) return false;
    if (nowPoolRoute !== undefined && (nowPoolRoute === null || nowPoolRoute.environmentId !== envId)) {
      return false;
    }
  }
  if (nowHome !== null && isEnvironmentConnectionRefused(nowHome)) {
    return (
      isMainBotTap &&
      snapshot.resolvedTarget.kind === "unresolved" &&
      nowTarget.kind === "unresolved"
    );
  }
  if (nowTarget.kind === "blocked") return false;
  if (snapshot.resolvedTarget.kind === "resolved") {
    if (nowTarget.kind !== "resolved") return false;
    if (
      nowTarget.environmentId !== snapshot.resolvedTarget.environmentId ||
      nowTarget.threadId !== snapshot.resolvedTarget.threadId
    ) {
      return false;
    }
    if (catalog !== null && catalog.isReady && !catalog.entries.has(nowTarget.environmentId)) {
      return false;
    }
    if (isEnvironmentConnectionRefused(nowTarget.environmentId)) return false;
  } else if (nowTarget.kind === "resolved") {
    if (catalog !== null && catalog.isReady && !catalog.entries.has(nowTarget.environmentId)) {
      return false;
    }
    if (isEnvironmentConnectionRefused(nowTarget.environmentId)) return false;
  }
  return true;
}

/**
 * Starts loading a selected thread or GOAT Bot conversation before navigation commits; see
 * `prepareConversation`.
 */
export function startOpeningDetail(detail: WorkspaceDetail) {
  if (detail.name === "GoatBot") {
    prepareGoatBotConversation(detail.params);
    return;
  }
  if (detail.name !== "Thread") return;
  const environmentId = first(detail.params?.environmentId);
  const threadId = first(detail.params?.threadId);
  if (environmentId && threadId) {
    const envId = EnvironmentId.make(environmentId);
    setFocusedEstablishmentEnvironment(envId);
    startOpeningEnvironmentThread(envId, ThreadId.make(threadId));
  }
}

registerWorkspaceDetailPreloader(startOpeningDetail);

type IdleRequest = (run: () => void) => unknown;

const CONVERSATION_ROUTES: ReadonlyArray<ConversationRouteName> = ["Thread", "GoatBot"];
const preloadedRoutes = new Set<ConversationRouteName>();
const scheduledRoutes = new Set<ConversationRouteName>();
let preferBot = false;

// Other components (notably the persistent dock) can schedule both imports before
// the Bots tab mounts. Park only the speculative work. Navigation never waits here. The hold is
// shared with the detail route warmups and with a Bot chat whose history is still arriving.
export function holdConversationRoutePreloads() {
  return holdRoutePreloads();
}

/**
 * Runs the conversation routes' modules in idle time, one idle job per route, so the first tap on
 * a thread or GOAT Bot row renders without evaluating them. A runtime without idle callbacks
 * (null) loads them on the first render, as before. No deadline: a cold start busy past its
 * first frames is not held up by them.
 */
export function scheduleConversationRoutePreloads(
  requestIdle: IdleRequest | null = typeof requestIdleCallback === "function"
    ? (run) => requestIdleCallback(run)
    : null,
  preferred?: ConversationRouteName,
) {
  if (requestIdle === null) return;
  // A parent may already have enqueued both routes. Reorder the work, not the idle callbacks.
  if (preferred === "GoatBot") preferBot = true;
  for (const name of CONVERSATION_ROUTES) {
    if (preloadedRoutes.has(name) || scheduledRoutes.has(name)) continue;
    scheduledRoutes.add(name);
    const schedule = () => requestIdle(() => {
      if (parkWhileRoutePreloadsHeld(schedule)) return;
      const next = preferBot && scheduledRoutes.has("GoatBot")
        ? "GoatBot" : scheduledRoutes.values().next().value;
      if (!next) return;
      scheduledRoutes.delete(next);
      preloadedRoutes.add(next);
      try {
        preloadConversationRouteScreen(next);
      } catch {
        // Metro keeps a module's load error and throws it again when the route renders,
        // inside the route's error boundary; thrown here it would end the app.
      }
    });
    if (!parkWhileRoutePreloadsHeld(schedule)) schedule();
  }
}

/**
 * Test seam: forget which conversation routes ran or are waiting for idle time. Holds are shared;
 * `resetDetailRoutePreloadsForTests` clears them.
 */
export function resetConversationRoutePreloadsForTests() {
  preloadedRoutes.clear();
  scheduledRoutes.clear();
  preferBot = false;
}

/**
 * Shows a page in the detail column the way selecting its list row does. Inside the workspace
 * layout this also settles its panes; outside it, the root stack's router still does the rest.
 */
export function useSelectWorkspaceDetail(preferred?: ConversationRouteName, waitingForRoster = false) {
  const navigation = useNavigation();
  const { selectDetail } = useAdaptiveWorkspaceLayout();
  // oxlint-disable-next-line goat/react-effect-budget -- Once the list that opens conversations is up, run their route modules in idle time.
  useEffect(() => {
    const release = waitingForRoster ? holdConversationRoutePreloads() : undefined;
    scheduleConversationRoutePreloads(undefined, preferred);
    return release;
  }, [preferred, waitingForRoster]);
  return (
    selectDetail ??
    ((detail: WorkspaceDetail, sheet?: WorkspaceDetailSheet) => {
      noteCommittedDetailPrep(workspaceDetailPrepKey(detail));
      startOpeningDetail(detail);
      navigation.dispatch(selectWorkspaceDetail(detail, sheet));
    })
  );
}
