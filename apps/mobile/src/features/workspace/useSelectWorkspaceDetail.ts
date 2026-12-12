import { setFocusedEstablishmentEnvironment } from "@goat2/client-runtime/connection";
import { EnvironmentId, ThreadId } from "@goat2/contracts";
import { useNavigation } from "@react-navigation/native";
import { useEffect } from "react";
import {
  preloadConversationRouteScreen,
  type ConversationRouteName,
} from "../../deferred-route-screens";
import { prepareGoatBotConversation, startOpeningEnvironmentThread } from "../../state/threads";
import { useAdaptiveWorkspaceLayout } from "../layout/adaptive-workspace-context";
import {
  selectWorkspaceDetail,
  type WorkspaceDetail,
  type WorkspaceDetailSheet,
} from "./workspace-detail-selection";

const first = (value: string | readonly string[] | undefined) =>
  typeof value === "string" ? value : value?.[0];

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

type IdleRequest = (run: () => void, options: { readonly timeout: number }) => unknown;

const CONVERSATION_ROUTES: ReadonlyArray<ConversationRouteName> = ["Thread", "GoatBot"];
const preloadedRoutes = new Set<ConversationRouteName>();
const scheduledRoutes = new Set<ConversationRouteName>();

/**
 * Runs the conversation routes' modules in idle time, one idle job per route, so the first tap on
 * a thread or GOAT Bot row renders without evaluating them. A runtime without idle callbacks
 * loads them on the first render, as before.
 */
export function scheduleConversationRoutePreloads(
  requestIdle: IdleRequest | undefined = typeof requestIdleCallback === "function"
    ? requestIdleCallback
    : undefined,
) {
  if (requestIdle === undefined) return;
  for (const name of CONVERSATION_ROUTES) {
    if (preloadedRoutes.has(name) || scheduledRoutes.has(name)) continue;
    scheduledRoutes.add(name);
    requestIdle(
      () => {
        scheduledRoutes.delete(name);
        if (preloadedRoutes.has(name)) return;
        preloadedRoutes.add(name);
        try {
          preloadConversationRouteScreen(name);
        } catch {
          // Metro keeps a module's load error and throws it again when the route renders,
          // inside the route's error boundary; thrown here it would end the app.
        }
      },
      { timeout: 2_000 },
    );
  }
}

/** Test seam: forget which conversation routes ran or are waiting for idle time. */
export function resetConversationRoutePreloadsForTests() {
  preloadedRoutes.clear();
  scheduledRoutes.clear();
}

/**
 * Shows a page in the detail column the way selecting its list row does. Inside the workspace
 * layout this also settles its panes; outside it, the root stack's router still does the rest.
 */
export function useSelectWorkspaceDetail() {
  const navigation = useNavigation();
  const { selectDetail } = useAdaptiveWorkspaceLayout();
  // oxlint-disable-next-line goat/react-effect-budget -- Once the list that opens conversations is up, run their route modules in idle time.
  useEffect(() => {
    scheduleConversationRoutePreloads();
  }, []);
  return (
    selectDetail ??
    ((detail: WorkspaceDetail, sheet?: WorkspaceDetailSheet) => {
      startOpeningDetail(detail);
      navigation.dispatch(selectWorkspaceDetail(detail, sheet));
    })
  );
}
