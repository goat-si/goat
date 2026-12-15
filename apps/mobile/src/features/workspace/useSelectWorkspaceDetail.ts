import { setFocusedEstablishmentEnvironment } from "@goat2/client-runtime/connection";
import { EnvironmentId, ThreadId } from "@goat2/contracts";
import { useNavigation } from "@react-navigation/native";
import { useEffect } from "react";
import { environmentCatalog } from "../../connection/catalog";
import {
  preloadConversationRouteScreen,
  type ConversationRouteName,
} from "../../deferred-route-screens";
import { appAtomRegistry } from "../../state/atom-registry";
import {
  expectedPoolOwner,
  mobileGoatBotHomeEnvironmentIdAtom,
  mobileGoatBotPoolRouteAtom,
  type MobilePoolRoute,
} from "../../state/goatBotHomeEnvironment";
import {
  isEnvironmentConnectionRefused,
  prepareGoatBotConversation,
  startOpeningEnvironmentThread,
} from "../../state/threads";
import { useAdaptiveWorkspaceLayout } from "../layout/adaptive-workspace-context";
import {
  noteCommittedDetailPrep,
  registerWorkspaceDetailPreloader,
  selectWorkspaceDetail,
  workspaceDetailSignature,
  type WorkspaceDetail,
  type WorkspaceDetailSheet,
} from "./workspace-detail-selection";

const first = (value: string | readonly string[] | undefined) =>
  typeof value === "string" ? value : value?.[0];

function poolRouteKeyOf(route: MobilePoolRoute | null | undefined): string {
  if (route === undefined) return "legacy";
  if (route === null) return "waiting";
  return JSON.stringify([route.sourceId, route.environmentId, expectedPoolOwner(route.owner)]);
}

export interface WorkspaceDetailTapSnapshot {
  readonly homeEnvironmentId: EnvironmentId | null;
  readonly poolRouteKey: string;
  readonly explicitRosterEnvironmentId: string | null;
  readonly threadEnvironmentId: string | null;
}

/**
 * Captures the resolved target identity at tap time (including normal main/member taps without
 * `rosterEnvironmentId`) so delayed navigation can verify the target has not drifted or been refused.
 */
export function captureWorkspaceDetailTapSnapshot(
  detail: WorkspaceDetail,
): WorkspaceDetailTapSnapshot {
  if (detail.name === "GoatBot") {
    const params = detail.params as
      | { readonly rosterEnvironmentId?: string }
      | undefined;
    return {
      homeEnvironmentId: appAtomRegistry.get(mobileGoatBotHomeEnvironmentIdAtom),
      poolRouteKey: poolRouteKeyOf(appAtomRegistry.get(mobileGoatBotPoolRouteAtom)),
      explicitRosterEnvironmentId: params?.rosterEnvironmentId ?? null,
      threadEnvironmentId: null,
    };
  }
  if (detail.name === "Thread") {
    return {
      homeEnvironmentId: null,
      poolRouteKey: "thread",
      explicitRosterEnvironmentId: null,
      threadEnvironmentId: first(detail.params?.environmentId) ?? null,
    };
  }
  return {
    homeEnvironmentId: null,
    poolRouteKey: "other",
    explicitRosterEnvironmentId: null,
    threadEnvironmentId: null,
  };
}

/** Revalidates a tap's resolved destination immediately before delayed navigation executes. */
export function isWorkspaceDetailTapStillValid(
  detail: WorkspaceDetail,
  snapshot: WorkspaceDetailTapSnapshot,
): boolean {
  const catalog = appAtomRegistry.get(environmentCatalog.catalogValueAtom);
  if (detail.name === "Thread") {
    const env = snapshot.threadEnvironmentId;
    if (!env) return true;
    const envId = EnvironmentId.make(env);
    if (catalog.isReady && !catalog.entries.has(envId)) return false;
    return !isEnvironmentConnectionRefused(envId);
  }
  if (detail.name !== "GoatBot") return true;
  const nowPoolRoute = appAtomRegistry.get(mobileGoatBotPoolRouteAtom);
  const nowPoolKey = poolRouteKeyOf(nowPoolRoute);
  const nowHome = appAtomRegistry.get(mobileGoatBotHomeEnvironmentIdAtom);
  if (snapshot.explicitRosterEnvironmentId !== null) {
    const envId = EnvironmentId.make(snapshot.explicitRosterEnvironmentId);
    if (catalog.isReady && !catalog.entries.has(envId)) return false;
    if (isEnvironmentConnectionRefused(envId)) return false;
    if (nowPoolRoute !== undefined && (nowPoolRoute === null || nowPoolRoute.environmentId !== envId)) {
      return false;
    }
    return true;
  }
  // Normal taps without rosterEnvironmentId must not silently open a drifted computer or refused Pool route.
  if (nowPoolKey !== snapshot.poolRouteKey || nowHome !== snapshot.homeEnvironmentId) {
    return false;
  }
  if (nowHome !== null && isEnvironmentConnectionRefused(nowHome)) return false;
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

if (typeof registerWorkspaceDetailPreloader === "function") {
  registerWorkspaceDetailPreloader(startOpeningDetail);
}

type IdleRequest = (run: () => void) => unknown;

const CONVERSATION_ROUTES: ReadonlyArray<ConversationRouteName> = ["Thread", "GoatBot"];
const preloadedRoutes = new Set<ConversationRouteName>();
const scheduledRoutes = new Set<ConversationRouteName>();
let preferBot = false;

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
    requestIdle(() => {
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
  }
}

/** Test seam: forget which conversation routes ran or are waiting for idle time. */
export function resetConversationRoutePreloadsForTests() {
  preloadedRoutes.clear();
  scheduledRoutes.clear();
  preferBot = false;
}

/**
 * Shows a page in the detail column the way selecting its list row does. Inside the workspace
 * layout this also settles its panes; outside it, the root stack's router still does the rest.
 */
export function useSelectWorkspaceDetail(preferred?: ConversationRouteName) {
  const navigation = useNavigation();
  const { selectDetail } = useAdaptiveWorkspaceLayout();
  // oxlint-disable-next-line goat/react-effect-budget -- Once the list that opens conversations is up, run their route modules in idle time.
  useEffect(() => {
    scheduleConversationRoutePreloads(undefined, preferred);
  }, [preferred]);
  return (
    selectDetail ??
    ((detail: WorkspaceDetail, sheet?: WorkspaceDetailSheet) => {
      if (typeof noteCommittedDetailPrep === "function" && typeof workspaceDetailSignature === "function") {
        noteCommittedDetailPrep(workspaceDetailSignature(detail));
      }
      startOpeningDetail(detail);
      navigation.dispatch(selectWorkspaceDetail(detail, sheet));
    })
  );
}
