import { useMemo, useState } from 'react'
import { LegendList } from '@legendapp/list/react'
import { V1AgentTimeLabel } from '@v1/surfaces'
import type { BotProfile, ServerProviderEntry } from '@goat2/contracts-rs'
import { AgentAvatar, NeedsYouDot } from './AgentAvatar'
import { AgentListRow, AgentRowStatus } from './AgentListRow'
import { agentName, agentTask } from './agentTitle'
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
    return <div className="agent-inline-rows">{entries.map((agent, index) =>
      <AgentListRow key={agent.key} agent={agent} index={index} provider={providerFor(agent)} bot={bot} {...(onOpen ? { onOpen } : {})} />
    )}</div>
  }

  const selected = expandedAgents(entries)
  const attention = selected.entries.filter(agent => agent.needsYou || agent.lifecycle === 'failed')
  const visibleEntries = entries.length <= 12 ? [...new Map(entries.map(agent => [agent.key, agent])).values()] : [...attention, ...selected.entries.filter(agent => !agent.needsYou && agent.lifecycle !== 'failed').slice(0, Math.max(0, 12 - attention.length))]
  const start = entries.reduce<number | null>((value, agent) => agent.createdAt === null ? value : value === null ? agent.createdAt : Math.min(value, agent.createdAt), null)
  const end = counts.running ? null : entries.reduce<number | null>((value, agent) => agent.updatedAt === null ? value : value === null ? agent.updatedAt : Math.max(value, agent.updatedAt), null)
  // Adapted from v1 agentSpawnSummary.ts:16-60 (916b5ccc1b2).
  const stopped = entries.filter(agent => agent.lifecycle === 'interrupted').length
  const idle = entries.filter(agent => agent.lifecycle === 'unknown').length
  const summaryStatus = counts.running ? `${counts.running} working` : counts.failed ? `${counts.failed} failed` : stopped ? `${stopped} stopped` : idle ? `${idle} idle` : '✓ completed'
  const renderRow = ({ item }: { item: AgentEntry }) => (
    <AgentListRow agent={item} index={entries.indexOf(item)} provider={providerFor(item)} bot={bot} {...(onOpen ? { onOpen } : {})} />
  )
  return (
    <section data-testid="agent-summary" className="text-sm text-muted-foreground">
      <div className="flex items-center gap-2">
        <button type="button" aria-expanded={expanded} onClick={() => setExpanded(!expanded)}
          className="flex min-w-0 items-center gap-2 rounded-full bg-muted px-3 py-1.5 text-left hover:bg-accent">
          {/* Adapted from v1 SubagentTooltipContent.tsx:121-160 (916b5ccc1b2). */}
          <span className="flex items-center -space-x-1">
            {entries.slice(0, 3).map((a, index) => <span key={a.key} className="group/agent relative rounded-full bg-background ring-1 ring-background"><AgentAvatar agent={a} provider={providerFor(a)} bot={bot} /><span role="tooltip" className="pointer-events-none absolute bottom-full left-0 z-50 mb-2 hidden w-56 rounded-xl border border-border bg-popover p-3 text-left text-xs text-popover-foreground shadow-lg group-hover/agent:block"><span className="block truncate font-medium text-foreground">{agentName(a, index)}</span><span className="mt-1 block truncate">{[a.model, a.effort].filter(Boolean).join(' · ') || a.driver || 'Agent'}</span><span className="mt-1 block"><AgentRowStatus agent={a} /></span>{(a.summary || a.task) && <span className="mt-1 block line-clamp-3 text-muted-foreground">{a.summary || agentTask(a.task)}</span>}</span></span>)}
            {displayedTotal > 3 && <span className="ps-1 text-xs">+{displayedTotal - 3}</span>}
          </span>
          <span className="whitespace-nowrap">{counts.running ? 'Kicked off' : 'Ran'} {displayedTotal} {displayedTotal === 1 ? 'subagent' : 'subagents'}{partial ? ' loaded' : ''} · {summaryStatus}</span>
          {partial && <span className="whitespace-nowrap">· history partial</span>}
          {counts.needsYou > 0 && <span className="inline-flex items-center gap-1 whitespace-nowrap"><NeedsYouDot />{counts.needsYou} need you</span>}
          {counts.failed > 0 && <span className="whitespace-nowrap">· {counts.failed} failed</span>}
          {start !== null && <V1AgentTimeLabel startedAt={start} endedAt={end} live={counts.running > 0} />}
          <span aria-hidden="true">{expanded ? '▾' : '▸'}</span>
        </button>
        {counts.running > 0 && (onStopAll || controller) && <button type="button" aria-label="Stop all" title="Stop all" className="rounded-full p-1 hover:bg-muted" disabled={stopping || !entries.some(entry => stopTarget(entry))} onClick={onStopAll ?? (() => void stopAll())}><span aria-hidden="true">■</span></button>}
        {onViewAll && <button type="button" className="whitespace-nowrap text-foreground hover:underline" onClick={onViewAll}>View all {displayedTotal}{partial ? ' loaded' : ''}</button>}
      </div>
      {currentOutcomes.length > 0 && <p role="status">{currentOutcomes.map(outcome => `${outcome.key}: ${outcome.status}${outcome.message ? `: ${outcome.message}` : ''}`).join(' · ')}</p>}
      {expanded && <LegendList data={visibleEntries} keyExtractor={item => item.key} renderItem={renderRow}
        estimatedItemSize={48} drawDistance={64} style={{ height: Math.min(288, visibleEntries.length * 48), overflowY: 'auto' }} />}

    </section>
  )
}
