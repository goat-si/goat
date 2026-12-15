import type {
  NavigationAction,
  ParamListBase,
  PartialState,
  NavigationState,
  Router,
  StackNavigationState,
} from "@react-navigation/native";
import { parseWorkspaceTabLinkPath } from "../../lib/appLinking";
import { workspaceRoutesOf } from "../layout/workspace-overlay-routes";
import { beginWorkspaceTabSelection, sameRootStackRoutes } from "./workspace-tab-switch";
import { workspaceTabOf, type WorkspaceTab } from "./workspace-tabs-state";

type RootParams = ReactNavigation.RootParamList;

/** A page the workspace's detail column shows on its own: what a list row selects. */
export type WorkspaceDetail =
  | { readonly name: "GoatBot"; readonly params: RootParams["GoatBot"] }
  | { readonly name: "Thread"; readonly params: RootParams["Thread"] }
  | { readonly name: "PullRequest"; readonly params: RootParams["PullRequest"] };

/** Android opens the reviewers sheet over the pull request in the same step. */
export type WorkspaceDetailSheet = {
  readonly name: "PullRequestReviewers";
  readonly params: RootParams["PullRequestReviewers"];
};

const SELECT_WORKSPACE_DETAIL = "SELECT_WORKSPACE_DETAIL";

export interface SelectWorkspaceDetailAction {
  readonly type: typeof SELECT_WORKSPACE_DETAIL;
  readonly payload: {
    readonly detail: WorkspaceDetail;
    readonly sheet?: WorkspaceDetailSheet;
    readonly source?: "link";
  };
}

/**
 * Shows `detail` as the workspace's only page, the way selecting a list row does. Drilling in
 * from a page pushes instead.
 */
export function selectWorkspaceDetail(
  detail: WorkspaceDetail,
  sheet?: WorkspaceDetailSheet,
  source?: "link",
): SelectWorkspaceDetailAction {
  return {
    type: SELECT_WORKSPACE_DETAIL,
    payload: {
      detail,
      ...(sheet ? { sheet } : {}),
      ...(source ? { source } : {}),
    },
  };
}

const IDENTITY = {
  GoatBot: ["taskId", "botId", "rosterEnvironmentId"],
  Thread: ["environmentId", "threadId"],
  PullRequest: ["environmentId", "projectId", "repository", "number", "host"],
} as const;

type RouteLike = { readonly name: string; readonly key?: string; readonly params?: object };

function showsDetail(route: RouteLike, detail: WorkspaceDetail) {
  if (route.name !== detail.name) return false;
  const current = route.params as Readonly<Record<string, unknown>> | undefined;
  const target = detail.params as Readonly<Record<string, unknown>> | undefined;
  return IDENTITY[detail.name].every((key) => current?.[key] === target?.[key]);
}

function isWorkspaceDetailName(name: string): name is WorkspaceDetail["name"] {
  return name === "GoatBot" || name === "Thread" || name === "PullRequest";
}

/** Identity-only key for conversation preparation so inspector-only param updates do not re-prepare. */
export function workspaceDetailPrepKey(detail: WorkspaceDetail): string {
  const params = detail.params as Readonly<Record<string, unknown>> | undefined;
  return JSON.stringify([detail.name, IDENTITY[detail.name].map((key) => params?.[key] ?? null)]);
}

/** Deterministic key for a workspace detail destination and its link/alert parameters. */
export function workspaceDetailSignature(detail: WorkspaceDetail): string {
  const params = detail.params as Readonly<Record<string, unknown>> | undefined;
  if (!params) return detail.name;
  const keys = Object.keys(params).sort();
  return JSON.stringify([detail.name, keys.map((key) => [key, params[key]])]);
}

/**
 * Returns the base workspace detail route (ignoring pushed sub-routes like iOS `openBotThreadAction`
 * `[Home, GoatBot, Thread]` and modal overlays) so tab sync and deep-link prep never fight Back.
 */
