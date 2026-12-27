import type { ReactNode } from 'react'
import { V1AgentTimeLabel } from '../surfaces.ts'
import { HintTooltip } from '../HintTooltip.tsx'
import { useWebT, type WebTranslationKey } from '../i18n/index.ts'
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
  const t = useWebT()
  const name = agentName(agent, index)
  const task = agentTask(agent.task)
  const tooltip = [agent.model, agent.effort].filter(Boolean).join(' · ')
  const content = <><span className="block truncate font-medium text-foreground">{name}</span>{task && <span className="block truncate text-xs text-muted-foreground">{task}</span>}</>
  const uses = tooltip ? t('agents.row.uses', { model: tooltip }) : undefined
  return (
    <HintTooltip label={uses}>
      <div data-agent-row={agent.key} className="flex min-w-0 items-center gap-2 rounded-lg px-2 py-1 text-sm text-muted-foreground">
        <AgentAvatar agent={agent} provider={provider ?? null} bot={bot ?? null} />
        {onOpen && (agent.canOpen || agent.canOpenDetail) ? <button type="button" aria-label={t('agents.row.open')} aria-description={uses} className="min-w-0 flex-1 rounded-sm text-left outline-none focus-visible:ring-1 focus-visible:ring-ring" onClick={() => onOpen(agent)}>{content}</button> : <span className="min-w-0 flex-1">{content}</span>}
        <AgentRowStatus agent={agent} />
      </div>
    </HintTooltip>
  )
}

function rowStatusKey(agent: AgentEntry): WebTranslationKey {
  if (agent.needsYou) return 'agents.row.status.waiting'
  if (agent.lifecycle === 'running' || agent.lifecycle === 'queued') return 'agents.status.working'
  if (agent.lifecycle === 'done') return 'agents.row.status.completed'
  if (agent.lifecycle === 'failed') return 'agents.status.failed'
  if (agent.lifecycle === 'interrupted') return 'agents.row.status.interrupted'
  return 'agents.row.status.idle'
}

/** Elapsed while it runs, else how long it took. An agent of a workflow knows its duration and not when it began. */
function AgentTime({ agent }: { agent: AgentEntry }) {
  const running = agent.lifecycle === 'running'
  if (!running && agent.createdAt === null && agent.durationMs != null) return <V1AgentTimeLabel startedAt={0} endedAt={agent.durationMs} live={false} />
  return <V1AgentTimeLabel startedAt={agent.createdAt} endedAt={running ? null : agent.updatedAt} live={running} />
}

// Adapted from v1 mobile threadAgentsPresentation.ts:41-80 and SubagentStatusDot.tsx:6-18 (916b5ccc1b2).
export function AgentRowStatus({ agent, action }: { agent: AgentEntry; action?: ReactNode }) {
  const t = useWebT()
  const status = t(rowStatusKey(agent))
  const tone = agent.lifecycle === 'failed' ? 'text-destructive' : 'text-muted-foreground'
  return <span className="flex shrink-0 items-center gap-1 whitespace-nowrap text-xs tabular-nums">
    {agent.needsYou ? <NeedsYouDot /> : <span aria-hidden="true" className={`size-1.5 rounded-full bg-current ${tone}`} />}<span className={tone}>{status}</span>
    <span className="relative inline-grid min-w-4 place-items-center"><span className={action ? "group-hover:opacity-0 group-focus-within:opacity-0" : undefined}><AgentTime agent={agent} /></span>{action && <span className="absolute inset-0 grid place-items-center opacity-0 group-hover:opacity-100 group-focus-within:opacity-100">{action}</span>}</span>
  </span>
}
