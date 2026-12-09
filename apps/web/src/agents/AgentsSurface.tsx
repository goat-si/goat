import { useEffect, useMemo, useRef, useState } from 'react'
import type { BotProfile, ServerProviderEntry } from '@goat2/contracts-rs'
import { useWebT } from '../i18n/index.ts'
import { AgentDetail, type LoadAgentDetail } from './AgentDetail'
import { AgentsVirtualList, orderAgentsForList } from './AgentsVirtualList'
import type { AgentEntry, AgentProjection } from './model'
import { StopAgentsController, stopTarget, type StopAgentsPort, type StopResult } from './stopAgents'

export interface AgentsSurfaceProps {
  projection: AgentProjection
  providers: readonly ServerProviderEntry[]
  bot?: BotProfile | null
  visible: boolean
  onOpenThread: (threadId: string) => void
  loadDetail: LoadAgentDetail
  onOpenAgent?: (agent: AgentEntry) => void
  sendMessage?: (threadId: string, text: string) => Promise<void>
  stopAgents?: StopAgentsPort
  error?: string | null
  onRetryHistory?: () => void
  selectedAgentKey?: string | null
  selectionRevision?: number
}

const STOP_RESULT_KEYS = {
  stopped: 'agents.surface.result.stopped',
  stopping: 'agents.surface.result.stopping',
  not_running: 'agents.surface.result.notRunning',
  unsupported: 'agents.surface.result.unsupported',
  failed: 'agents.surface.result.failed',
} as const

