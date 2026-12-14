import { EnvironmentId } from "@goat2/contracts";
import { useEffect } from "react";

import {
  setMobileConnectionRoute,
  setMobileConnectionTab,
} from "../../connection/one-hop-demand-instance";
import type { WorkspaceTab } from "./workspace-tabs-state";

let homeInboxTabActive = false;
let currentPublisher: symbol | null = null;

/** Whether the Home workspace currently displays the Inbox tab (not covered by Settings). */
export function isHomeInboxTabActive(): boolean {
  return homeInboxTabActive;
}

/** Tests only: sets the visible Home inbox tab flag directly. */
export function setHomeInboxTabActiveForTests(active: boolean): void {
  homeInboxTabActive = active;
}

interface RouteStateLike {
  readonly index?: number;
  readonly routes: ReadonlyArray<{ readonly params?: object; readonly state?: unknown }>;
}

function isRouteState(value: unknown): value is RouteStateLike {
  return (
    typeof value === "object" &&
    value !== null &&
    Array.isArray((value as { readonly routes?: unknown }).routes)
  );
}

/**
 * The machine the focused screen belongs to: the deepest focused route whose params name an
 * environmentId (a thread, notes, project files, a machine's settings). Null on a list.
 */
export function focusedRouteEnvironmentId(state: unknown): EnvironmentId | null {
  let found: EnvironmentId | null = null;
  let current: unknown = state;
  while (isRouteState(current) && current.routes.length > 0) {
    const route = current.routes[current.index ?? current.routes.length - 1];
    if (route === undefined) break;
    const raw = (route.params as { readonly environmentId?: unknown } | undefined)?.environmentId;
    const value = Array.isArray(raw) ? raw[0] : raw;
    if (typeof value === "string" && value.length > 0) found = EnvironmentId.make(value);
    current = route.state;
  }
  return found;
}

/** Navigation onReady/onStateChange: a pushed machine screen dials that machine on demand. */
export function reportConnectionRoute(state: unknown): void {
  setMobileConnectionRoute(focusedRouteEnvironmentId(state));
}

/** The workspace root's selected tab drives the 1-hop policy (Bots: entry host only). */
export function useConnectionSurfaceTab(tab: WorkspaceTab, settingsOpen: boolean): void {
  // oxlint-disable-next-line goat/react-effect-budget -- reports the visible tab to the connection controller, an external system outside React
  useEffect(() => {
    const publisher = Symbol();
    currentPublisher = publisher;
    homeInboxTabActive = tab === "inbox" && !settingsOpen;
    setMobileConnectionTab(tab, settingsOpen);
    return () => {
      // A split controller can stay presented for one frame after its successor publishes.
      if (currentPublisher !== publisher) return;
      currentPublisher = null;
      homeInboxTabActive = false;
    };
  }, [tab, settingsOpen]);
}