export function baseWorkspaceDetailOf(
  state: Pick<NavigationState, "index" | "routes">,
  isOverlay?: (route: NavigationState["routes"][number]) => boolean,
): { readonly key: string; readonly detail: WorkspaceDetail } | null {
  const active = state.routes.slice(0, state.index + 1);
  const { workspace } = workspaceRoutesOf(isOverlay ? active.filter((route) => !isOverlay(route)) : active);
  const candidate = workspace[0]?.name === "Home" ? workspace[1] : workspace[0];
  if (!candidate || !isWorkspaceDetailName(candidate.name)) return null;
  return {
    key: candidate.key,
    detail: { name: candidate.name, params: candidate.params } as WorkspaceDetail,
  };
}

/** Unified cold-start tab resolver for both iOS and Android (preserves Decisions -> inbox). */
export function initialWorkspaceTabForState(
  state: Pick<NavigationState, "index" | "routes">,
  isOverlay?: (route: NavigationState["routes"][number]) => boolean,
): WorkspaceTab {
  const active = state.routes.slice(0, state.index + 1);
  const { workspace } = workspaceRoutesOf(isOverlay ? active.filter((route) => !isOverlay(route)) : active);
  const detail = workspace.find((route) => route.name !== "Home");
  if (detail) return workspaceTabOf(detail.name);
  const params = workspace[0]?.params;
  const tab = params && "tab" in params ? (params as { readonly tab?: unknown }).tab : undefined;
  return typeof tab === "string" ? (parseWorkspaceTabLinkPath(tab) ?? "bots") : "bots";
}

export interface SyncedWorkspaceDetail {
  readonly token: string;
  readonly prepToken: string;
  readonly signature: string;
  readonly prepKey: string;
  readonly tab: WorkspaceTab;
  readonly detail: WorkspaceDetail;
}

/** Resolves the base workspace detail token & tab for synchronous WorkspaceTabsProvider sync. */
export function syncedWorkspaceDetailForState(
  state: Pick<NavigationState, "index" | "routes">,
  isOverlay?: (route: NavigationState["routes"][number]) => boolean,
): SyncedWorkspaceDetail | null {
  const base = baseWorkspaceDetailOf(state, isOverlay);
  if (!base) return null;
  const signature = workspaceDetailSignature(base.detail);
  const prepKey = workspaceDetailPrepKey(base.detail);
  return {
    token: `${base.key}\u0000${signature}`,
    prepToken: `${base.key}\u0000${prepKey}`,
    signature,
    prepKey,
    tab: workspaceTabOf(base.detail.name),
    detail: base.detail,
  };
}

// Lightweight committed-tap prep deduplication (independent of tab sync) so a tap that already
// called startOpeningDetail does not fire it a second time in the stack-level deep-link observer.
let committedDetailPrepSignature: string | null = null;
let detailPreloader: ((detail: WorkspaceDetail) => void) | null = null;

export function registerWorkspaceDetailPreloader(preloader: (detail: WorkspaceDetail) => void) {
  detailPreloader = preloader;
}

export function runRegisteredWorkspaceDetailPreloader(detail: WorkspaceDetail) {
  detailPreloader?.(detail);
}

export function noteCommittedDetailPrep(signature: string) {
  committedDetailPrepSignature = signature;
}

export function consumeCommittedDetailPrep(signature: string): boolean {
  if (committedDetailPrepSignature !== signature) return false;
  committedDetailPrepSignature = null;
  return true;
}

export function clearCommittedDetailPrep() {
  committedDetailPrepSignature = null;
}

// Intent-time link store: notifies WorkspaceTabsProvider even when a same-identity warm link hits
// a router no-op while the user had switched to another tab.
export interface DetailLinkIntent {
  readonly seq: number;
  readonly tab: WorkspaceTab;
}
let detailLinkIntent: DetailLinkIntent | null = null;
const detailLinkIntentListeners = new Set<() => void>();

