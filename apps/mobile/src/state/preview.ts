import { useAtomValue } from "@effect/atom-react";
import { parseScopedThreadKey, scopedThreadKey } from "@goat/client-runtime/environment";
import { PREVIEW_STREAM_BASE_PATH } from "@goat/client-runtime/preview/server-browser-stream";
import { createPreviewEnvironmentAtoms } from "@goat/client-runtime/state/preview";
import { resolveDeviceHubAccess } from "@goat/client-runtime/state/deviceHubAccess";
import {
  PreviewTabId,
  type EnvironmentId,
  type PreviewEvent,
  type PreviewListResult,
  type PreviewSessionSnapshot,
  type ThreadId,
} from "@goat/contracts";
import type { BrowserOwnersState } from "@goat/client-runtime/goat2/browser-owners";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import { AsyncResult, Atom } from "effect/reactivity";

import { connectionAtomRuntime } from "../connection/runtime";
import { appAtomRegistry } from "./atom-registry";
import { useGoat2BrowserOwners } from "./goat2PhoneCapabilities";
import { useEnvironmentQuery } from "./query";
import { environmentSession, useEnvironmentIsGoat2Pen, usePreparedConnection } from "./session";

export const previewEnvironment = createPreviewEnvironmentAtoms(connectionAtomRuntime);

interface ThreadPreviewTabs {
  readonly serverEpoch: string | null;
  readonly revision: number;
  readonly sessions: ReadonlyArray<PreviewSessionSnapshot>;
  readonly listed: boolean;
}

const EMPTY_TABS: ThreadPreviewTabs = {
  serverEpoch: null,
  revision: 0,
  sessions: [],
  listed: false,
};
const emptyTabsAtom = Atom.make(EMPTY_TABS).pipe(Atom.withLabel("mobile-preview-tabs:empty"));

const MAX_REPLAY_EVENTS = 200;

function applyEvent(current: ThreadPreviewTabs, event: PreviewEvent): ThreadPreviewTabs {
  if (event.revision <= current.revision) return current;
  const index = current.sessions.findIndex((session) => session.tabId === event.tabId);
  const sessions = [...current.sessions];
  if (event.type === "closed") {
    if (index !== -1) sessions.splice(index, 1);
  } else if (event.type === "failed") {
    const existing = sessions[index];
    if (existing) {
      sessions[index] = {
        ...existing,
        navStatus: {
          _tag: "LoadFailed",
          url: event.url,
          title: event.title,
          code: event.code,
          description: event.description,
        },
        updatedAt: event.createdAt,
      };
    }
  } else {
    sessions[index === -1 ? sessions.length : index] = event.snapshot;
  }
  return { ...current, serverEpoch: event.serverEpoch, revision: event.revision, sessions };
}

const threadPreviewTabsAtom = Atom.family((threadKey: string) => {
  const ref = parseScopedThreadKey(threadKey);
  if (ref === null) return emptyTabsAtom;
  const listAtom = previewEnvironment.list({
    environmentId: ref.environmentId,
    input: { threadId: ref.threadId },
  });
  const eventsAtom = previewEnvironment.events({ environmentId: ref.environmentId, input: {} });
  return Atom.make((get) => {
    let disposed = false;
    let state = EMPTY_TABS;
    // Lists can land after events they predate; replay newer events on each list.
    let list: PreviewListResult | null = null;
    let events: ReadonlyArray<PreviewEvent> = [];
    const publish = (next: ThreadPreviewTabs) => {
      if (next === state) return;
      state = next;
      get.setSelf(next);
    };
    const applyList = (result: PreviewListResult) => {
      if (list?.serverEpoch === result.serverEpoch && result.revision < list.revision) return;
      list = result;
      events = events.filter(
        (event) => event.serverEpoch === result.serverEpoch && event.revision > result.revision,
      );
      return events.reduce<ThreadPreviewTabs>(applyEvent, { ...result, listed: true });
    };
    get.addFinalizer(() => {
      disposed = true;
    });
    get.subscribe(listAtom, (result) => {
      if (!AsyncResult.isSuccess(result)) return;
      const next = applyList(result.value);
      if (next) publish(next);
    });
    get.subscribe(eventsAtom, (result) => {
      if (!AsyncResult.isSuccess(result) || result.value.threadId !== ref.threadId) return;
      const event = result.value;
      if (list?.serverEpoch === event.serverEpoch && event.revision <= list.revision) return;
      events = [...events.slice(1 - MAX_REPLAY_EVENTS), event];
      // A restarted server resets revisions; only a fresh list is authoritative.
      if (state.serverEpoch !== null && event.serverEpoch !== state.serverEpoch) {
        get.refresh(listAtom);
        return;
      }
      publish(applyEvent(state, event));
    });
    get.mount(listAtom);
    get.mount(eventsAtom);
    const cached = get.once(listAtom);
    if (AsyncResult.isSuccess(cached)) state = applyList(cached.value) ?? state;
    queueMicrotask(() => {
      if (!disposed) get.refresh(listAtom);
    });
    return state;
  }).pipe(Atom.setIdleTTL(1_000), Atom.withLabel(`mobile-preview-tabs:${threadKey}`));
});

interface ServerBrowserTabs {
  readonly tabs: ReadonlyArray<PreviewSessionSnapshot>;
  readonly loaded: boolean;
}

const sameServerBrowserTabs = (previous: ServerBrowserTabs, next: ServerBrowserTabs) =>
  previous.loaded === next.loaded &&
  previous.tabs.length === next.tabs.length &&
  previous.tabs.every((tab, index) => tab === next.tabs[index]);

