import { useMemo, useState } from 'react'
import { LegendList } from '@legendapp/list/react'
import { V1AgentInlineRow, V1AgentTimeLabel } from '@v1/surfaces'
import type { BotProfile, ServerProviderEntry } from '@goat2/contracts-rs'
import { AgentAvatar, NeedsYouDot } from './AgentAvatar'
import { AgentListRow } from './AgentListRow'
import type { AgentEntry, AgentProjection } from './model'
import { agentPresentation, expandedAgents } from './select'
import { StopAgentsController, stopTarget, type StopAgentsPort, type StopResult } from './stopAgents'

export function AgentTimelineSection({
  projection, providers = [], bot = null, onOpen, onStopAll, onViewAll, stopAgents,
  expanded: controlled, onExpandedChange,
}: {
  projection: AgentProjection & { readonly nativeAgentsDropped?: number }
  providers?: readonly ServerProviderEntry[]
  bot?: BotProfile | null
  onOpen?: (agent: AgentEntry) => void
  onStopAll?: () => void
  stopAgents?: StopAgentsPort
  onViewAll?: () => void
  expanded?: boolean
  onExpandedChange?: (expanded: boolean) => void
}) {
  const [local, setLocal] = useState(false)
  const [doneOpen, setDoneOpen] = useState(false)
  const controller = useMemo(() => stopAgents ? new StopAgentsController(stopAgents) : null, [stopAgents])
  const [stopping, setStopping] = useState(false)
  const [outcomes, setOutcomes] = useState<(StopResult & { runId: string | null })[]>([])
  const currentOutcomes = outcomes.filter(outcome => projection.entries.some(entry => entry.key === outcome.key && entry.runId === outcome.runId))
  if (currentOutcomes.length !== outcomes.length) setOutcomes(currentOutcomes)
  const stopAll = async () => {
    if (!controller || stopping) return
    setStopping(true)
    const runs = new Map(projection.entries.map(entry => [entry.key, entry.runId]))
    try { setOutcomes((await controller.stop(projection.entries)).map(result => ({ ...result, runId: runs.get(result.key) ?? null }))) } finally { setStopping(false) }
  }
  const expanded = controlled ?? local
  const setExpanded = (next: boolean) => {
    setLocal(next)
    onExpandedChange?.(next)
  }
  const { entries, counts } = projection
  const dropped = projection.nativeAgentsDropped ?? 0
  const partial = !projection.complete || dropped > 0
  const displayedTotal = partial ? entries.length : counts.total
  const providerFor = (agent: AgentEntry) => providers.find(p => p.instanceId === agent.providerInstanceId) ?? null
  if (!counts.total && !dropped) return null
  if (!partial && agentPresentation(counts.total) === 'inline') {
    return (
      <div className="agent-inline-rows">
        <style>{`@container composer-surface (max-width: 560px) {
          .agent-inline-rows span:has(> .font-medium) { flex-wrap: wrap; }
          .agent-inline-rows span > .font-medium { flex-basis: 100%; }
        }`}</style>
        {entries.map(agent => {
          const provider = providerFor(agent)
          const avatar = agent.origin === 'app_owned' || !provider
            ? <AgentAvatar agent={agent} provider={provider} bot={bot} /> : undefined
          return (
            <V1AgentInlineRow
              key={agent.key}
              provider={provider}
              avatar={avatar}
              showInstanceBadge={false}
              modelLabel={agent.title || agent.model || 'Agent'}
              effortLabel={[agent.title && agent.model, agent.effort].filter(Boolean).join(' · ') || null}
              status={{
                status: agent.needsYou ? 'waiting' : agent.lifecycle === 'done' ? 'completed'
                  : agent.lifecycle === 'queued' ? 'pending' : agent.lifecycle === 'unknown' ? 'idle' : agent.lifecycle,
                startedAt: agent.createdAt === null ? null : new Date(agent.createdAt).toISOString(),
                completedAt: agent.lifecycle === 'running' || agent.updatedAt === null ? null : new Date(agent.updatedAt).toISOString(),
              }}
              actions={agent.needsYou ? <span className="flex items-center gap-1"><NeedsYouDot /><span className="@max-[640px]/composer-surface:sr-only">Needs you</span></span> : null}
              onOpenParent={null}
              onOpenAgent={onOpen && (agent.canOpen || agent.canOpenDetail) ? () => onOpen(agent) : null}
            />
          )
        })}
      </div>
    )
  }
  const selected = expandedAgents(entries)
  const done = [...new Map(entries.filter(a => a.lifecycle === 'done' && !a.needsYou).map(a => [a.key, a])).values()]
  const start = entries.reduce<number | null>((v, a) => a.createdAt === null ? v : v === null ? a.createdAt : Math.min(v, a.createdAt), null)
  const end = counts.running ? null : entries.reduce<number | null>((v, a) => a.updatedAt === null ? v : v === null ? a.updatedAt : Math.max(v, a.updatedAt), null)
  const renderRow = ({ item }: { item: AgentEntry }) => (
    <AgentListRow agent={item} provider={providerFor(item)} bot={bot} {...(onOpen ? { onOpen } : {})} />
  )
  return (
    <section data-testid="agent-summary" className="text-sm text-muted-foreground">
      <div className="flex items-center gap-2">
        <button type="button" aria-expanded={expanded} onClick={() => setExpanded(!expanded)}
          className="flex min-w-0 flex-wrap items-center gap-1.5 py-1 text-left">
          <span className="flex items-center">
            {entries.slice(0, 3).map(a => <AgentAvatar key={a.key} agent={a} provider={providerFor(a)} bot={bot} />)}
            {displayedTotal > 3 && <span>+{displayedTotal - 3}</span>}
          </span>
          <span className="whitespace-nowrap">{displayedTotal} {displayedTotal === 1 ? 'agent' : 'agents'}{partial ? ' loaded' : ''} · {counts.running} running</span>
          {partial && <span className="whitespace-nowrap">· history partial</span>}
          {counts.needsYou > 0 && <span className="inline-flex items-center gap-1 whitespace-nowrap"><NeedsYouDot />{counts.needsYou} need you</span>}
          {counts.done > 0 && <span className="whitespace-nowrap">· {counts.done} done</span>}
          {counts.failed > 0 && <span className="whitespace-nowrap">· {counts.failed} failed</span>}
          {start !== null && <span className="whitespace-nowrap">· <V1AgentTimeLabel startedAt={start} endedAt={end} live={counts.running > 0} /></span>}
          <span aria-hidden="true">{expanded ? '▾' : '▸'}</span>
        </button>
        {(onStopAll || controller) && <button type="button" className="whitespace-nowrap" disabled={stopping || !entries.some(entry => stopTarget(entry))} onClick={onStopAll ?? (() => void stopAll())}>{stopping ? 'Stopping…' : 'Stop all'}</button>}
        {onViewAll && <button type="button" className="whitespace-nowrap" onClick={onViewAll}>View all {displayedTotal}{partial ? ' loaded' : ''}</button>}
      </div>
      {currentOutcomes.length > 0 && <p role="status">{currentOutcomes.map(outcome => `${outcome.key}: ${outcome.status}${outcome.message ? `: ${outcome.message}` : ''}`).join(' · ')}</p>}
      <div className="h-0.5 w-full bg-muted">
        <div className="h-full bg-foreground/50" style={{ width: `${counts.total ? Math.min(100, counts.done / counts.total * 100) : 0}%` }} />
      </div>
      {expanded && <>
        <LegendList data={selected.entries} keyExtractor={item => item.key} renderItem={renderRow}
          estimatedItemSize={32} drawDistance={64} style={{ height: Math.min(256, selected.entries.length * 32), overflowY: 'auto' }} />
        {selected.doneCount > 0 && <>
          <button type="button" aria-expanded={doneOpen} onClick={() => setDoneOpen(!doneOpen)}>Done · {selected.doneCount}</button>
          {doneOpen && <LegendList data={done} keyExtractor={item => item.key} renderItem={renderRow}
            estimatedItemSize={32} drawDistance={64} style={{ height: Math.min(256, done.length * 32), overflowY: 'auto' }} />}
        </>}
      </>}
    </section>
  )
}