export function subscribeDetailLinkIntent(listener: () => void) {
  detailLinkIntentListeners.add(listener);
  return () => {
    detailLinkIntentListeners.delete(listener);
  };
}

export function detailLinkIntentSnapshot(): DetailLinkIntent | null {
  return detailLinkIntent;
}

function publishDetailLinkIntent(tab: WorkspaceTab) {
  detailLinkIntent = { seq: (detailLinkIntent?.seq ?? 0) + 1, tab };
  for (const listener of detailLinkIntentListeners) listener();
}

// UIKit pops a card by native Back before the router hears of it, so a row tapped meanwhile
// must not reuse the card on its way out.
let nativelyPoppingRoute: string | null = null;

export function setNativelyPoppingWorkspaceRoute(key: string | null) {
  nativelyPoppingRoute = key;
}

/**
 * The root stack after selecting `detail`: Home, then the detail alone. The route already showing
 * it, or else the detail column's current page of the same kind, keeps its key, so the column
 * updates in place instead of pushing.
 */
export function workspaceDetailState<
  State extends { readonly index: number; readonly routes: readonly RouteLike[] },
>(state: State, detail: WorkspaceDetail, sheet?: WorkspaceDetailSheet, popping?: string | null) {
  const { workspace } = workspaceRoutesOf(state.routes.slice(0, state.index + 1));
  const leaving = workspace.findIndex((route) => route.key !== undefined && route.key === popping);
  const live = leaving < 0 ? workspace : workspace.slice(0, leaving);
  const home = live.find((route) => route.name === "Home") ?? { name: "Home" };
  const page = live.find((route) => route.name !== "Home" && route.name !== "Settings");
  const reused =
    live.findLast((route) => showsDetail(route, detail)) ??
    (page?.name === detail.name ? page : undefined);
  const routes = [
    home,
    reused ? { ...reused, params: detail.params } : { name: detail.name, params: detail.params },
    ...(sheet ? [sheet] : []),
  ];
  return { ...state, index: routes.length - 1, routes };
}

/** Root stack router overrides that handle `selectWorkspaceDetail`. */
export function workspaceDetailRouter<Action extends NavigationAction>(
  original: Router<StackNavigationState<ParamListBase>, Action>,
): Partial<Router<StackNavigationState<ParamListBase>, Action>> {
  return {
    getStateForAction(state, action, options) {
      if (action.type !== SELECT_WORKSPACE_DETAIL) {
        return original.getStateForAction(state, action, options);
      }
      const { detail, sheet, source } = (action as unknown as SelectWorkspaceDetailAction).payload;
      const next = workspaceDetailState(state, detail, sheet, nativelyPoppingRoute);
      const isNoOp = nativelyPoppingRoute === null && sameRootStackRoutes(state, next);
      if (source === "link") {
        // Mandatory intent-time invalidation BEFORE any no-op so queued delayed taps never clobber
        // a warm link and same-identity warm links still sync tab selection.
        beginWorkspaceTabSelection();
        clearCommittedDetailPrep();
        publishDetailLinkIntent(workspaceTabOf(detail.name));
      } else if (isNoOp) {
        clearCommittedDetailPrep();
      }
      if (isNoOp) return state;
      const reset = { type: "RESET", payload: { ...next, stale: false } };
      return original.getStateForAction(state, reset as unknown as Action, options);
    },
  };
}

/** A link to a single thread, pull request, or GOAT Bot conversation selects it, like its list row would. */
export function workspaceDetailLinkAction(
  state: PartialState<NavigationState> | NavigationState,
): SelectWorkspaceDetailAction | undefined {
  const pages = state.routes.filter((route) => route.name !== "Home");
  const [page] = pages;
  if (pages.length !== 1 || !page || page.state) return undefined;
  if (page.name !== "Thread" && page.name !== "PullRequest" && page.name !== "GoatBot") return undefined;
  return selectWorkspaceDetail({ name: page.name, params: page.params } as WorkspaceDetail, undefined, "link");
}