export function AgentsSurface({ projection, providers, bot = null, visible, onOpenThread, loadDetail, sendMessage, onOpenAgent, stopAgents, error, onRetryHistory, selectedAgentKey = null, selectionRevision }: AgentsSurfaceProps) {
  const t = useWebT()
  const [activeKey, setActiveKey] = useState<string | null>(selectedAgentKey)
  // A new selection from outside (another key, or the same key picked again: a new revision) wins during render.
  const [appliedSelection, setAppliedSelection] = useState({ key: selectedAgentKey, revision: selectionRevision })
  if (appliedSelection.key !== selectedAgentKey || appliedSelection.revision !== selectionRevision) {
    setAppliedSelection({ key: selectedAgentKey, revision: selectionRevision })
    setActiveKey(selectedAgentKey)
  }
  const [pending, setPending] = useState<Set<string>>(() => new Set())
  const pendingRef = useRef(new Set<string>())
  const [outcomes, setOutcomes] = useState<Map<string, { runId: string | null; result: StopResult }>>(() => new Map())
  const mounted = useRef(true)
  useEffect(() => { mounted.current = true; return () => { mounted.current = false } }, [])
  const controller = useMemo(() => stopAgents ? new StopAgentsController(stopAgents) : null, [stopAgents])
  const entries = projection.entries
  const orderedEntries = orderAgentsForList(entries)
  const activeIndex = activeKey ? orderedEntries.findIndex(entry => entry.key === activeKey) : -1
  const active = activeIndex >= 0 ? (orderedEntries[activeIndex] ?? null) : null
  const previousAgent = activeIndex > 0 ? (orderedEntries[activeIndex - 1] ?? null) : null
  const nextAgent = activeIndex >= 0 && activeIndex < orderedEntries.length - 1 ? (orderedEntries[activeIndex + 1] ?? null) : null
  const results = useMemo(() => new Map(projection.entries.flatMap(entry => {
    const outcome = outcomes.get(entry.key)
    return outcome && outcome.runId === entry.runId ? [[entry.key, outcome.result] as const] : []
  })), [projection.entries, outcomes])
  const submit = async (candidates: readonly AgentEntry[]) => {
    if (!controller) return
    const snapshot = candidates.filter(entry => stopTarget(entry) && !pendingRef.current.has(entry.key) && results.get(entry.key)?.status !== 'stopped')
    if (!snapshot.length) return
    snapshot.forEach(entry => pendingRef.current.add(entry.key))
    setPending(new Set(pendingRef.current))
    const response = await controller.stop(snapshot)
    snapshot.forEach(entry => pendingRef.current.delete(entry.key))
    if (!mounted.current) return
    setPending(new Set(pendingRef.current))
    setOutcomes(previous => {
      const next = new Map(previous)
      for (const result of response) next.set(result.key, { runId: snapshot.find(entry => entry.key === result.key)?.runId ?? null, result })
      return next
    })
  }
  if (!visible) return null
  const partial = !projection.complete || projection.nativeAgentsTruncated || projection.nativeAgentsDropped > 0
  const canStopAll = Boolean(controller && projection.entries.some(entry => stopTarget(entry)))
  const hasNotice = partial || projection.stale || pending.size > 0 || results.size > 0
  const stopAllButton = canStopAll ? (
    <button
      type="button"
      aria-label={t('agents.stopAll')}
      className="inline-flex size-7 shrink-0 items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-accent hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
      onClick={() => void submit(projection.entries)}
    >
      <svg aria-hidden="true" viewBox="0 0 12 12" className="size-3 fill-current">
        <rect x="2" y="2" width="8" height="8" rx="1.5" />
      </svg>
    </button>
  ) : null
  const activeProvider = active ? (providers.find(p => p.instanceId === active.providerInstanceId) ?? null) : null
  return <section aria-label={t('agents.surfaceAria')} className="flex h-full min-h-0 flex-col bg-background text-foreground">
    {hasNotice && (
      <div className="shrink-0 space-y-1 border-b border-border px-3 py-2 text-xs text-muted-foreground">
        {partial && <p>{t('agents.surface.historyIncomplete')}</p>}
        {projection.stale && <p>{t('agents.surface.stale')}</p>}
        {pending.size > 0 && <p role="status" className="text-foreground">{t(pending.size === 1 ? 'agents.surface.stoppingOne' : 'agents.surface.stoppingOther', { count: pending.size })}</p>}
        {results.size > 0 && <p role="status">{(['stopped', 'stopping', 'not_running', 'unsupported', 'failed'] as const).map(status => ({ status, count: [...results.values()].filter(result => result.status === status).length })).filter(item => item.count).map(item => t(STOP_RESULT_KEYS[item.status], { count: item.count })).join(' · ')}</p>}
      </div>
    )}
    {error && <div role="alert" className="shrink-0 border-b border-border px-3 py-2 text-xs">{t('agents.surface.loadError', { message: error })} {partial && onRetryHistory && <button type="button" className="underline" onClick={onRetryHistory}>{t('agents.surface.retryHistory')}</button>}</div>}
    {projection.loading && (
      <div
        role="status"
        aria-label={t('agents.surface.loadingAria')}
        data-agents-loading-skeleton=""
        className="space-y-2 p-3"
      >
        <span className="sr-only">{t('agents.surface.loading')}</span>
        {[0, 1, 2].map(index => (
          <div key={index} className="flex items-center gap-2 rounded-lg px-2 py-1.5">
            <span aria-hidden="true" className="size-4 shrink-0 animate-pulse rounded-full bg-muted" />
            <div className="min-w-0 flex-1 space-y-1">
              <span aria-hidden="true" className="block h-3.5 w-1/3 animate-pulse rounded bg-muted" />
              <span aria-hidden="true" className="block h-3 w-2/3 animate-pulse rounded bg-muted" />
            </div>
            <span aria-hidden="true" className="h-3 w-12 shrink-0 animate-pulse rounded bg-muted" />
          </div>
        ))}
      </div>
    )}
    {!projection.loading && !error && entries.length === 0 && (
      <div data-agents-empty-state="" className="m-auto max-w-xs space-y-2 px-6 py-8 text-center text-sm text-muted-foreground">
        <p className="font-medium text-foreground">
          {t(partial ? 'agents.surface.emptyPartialTitle' : 'agents.surface.emptyTitle')}
        </p>
        <p className="text-xs leading-relaxed">
          {t(partial ? 'agents.surface.emptyPartialBody' : 'agents.surface.emptyBody')}
        </p>
        {partial && onRetryHistory && (
          <button
            type="button"
            onClick={onRetryHistory}
            className="inline-flex h-7 items-center rounded-md border border-border px-2.5 text-xs font-medium text-foreground transition-colors hover:bg-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
          >
            {t('agents.surface.retryHistory')}
          </button>
        )}
      </div>
    )}
    <div className="relative flex min-h-0 flex-1">
      <div className={`min-h-0 min-w-0 w-full overflow-hidden ${active ? 'invisible pointer-events-none absolute inset-0' : ''}`}>
        <AgentsVirtualList entries={entries} providers={providers} bot={bot} activeKey={activeKey} results={results} pending={pending} stopEnabled={!!controller} toolbarAction={stopAllButton} runningCount={projection.counts.running} onDetail={agent => setActiveKey(agent.key)} onOpenThread={onOpenThread} onStop={agent => void submit([agent])} />
      </div>
      {active && (
        <AgentDetail
          key={JSON.stringify([active.key, active.runId])}
          agent={active}
          provider={activeProvider}
          agentCount={orderedEntries.length}
          agentIndex={activeIndex}
          {...(previousAgent ? { onPreviousAgent: () => setActiveKey(previousAgent.key) } : {})}
          {...(nextAgent ? { onNextAgent: () => setActiveKey(nextAgent.key) } : {})}
          visible={visible}
          loadDetail={loadDetail}
          {...(sendMessage ? { sendMessage } : {})}
          {...(onOpenAgent ? { onFullView: () => onOpenAgent(active) } : {})}
          {...(controller && active.canStop && stopTarget(active) ? { onStop: () => void submit([active]), stopping: pending.has(active.key) } : {})}
          onBack={() => setActiveKey(null)}
          onOpenThread={onOpenThread}
        />
      )}
    </div>
  </section>
}
