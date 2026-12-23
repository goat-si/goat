import { create } from "zustand";
import { extractRuntimeTabId } from "../host/agentCursor.ts";

export type AgentBrowserSession = {
  readonly environmentId: string;
  readonly threadId: string;
  readonly tabId: string;
  readonly runtimeTabId: string;
  readonly url: string | null;
  readonly title?: string | null;
};

const MAX_CLOSED_TABS = 256;

function closedTabKey(threadId: string, id: string): string {
  return `${threadId}\0${id}`;
}

function parseRuntimeTabTuple(id: string): { readonly threadId: string; readonly tabId: string } | null {
  const trimmed = id.trim();
  if (!trimmed.startsWith("[") || !trimmed.endsWith("]")) return null;
  try {
    const parsed: unknown = JSON.parse(trimmed);
    if (!Array.isArray(parsed) || parsed.length !== 4) return null;
    const [, threadId, , tabId] = parsed;
    if (typeof threadId !== "string" || !threadId.trim() || typeof tabId !== "string" || !tabId.trim()) return null;
    return { threadId: threadId.trim(), tabId: tabId.trim() };
  } catch {
    return null;
  }
}

export function isAgentBrowserTabClosed(
  closedTabs: Readonly<Record<string, true>>,
  threadId: string | undefined,
  tabId: string | undefined,
): boolean {
  if (!tabId) return false;
  const bare = extractRuntimeTabId(tabId);
  if (threadId) {
    if (closedTabKey(threadId, tabId) in closedTabs) return true;
    if (bare && closedTabKey(threadId, bare) in closedTabs) return true;
  }
  return tabId in closedTabs || (bare !== null && bare in closedTabs);
}

function trimClosedTabs(record: Record<string, true>): Readonly<Record<string, true>> {
  const keys = Object.keys(record);
  if (keys.length <= MAX_CLOSED_TABS) return record;
  const trimmed: Record<string, true> = {};
  for (const key of keys.slice(keys.length - MAX_CLOSED_TABS)) trimmed[key] = true;
  return trimmed;
}

type State = {
  readonly sessions: Readonly<Record<string, AgentBrowserSession>>;
  readonly closedTabs: Readonly<Record<string, true>>;
  readonly open: (session: AgentBrowserSession) => void;
  readonly updateUrl: (id: string, url: string | null, title?: string | null) => void;
  readonly close: (id: string, threadId?: string) => void;
  /** The host reports the tab in use again: the person's tab an agent gave back and later claimed once more. */
  readonly reopened: (id: string, threadId: string) => void;
  /** Forgets a session whose tab stays open but is no longer the agent's (#5708 handoff); never marks it closed. */
  readonly release: (runtimeTabId: string) => void;
};

export const useAgentBrowserSessions = create<State>()((set) => ({
  sessions: {},
  closedTabs: {},
  open: (session) =>
    set((state) => {
      const nextClosed = { ...state.closedTabs };
      let closedChanged = false;
      for (const key of [
        closedTabKey(session.threadId, session.tabId),
        closedTabKey(session.threadId, session.runtimeTabId),
        session.tabId,
        session.runtimeTabId,
      ]) {
        if (key in nextClosed) {
          delete nextClosed[key];
          closedChanged = true;
        }
      }
      return {
        sessions: { ...state.sessions, [session.runtimeTabId]: session },
        ...(closedChanged ? { closedTabs: nextClosed } : {}),
      };
    }),
  updateUrl: (id, url, title) =>
    set((state) => {
      const session =
        state.sessions[id] ??
        Object.values(state.sessions).find((candidate) => candidate.tabId === id || candidate.runtimeTabId === id);
      if (!session) return state;
      const nextUrl = typeof url === "string" && url.trim().length > 0 ? url : session.url;
      const nextTitle = title !== undefined ? title : session.title;
      if (nextUrl === session.url && nextTitle === session.title) return state;
      return {
        sessions: {
          ...state.sessions,
          [session.runtimeTabId]: {
            ...session,
            url: nextUrl,
            ...(nextTitle !== undefined ? { title: nextTitle } : {}),
          },
        },
      };
    }),
  close: (id, threadId) =>
    set((state) => {
      const session =
        Object.values(state.sessions).find((candidate) =>
          (!threadId || candidate.threadId === threadId) && (candidate.tabId === id || candidate.runtimeTabId === id));
      const nextClosed: Record<string, true> = { ...state.closedTabs };
      let closedAdded = false;
      const markClosed = (key: string) => {
        if (!(key in nextClosed)) {
          nextClosed[key] = true;
          closedAdded = true;
        }
      };
      if (session) {
        markClosed(closedTabKey(session.threadId, session.tabId));
        markClosed(closedTabKey(session.threadId, session.runtimeTabId));
      } else {
        const tuple = parseRuntimeTabTuple(id);
        if (threadId) {
          markClosed(closedTabKey(threadId, id));
          if (tuple && tuple.threadId === threadId) markClosed(closedTabKey(threadId, tuple.tabId));
        } else if (tuple) {
          markClosed(closedTabKey(tuple.threadId, tuple.tabId));
          markClosed(closedTabKey(tuple.threadId, id));
        } else {
          markClosed(id);
        }
      }
      if (!session && !closedAdded) return state;
      let sessions = state.sessions;
      if (session) {
        const nextSessions: Record<string, AgentBrowserSession> = { ...state.sessions };
        delete nextSessions[session.runtimeTabId];
        sessions = nextSessions;
      }
      return {
        sessions,
        closedTabs: closedAdded ? trimClosedTabs(nextClosed) : state.closedTabs,
      };
    }),
  reopened: (id, threadId) =>
    set((state) => {
      const bare = extractRuntimeTabId(id);
      const marks = [id, ...(bare ? [bare] : [])].flatMap((each) => [each, closedTabKey(threadId, each)]);
      if (!marks.some((key) => key in state.closedTabs)) return state;
      return { closedTabs: Object.fromEntries(Object.entries(state.closedTabs).filter(([key]) => !marks.includes(key))) };
    }),
  release: (runtimeTabId) =>
    set((state) => {
      if (!(runtimeTabId in state.sessions)) return state;
      const sessions: Record<string, AgentBrowserSession> = { ...state.sessions };
      delete sessions[runtimeTabId];
      return { sessions };
    }),
}));
