// The agents panel chunk (thread-mode/agentsPanel.tsx) out of the first frame (#5887), loaded once for both of its parts.
import { lazy, useSyncExternalStore, type ComponentProps } from "react";

type AgentsPanelModule = typeof import("./agentsPanel.tsx");

let loaded: AgentsPanelModule | null = null;
let loading: Promise<AgentsPanelModule> | null = null;
const listeners = new Set<() => void>();

function loadAgentsPanel(): Promise<AgentsPanelModule> {
  loading ??= import("./agentsPanel.tsx").then((m) => {
    loaded = m;
    for (const listener of listeners) listener();
    return m;
  });
  return loading;
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  void loadAgentsPanel();
  return () => listeners.delete(listener);
}

export const LazyAgentsPanel = lazy(() => loadAgentsPanel().then((m) => ({ default: m.AgentsPanel })));

/**
 * A native agent's main-column view. Once the chunk is loaded (the agent's detail panel loaded it) it renders on the
 * first frame: React.lazy suspends one frame even for a loaded module, and Full View then showed the parent thread's
 * column instead of the agent. Before the chunk loads it renders nothing, as the Suspense fallback did.
 */
export function LazyNativeAgentView(props: ComponentProps<AgentsPanelModule["NativeAgentView"]>) {
  const agentsPanel = useSyncExternalStore(subscribe, () => loaded);
  return agentsPanel ? <agentsPanel.NativeAgentView {...props} /> : null;
}
