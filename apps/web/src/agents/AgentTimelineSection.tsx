import { goatBotPreviewText } from "@goat2/client/goat-bot-preview-text";
import { useState } from 'react'
import { LegendList } from '@legendapp/list/react'
import { V1AgentTimeLabel } from '../surfaces.ts'
import { HintTooltip } from '../HintTooltip.tsx'
import type { BotProfile, ServerProviderEntry } from '@goat2/contracts-rs'
import { useWebT, type WebTranslationKey } from '../i18n/index.ts'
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
  const t = useWebT()
  const [local, setLocal] = useState(false)
  const controller = stopAgents ? new StopAgentsController(stopAgents) : null
  const [stopping, setStopping] = useState(false)
  const [outcomes, setOutcomes] = useState<(StopResult & { runId: string | null })[]>([])
  const currentOutcomes = outcomes.filter(outcome => projection.entries.some(entry => entry.key === outcome.key && entry.runId === outcome.runId))
  if (currentOutcomes.length !== outcomes.length) setOutcomes(currentOutcomes)
  const stopAll = async () => {
    if (!controller || stopping) return
    setStopping(true)
    const runs = new Map(projection.entries.map(entry => [entry.key, entry.runId]))
    try { setOutcomes((await controller.stop(projection.entries)).map(result => ({ ...result, runId: runs.get(result.key) ?? null }))) }
    catch (error) { setStopping(false); throw error }
    setStopping(false)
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
  const summaryStatus = counts.running ? t('agents.summary.working', { count: counts.running }) : counts.failed ? t('agents.summary.failed', { count: counts.failed }) : stopped ? t('agents.summary.stopped', { count: stopped }) : idle ? t('agents.summary.idle', { count: idle }) : t('agents.summary.completed')
  const summaryKey: WebTranslationKey = counts.running
    ? (partial ? (displayedTotal === 1 ? 'agents.summary.kickedOffLoadedOne' : 'agents.summary.kickedOffLoadedOther') : (displayedTotal === 1 ? 'agents.summary.kickedOffOne' : 'agents.summary.kickedOffOther'))
    : (partial ? (displayedTotal === 1 ? 'agents.summary.ranLoadedOne' : 'agents.summary.ranLoadedOther') : (displayedTotal === 1 ? 'agents.summary.ranOne' : 'agents.summary.ranOther'))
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
            {entries.slice(0, 3).map((a, index) => <span key={a.key} className="group/agent relative rounded-full bg-background ring-1 ring-background"><AgentAvatar agent={a} provider={providerFor(a)} bot={bot} /><span role="tooltip" className="pointer-events-none absolute bottom-full left-0 z-50 mb-2 hidden w-56 rounded-xl border border-border bg-popover p-3 text-left text-xs text-popover-foreground shadow-lg group-hover/agent:block"><span className="block truncate font-medium text-foreground">{agentName(a, index)}</span><span className="mt-1 block truncate">{[a.model, a.effort].filter(Boolean).join(' · ') || a.driver || t('agents.fallbackName')}</span><span className="mt-1 block"><AgentRowStatus agent={a} /></span>{(a.summary || a.task) && <span className="mt-1 block line-clamp-3 text-muted-foreground">{goatBotPreviewText(a.summary ?? "") || agentTask(a.task)}</span>}</span></span>)}
            {displayedTotal > 3 && <span className="ps-1 text-xs">+{displayedTotal - 3}</span>}
          </span>
          <span className="whitespace-nowrap">{t(summaryKey, { count: displayedTotal })} · {summaryStatus}</span>
          {partial && <span className="whitespace-nowrap">· {t('agents.summary.historyPartial')}</span>}
          {counts.needsYou > 0 && <span className="inline-flex items-center gap-1 whitespace-nowrap"><NeedsYouDot />{t('agents.chip.needYou', { count: counts.needsYou })}</span>}
          {counts.failed > 0 && <span className="whitespace-nowrap">· {t('agents.summary.failed', { count: counts.failed })}</span>}
          {start !== null && <V1AgentTimeLabel startedAt={start} endedAt={end} live={counts.running > 0} />}
          <span aria-hidden="true">{expanded ? '▾' : '▸'}</span>
        </button>
        {counts.running > 0 && (onStopAll || controller) && <HintTooltip label={t('agents.stopAll')}><button type="button" aria-label={t('agents.stopAll')} className="rounded-full p-1 hover:bg-muted" disabled={stopping || !entries.some(entry => stopTarget(entry))} onClick={onStopAll ?? (() => void stopAll())}><span aria-hidden="true">■</span></button></HintTooltip>}
        {onViewAll && <button type="button" className="whitespace-nowrap text-foreground hover:underline" onClick={onViewAll}>{t(partial ? 'agents.viewAllLoaded' : 'agents.viewAll', { count: displayedTotal })}</button>}
      </div>
      {currentOutcomes.length > 0 && <p role="status">{currentOutcomes.map(outcome => `${outcome.key}: ${outcome.status}${outcome.message ? `: ${outcome.message}` : ''}`).join(' · ')}</p>}
      {expanded && <LegendList data={visibleEntries} keyExtractor={item => item.key} renderItem={renderRow}
        estimatedItemSize={48} drawDistance={64} style={{ height: Math.min(288, visibleEntries.length * 48), overflowY: 'auto' }} />}

    </section>
  )
}
