import { V1AgentTimeLabel } from '@v1/surfaces'
import { AgentAvatar, NeedsYouDot } from './AgentAvatar'
import type { AgentEntry } from './model'
import type { BotProfile, ServerProviderEntry } from '@goat2/contracts-rs'

export function AgentListRow({ agent, onOpen, provider, bot }: {
  agent: AgentEntry
  onOpen?: (agent: AgentEntry) => void
  provider?: ServerProviderEntry | null
  bot?: BotProfile | null
}) {
  const label = agent.title || agent.task || agent.model || 'Agent'
  return (
    <div data-agent-row={agent.key} className="flex min-w-0 items-center gap-2 rounded-lg px-2 py-1 text-sm text-muted-foreground">
      <AgentAvatar agent={agent} provider={provider ?? null} bot={bot ?? null} />
      {onOpen && (agent.canOpen || agent.canOpenDetail) ? (
        <button type="button" className="min-w-0 truncate text-left font-medium text-foreground" onClick={() => onOpen(agent)}>{label}</button>
      ) : <span className="min-w-0 truncate font-medium text-foreground">{label}</span>}
      {agent.needsYou && <NeedsYouDot />}
      <span className="shrink-0">{agent.needsYou ? 'Needs you' : agent.lifecycle}</span>
      <span className="shrink-0 whitespace-nowrap">
        <V1AgentTimeLabel startedAt={agent.createdAt} endedAt={agent.lifecycle === 'running' ? null : agent.updatedAt} live={agent.lifecycle === 'running'} />
      </span>
    </div>
  )
}