// A list or event that leaves the thread's server tabs as they were notifies no one, so the
// thread screen does not re-render each time it reads the list again.
const serverBrowserTabsAtom = Atom.family((threadKey: string) =>
  Atom.make((get): ServerBrowserTabs => {
    const tabs = get(threadPreviewTabsAtom(threadKey));
    return {
      tabs: tabs.sessions.filter((session) => session.runtime === "server"),
      loaded: tabs.listed,
    };
  }).pipe(Atom.withEquality(sameServerBrowserTabs), Atom.setIdleTTL(1_000)),
);
const emptyServerBrowserTabsAtom = Atom.make<ServerBrowserTabs>({ tabs: [], loaded: false });
const serverBrowserTabCountAtom = Atom.family((threadKey: string) =>
  Atom.make((get) => get(serverBrowserTabsAtom(threadKey)).tabs.length),
);
const noServerBrowserTabsAtom = Atom.make(0);

/**
 * Projects GOAT 2 browser owner state into Rule-6-safe `PreviewSessionSnapshot` entries
 * (never copying raw page URL or title into mobile snapshots).
 */
export function goat2OwnersToBrowserTabs(
  threadId: ThreadId,
  owners: BrowserOwnersState | null,
): ServerBrowserTabs {
  if (!owners || !owners.ready) {
    return { tabs: [], loaded: false };
  }
  const tabs: Array<PreviewSessionSnapshot> = [];
  for (const tab of Object.values(owners.tabs)) {
    if (tab.owner !== "agent") continue;
    tabs.push({
      threadId,
      tabId: PreviewTabId.make(tab.tabId),
      navStatus: { _tag: "Idle" },
      canGoBack: false,
      canGoForward: false,
      runtime: "server",
      serverRendered: true,
      automationOwner: "agent",
      updatedAt: "",
    });
  }
  return { tabs, loaded: true };
}

export function useThreadServerBrowserTabs(input: {
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
  readonly enabled: boolean;
}): ServerBrowserTabs {
  const isGoat2 = useEnvironmentIsGoat2Pen(input.environmentId);
  const legacy = useAtomValue(
    input.enabled && !isGoat2
      ? serverBrowserTabsAtom(
          scopedThreadKey({ environmentId: input.environmentId, threadId: input.threadId }),
        )
      : emptyServerBrowserTabsAtom,
  );
  const owners = useGoat2BrowserOwners(input.environmentId, input.threadId, input.enabled && isGoat2);
  if (isGoat2) {
    return input.enabled ? goat2OwnersToBrowserTabs(input.threadId, owners) : { tabs: [], loaded: false };
  }
  return legacy;
}

/** How many server browser tabs the thread has, for screens that only show the count. */
export function useThreadServerBrowserTabCount(input: {
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
  readonly enabled: boolean;
  readonly goat2Enabled?: boolean;
}): number {
  const isGoat2 = useEnvironmentIsGoat2Pen(input.environmentId);
  const goat2Active = input.goat2Enabled ?? input.enabled;
  const legacyCount = useAtomValue(
    input.enabled && !isGoat2
      ? serverBrowserTabCountAtom(
          scopedThreadKey({ environmentId: input.environmentId, threadId: input.threadId }),
        )
      : noServerBrowserTabsAtom,
  );
  const owners = useGoat2BrowserOwners(input.environmentId, input.threadId, goat2Active && isGoat2);
  if (isGoat2) {
    if (!goat2Active || !owners?.ready) return 0;
    return Object.values(owners.tabs).filter((tab) => tab.owner === "agent").length;
  }
  return legacyCount;
}

// The earliest time the next access request may go out.
const previewStreamNotBeforeAtom = Atom.family((environmentId: EnvironmentId) =>
  Atom.make(0).pipe(Atom.withLabel(`mobile-preview-stream-retry:${environmentId}`)),
);

const previewStreamAccessAtom = Atom.family((environmentId: EnvironmentId) =>
  connectionAtomRuntime
    .atom((get) => {
      const prepared = Option.getOrNull(
        get(environmentSession.preparedConnectionValueAtom(environmentId)),
      );
      const notBefore = get(previewStreamNotBeforeAtom(environmentId));
      if (prepared === null || prepared.target._tag === "Goat2PenConnectionTarget") {
        return Effect.never;
      }
      const resolve = resolveDeviceHubAccess({ prepared, hubBasePath: PREVIEW_STREAM_BASE_PATH });
      // A recompute interrupts the wait, so only the newest retry resolves.
      const wait = notBefore - Date.now();
      return wait > 0 ? Effect.andThen(Effect.sleep(wait), resolve) : resolve;
    })
    .pipe(Atom.setIdleTTL(60_000), Atom.withLabel(`mobile-preview-stream-access:${environmentId}`)),
);

/** Resolves fresh stream access once `delayMs` has passed. */
function retryPreviewStreamAccess(environmentId: EnvironmentId, delayMs: number) {
  appAtomRegistry.set(previewStreamNotBeforeAtom(environmentId), Date.now() + delayMs);
}

const NOOP_REFRESH = () => {};
const NOOP_RETRY = (_delayMs: number) => {};

export function usePreviewStreamAccess(environmentId: EnvironmentId) {
  const isGoat2 = useEnvironmentIsGoat2Pen(environmentId);
  const prepared = usePreparedConnection(environmentId);
  const query = useEnvironmentQuery(isGoat2 ? null : previewStreamAccessAtom(environmentId));
  if (isGoat2) {
    return {
      access: null,
      error: null,
      refresh: NOOP_REFRESH,
      retryAfter: NOOP_RETRY,
    };
  }
  const access = query.data && query.error === null && Option.isSome(prepared) ? query.data : null;
  return {
    access,
    error: query.error,
    refresh: query.refresh,
    retryAfter: (delayMs: number) => retryPreviewStreamAccess(environmentId, delayMs),
  };
}
