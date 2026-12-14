import { isSchemeOnlyUrl } from "@goat2/client/mobile-app-identity";
import { isBlockedExternalApprovalDeepLink } from "@goat2/shared/qrApproval";
import type { NavigationState, PartialState } from "@react-navigation/native";

/**
 * The Expo dev client launches the app via
 * <scheme>://expo-development-client/?url=<packager> — that URL addresses
 * the launcher, not app navigation. Without this filter it falls through
 * to the NotFound wildcard route on every dev launch.
 */
const BLOCKED_APPROVAL_LINK_PATH =
  /^[a-z][\w+.-]*:\/*(?:[^/?#]*\/--\/)?(?:approve|mesh-join|web-login)(?:[/?#]|$)/i;

/**
 * The OAuth return (`<scheme>://oauth/callback?state=&handoff=`) belongs to the auth session that opened the system
 * browser (mobileOAuth.openSystemAuthBrowser). Android Custom Tabs hand it to the app as an ordinary deep link, so
 * without this filter React Navigation also routed it and pushed the NotFound screen over the sign-in card.
 */
const OAUTH_CALLBACK_LINK_PATH =
  /^[a-z][\w+.-]*:\/*(?:[^/?#]*\/--\/)?oauth\/(?:connector-)?callback\/?(?:[?#]|$)/i;

export function shouldHandleAppLink(url: string, cloudConfigured: boolean): boolean {
  if (
    isBlockedExternalApprovalDeepLink(url) ||
    BLOCKED_APPROVAL_LINK_PATH.test(url.trim()) ||
    OAUTH_CALLBACK_LINK_PATH.test(url.trim())
  ) {
    return false;
  }
  return (
    !url.includes("expo-development-client") &&
    !url.includes("://expo-sharing") &&
    !isSchemeOnlyUrl(url) &&
    (cloudConfigured || !CLOUD_ONLY_LINK_PATH.test(url.split(/[?#]/)[0] ?? ""))
  );
}

/**
 * Screens that only exist with GOAT Connect configured. A build without it has
 * no entry points to them, so a link must not open one empty. Anchored to the
 * app-relative path (after `exp://host/--/` in Expo Go) so a file route whose
 * path merely ends in one of these names still opens.
 */
const CLOUD_ONLY_LINK_PATH =
  /^[a-z][\w+.-]*:\/*(?:[^/]*\/--\/)?(?:connect-onboarding|settings\/(?:auth|waitlist))\/*$/i;

export const WORKSPACE_TAB_LINK_PATHS = ["bots", "threads", "inbox", "library"] as const;
export type WorkspaceTabLinkTarget = (typeof WORKSPACE_TAB_LINK_PATHS)[number];

export function parseWorkspaceTabLinkPath(path: string): WorkspaceTabLinkTarget | null {
  const normalized = path
    .split(/[?#]/)[0]
    ?.replace(/^\/+|\/+$/g, "")
    .toLowerCase();
  if (
    normalized === "bots" ||
    normalized === "threads" ||
    normalized === "inbox" ||
    normalized === "library"
  ) {
    return normalized;
  }
  return null;
}

/**
 * `threads/:environmentId/:threadId` with a part missing (`threads/env-1`, `threads//thread-1`).
 * Both thread params are optional so `threads` alone stays a tab link, which lets such a link
 * match `Thread` and open a thread screen with nothing to load.
 */
