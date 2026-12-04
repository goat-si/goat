import { create } from "zustand";

export type AgentBrowserSession = {
  readonly environmentId: string;
  readonly threadId: string;
  readonly tabId: string;
  readonly runtimeTabId: string;
  readonly url: string | null;
};

type State = {
  readonly sessions: Readonly<Record<string, AgentBrowserSession>>;
  readonly open: (session: AgentBrowserSession) => void;
  readonly close: (runtimeTabId: string) => void;
};

export const useAgentBrowserSessions = create<State>()((set) => ({
  sessions: {},
  open: (session) => set((state) => ({ sessions: { ...state.sessions, [session.runtimeTabId]: session } })),
  close: (id) =>
    set((state) => {
      if (!(id in state.sessions)) return state;
      const sessions = { ...state.sessions };
      delete sessions[id];
      return { sessions };
    }),
}));
