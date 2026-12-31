// Share the same thenable so Full View reads an already opened panel synchronously.
import { use, type ComponentProps } from "react";

type AgentsPanelModule = typeof import("./agentsPanel.tsx");
let loading: Promise<AgentsPanelModule> | undefined;

function loadAgentsPanel() {
  return loading ??= import("./agentsPanel.tsx");
}

export function LazyAgentsPanel(props: ComponentProps<AgentsPanelModule["AgentsPanel"]>) {
  const { AgentsPanel } = use(loadAgentsPanel());
  return <AgentsPanel {...props} />;
}

export function LazyNativeAgentView(props: ComponentProps<AgentsPanelModule["NativeAgentView"]>) {
  const { NativeAgentView } = use(loadAgentsPanel());
  return <NativeAgentView {...props} />;
}
