// The heaviest agents of one machine under pressure, in the rail's machine warning: what each uses, Stop, and Move while
// the host names a healthier machine. The buttons keep their place whatever the row does (PHIL-04): they dim and say so.
import { ProviderGlyph } from "@goat2/provider-icons";
import type { HostAgentLoad } from "@goat2/contracts-rs";
import { Button } from "./components/ui/button";
import { formatBytes } from "./lib/formatBytes";
import { useOptionalHostClient } from "./host/HostProvider";
import type { StrainedMachine } from "./hostLoad";
import { type AgentAction, agentAction, agentsShown, keepAgent, moveAgent, stopAgent, useAgentActions } from "./hostPressureActions.ts";
import { HintTooltip } from "./HintTooltip.tsx";
import { useWebT } from "./i18n/index.ts";
import { useProviderEntries } from "./providers/context.tsx";

export function HostPressureAgents({ machine }: { readonly machine: StrainedMachine }) {
  const t = useWebT();
  const actions = useAgentActions();
  const agents = agentsShown(actions, machine);
  if (agents.length === 0) return null;
  const stays = machine.offloadPlan?.decision === "stay_local" && agents.some((agent) => agent.movable);
  return (
    <section className="mt-3" data-host-pressure-agents="">
      <h3 className="text-xs font-medium">{t("rail.hostPressureAgents.heaviestAgentsTitle")}</h3>
      <ul className="mt-2 max-h-72 space-y-3 overflow-y-auto">
        {agents.map((agent) => (
          <AgentRow key={agent.threadId} machine={machine} agent={agent} action={agentAction(actions, machine, agent.threadId)} />
        ))}
      </ul>
      {stays ? <p className="mt-3 text-xs text-muted-foreground" data-host-pressure-stay="">{t("rail.hostPressureAgents.noIdleHost")}</p> : null}
    </section>
  );
}

function AgentRow({ machine, agent, action }: {
  readonly machine: StrainedMachine;
  readonly agent: HostAgentLoad;
  readonly action: AgentAction | null;
}) {
  const t = useWebT();
  const client = useOptionalHostClient();
  const entries = useProviderEntries();
  const driver = entries?.find((entry) => entry.instanceId === agent.providerId)?.driver ?? agent.providerId;
  const plan = machine.offloadPlan;
  const target = plan?.decision === "offload" && agent.movable ? (plan.targetName ?? plan.targetNodeId ?? null) : null;
  const busy = action?.kind === "stopping" || action?.kind === "moving" || client === null;
  const status = statusText(t, action);
  const stopLabel = t(machine.local ? "rail.hostPressureAgents.forceStop" : "rail.hostPressureAgents.stop");
  return (
    <li data-host-pressure-agent={agent.threadId}>
      <div className="flex items-center gap-2 text-xs">
        <span className="inline-flex shrink-0" data-provider-icon={driver}><ProviderGlyph driver={driver} size={14} /></span>
        <span className="min-w-0 flex-1 truncate">{agent.title}</span>
        <span className="shrink-0 text-muted-foreground tabular-nums">
          {t("rail.hostPressureAgents.agentMetrics", { cpu: Math.round(agent.cpuPercent), memory: formatBytes(agent.memoryRssBytes) })}
        </span>
      </div>
      <div className="mt-1 flex flex-wrap items-center gap-1 ps-4">
        {action?.kind === "unsettled" ? (
          <>
            <Button size="xs" variant="ghost" onClick={() => client && void moveAgent(client, t, machine, agent, plan)}>{t("rail.hostPressureAgents.tryAgain")}</Button>
            <Button size="xs" variant="ghost" onClick={() => client && void keepAgent(client, t, machine, agent)}>{t("rail.hostPressureAgents.keepHere")}</Button>
          </>
        ) : (
          <>
            <Button size="xs" variant="ghost-destructive" disabled={busy} aria-label={stopLabel + ": " + agent.title} data-host-pressure-stop=""
              onClick={() => client && void stopAgent(client, t, machine, agent)}>
              {action?.kind === "stopping" ? t("rail.hostPressureAgents.stopping") : stopLabel}
            </Button>
            {target !== null || action?.kind === "moving" ? (
              <HintTooltip label={target === null ? null : t("rail.hostPressureAgents.moveHint", { name: target })} describe>
                <Button size="xs" variant="ghost" className="min-w-0 max-w-full" disabled={busy} data-host-pressure-move=""
                  onClick={() => client && void moveAgent(client, t, machine, agent, plan)}>
                  <span className="truncate">{action?.kind === "moving" ? t("rail.hostPressureAgents.moving") : t("rail.hostPressureAgents.moveToHost", { name: target ?? "" })}</span>
                </Button>
              </HintTooltip>
            ) : null}
          </>
        )}
      </div>
      <p aria-live="polite" className={action?.kind === "failed" || action?.kind === "unsettled" ? "mt-1 ps-6 text-xs break-words text-destructive-foreground" : "sr-only"}>
        {status}
      </p>
    </li>
  );
}

function statusText(t: ReturnType<typeof useWebT>, action: AgentAction | null): string {
  switch (action?.kind) {
    case "stopping":
      return t("rail.hostPressureAgents.stopping");
    case "moving":
      return t("rail.hostPressureAgents.moving");
    case "failed":
    case "unsettled":
      return action.message;
    default:
      return "";
  }
}
