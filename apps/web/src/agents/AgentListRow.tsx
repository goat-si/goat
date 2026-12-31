import type { ReactNode } from 'react'
import { V1AgentTimeLabel } from '../surfaces.ts'
import { useWebT, type WebTranslationKey } from '../i18n/index.ts'
import { NeedsYouDot } from './AgentAvatar'
import type { AgentEntry } from './model'

export function AgentStopIcon({ size = 10 }: { size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 12 12" aria-hidden="true" className="shrink-0">
      <rect x="2" y="2" width="8" height="8" rx="1.5" fill="currentColor" />
    </svg>
  )
}

function rowStatusKey(agent: AgentEntry): WebTranslationKey {
  if (agent.needsYou || agent.waiting) return 'agents.row.status.waiting'
  if (agent.lifecycle === 'queued') return 'agents.status.queued'
  if (agent.lifecycle === 'running') return 'agents.status.working'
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