export function isIncompleteThreadLinkPath(path: string): boolean {
  const segments = (path.split(/[?#]/)[0] ?? "").replace(/^\/+|\/+$/g, "").split("/");
  if (segments[0]?.toLowerCase() !== "threads" || segments.length < 2) return false;
  return segments.length === 2 || segments[1] === "" || segments[2] === "";
}

/**
 * Map top-level tab deep links (`goat2://inbox`, `goat2-dev://threads`, `bots`, `library`)
 * to `Home` with the requested workspace tab instead of falling through to `NotFound` (404)
 * or matching `Thread` with empty optional params. An incomplete thread link lands on Threads.
 */
export function restoreWorkspaceTabLinkState(
  state: PartialState<NavigationState> | undefined,
  path: string,
): PartialState<NavigationState> | undefined {
  const tab =
    parseWorkspaceTabLinkPath(path) ?? (isIncompleteThreadLinkPath(path) ? "threads" : null);
  if (!tab) return state;
  return {
    index: 0,
    routes: [{ name: "Home", params: { tab } }],
  };
}

/**
 * On warm links to a top-level workspace tab (`Home` with `params.tab`), reset to the existing
 * root `Home` route (preserving its key so it doesn't remount) instead of letting `StackRouter`
 * push a duplicate `Home` route on top of `Settings` or `Thread`.
 */
export function workspaceTabLinkAction(
  link: LinkState | undefined,
  current: NavigationState | undefined,
) {
  if (!current || !link || link.routes.length !== 1) return undefined;
  const [target] = link.routes;
  if (!target || target.name !== "Home" || target.state) return undefined;
  const rawTab = (target.params as { readonly tab?: unknown } | undefined)?.tab;
  const tab = typeof rawTab === "string" ? parseWorkspaceTabLinkPath(rawTab) : null;
  if (!tab) return undefined;
  const existingHome = current.routes.find((route) => route.name === "Home");
  const homeRoute = existingHome
    ? { ...existingHome, params: { ...(existingHome.params as object | undefined), tab } }
    : { name: "Home", params: { tab } };
  return {
    type: "RESET" as const,
    payload: { ...current, index: 0, routes: [homeRoute] },
    target: current.key,
  };
}

/** Keep the published draft URLs while using the root thread screen. */
export function restoreDraftLinkState(
  state: PartialState<NavigationState> | undefined,
  path: string,
) {
  const pathname = path.split("?")[0]?.replace(/^\/+|\/+$/g, "");
  if (!state || !pathname || !/^new\/draft(?:\/|$)/.test(pathname)) return state;
  const target = state.routes.at(-1);
  if (!target) return state;
  // The draft screen checks out its branch on mount; the checkout comes from the draft, not the link.
  const {
    branch: _branch,
    worktreePath: _worktreePath,
    ...draft
  } = (target.params ?? {}) as {
    readonly [param: string]: unknown;
  };
  const routes = state.routes.slice(0, -1);
  routes.push({ name: "Thread", params: { draft } });
  if (pathname !== "new/draft") routes.push(target);
  return { ...state, index: routes.length - 1, routes };
}

type LinkState = PartialState<NavigationState>;
type LinkRoute = LinkState["routes"][number];

export function withoutPairingTarget(state: LinkState | undefined): LinkState | undefined {
  if (!state) return state;
  return {
    ...state,
    routes: state.routes.map((route) => {
      const nested = isLinkState(route.state) ? withoutPairingTarget(route.state) : route.state;
      if (!["Pair", "ConnectionsNew", "SettingsEnvironmentNew"].includes(route.name))
        return nested === route.state ? route : { ...route, state: nested };
      const {
        routeFor: _routeFor,
        preferRoute: _preferRoute,
        intent: _intent,
        replaceEnvironmentId: _replace,
        ...params
      } = (route.params ?? {}) as Record<string, unknown>;
      return { ...route, state: nested, params: { ...params, intent: "add-server" } };
    }),
  };
}

function isLinkState(value: unknown): value is LinkState {
  return typeof value === "object" && value !== null && Array.isArray((value as LinkState).routes);
}

/** The first route named one of `names`, at any nesting depth of a parsed link. */
export function findLinkedRoute(
  state: LinkState | undefined,
  names: ReadonlyArray<string>,
): LinkRoute | undefined {
  for (const route of state?.routes ?? []) {
    if (names.includes(route.name)) return route;
    const nested = isLinkState(route.state) ? findLinkedRoute(route.state, names) : undefined;
    if (nested) return nested;
  }
  return undefined;
}

let pairingFormLinkDelivery = 0;

export function pairingFormLinkAction(
  link: LinkState | undefined,
  current: NavigationState | undefined,
) {
  const names = ["Pair", "ConnectionsNew", "SettingsEnvironmentNew"];
  const linked = findLinkedRoute(withoutPairingTarget(link), names);
  const open = current?.routes[current.index];
  if (!linked || !current || !open || !names.includes(open.name)) return undefined;
  pairingFormLinkDelivery += 1;
  return {
    type: "REPLACE_PARAMS" as const,
    payload: {
      params: {
        ...(linked.params ?? {}),
        linkDelivery: String(pairingFormLinkDelivery),
      },
    },
    source: open.key,
    target: current.key,
  };
}
