import type { ReactNode } from 'react'
import { V1AgentTimeLabel } from '@v1/surfaces'
import { AgentAvatar, NeedsYouDot } from './AgentAvatar'
import { agentName, agentTask } from './agentTitle'
import type { AgentEntry } from './model'
import type { BotProfile, ServerProviderEntry } from '@goat2/contracts-rs'

export function AgentListRow({ agent, onOpen, provider, bot, index = 0 }: {
  agent: AgentEntry
  onOpen?: (agent: AgentEntry) => void
  provider?: ServerProviderEntry | null
  bot?: BotProfile | null
  index?: number
}) {
  const name = agentName(agent, index)
  const task = agentTask(agent.task)
  const tooltip = [agent.model, agent.effort].filter(Boolean).join(' · ')
  const content = <><span className="block truncate font-medium text-foreground">{name}</span>{task && <span className="block truncate text-xs text-muted-foreground">{task}</span>}</>
  return (
    <div data-agent-row={agent.key} title={tooltip ? `Uses ${tooltip}` : undefined} className="flex min-w-0 items-center gap-2 rounded-lg px-2 py-1 text-sm text-muted-foreground">
      <AgentAvatar agent={agent} provider={provider ?? null} bot={bot ?? null} />
      {onOpen && (agent.canOpen || agent.canOpenDetail) ? <button type="button" aria-label="Open agent" className="min-w-0 flex-1 text-left" onClick={() => onOpen(agent)}>{content}</button> : <span className="min-w-0 flex-1">{content}</span>}
      <AgentRowStatus agent={agent} />
    </div>
  )
}

// Adapted from v1 mobile threadAgentsPresentation.ts:41-80 and SubagentStatusDot.tsx:6-18 (916b5ccc1b2).
export function AgentRowStatus({ agent, action }: { agent: AgentEntry; action?: ReactNode }) {
  const status = agent.needsYou ? 'Waiting' : agent.lifecycle === 'running' || agent.lifecycle === 'queued' ? 'Working' : agent.lifecycle === 'done' ? 'Completed' : agent.lifecycle === 'failed' ? 'Failed' : agent.lifecycle === 'interrupted' ? 'Interrupted' : 'Idle'
  const tone = agent.lifecycle === 'failed' ? 'text-red-600' : agent.lifecycle === 'done' ? 'text-emerald-600' : agent.lifecycle === 'interrupted' || agent.lifecycle === 'unknown' ? 'text-muted-foreground' : 'text-sky-600'
  return <span className="flex shrink-0 items-center gap-1 whitespace-nowrap text-xs tabular-nums">
    {agent.needsYou ? <NeedsYouDot /> : <span aria-hidden="true" className={`size-1.5 rounded-full bg-current ${tone}`} />}<span className={tone}>{status}</span>
    <span className="relative inline-grid min-w-4 place-items-center"><span className={action ? "group-hover:opacity-0 group-focus-within:opacity-0" : undefined}><V1AgentTimeLabel startedAt={agent.createdAt} endedAt={agent.lifecycle === 'running' ? null : agent.updatedAt} live={agent.lifecycle === 'running'} /></span>{action && <span className="absolute inset-0 grid place-items-center opacity-0 group-hover:opacity-100 group-focus-within:opacity-100">{action}</span>}</span>
  </span>
}
