import { useEffect, useMemo, useRef, useState } from 'react'
import type { BotProfile, ServerProviderEntry } from '@goat2/contracts-rs'
import { AgentDetail, type LoadAgentDetail } from './AgentDetail'
import { AgentsVirtualList, orderAgentsForList } from './AgentsVirtualList'
import type { AgentEntry, AgentProjection } from './model'
import { StopAgentsController, stopTarget, type StopAgentsPort, type StopResult } from './stopAgents'
import { observeResize } from '../v1/lib/observeResize'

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

export function AgentsSurface({ projection, providers, bot = null, visible, onOpenThread, loadDetail, sendMessage, onOpenAgent, stopAgents, error, onRetryHistory, selectedAgentKey = null, selectionRevision }: AgentsSurfaceProps) {
  const [activeKey, setActiveKey] = useState<string | null>(selectedAgentKey)
  const [wide, setWide] = useState(false)
  const [siblingsOpen, setSiblingsOpen] = useState(true)
  const panelRef = useRef<HTMLElement>(null)
  useEffect(() => {
    const panel = panelRef.current
    if (!panel) return
    // The shared observer (ratchet goat/no-raw-resize-observer): same 680px switch, unsubscribed on unmount.
    return observeResize(panel, entries => setWide((entries[0]?.contentRect.width ?? 0) >= 680))
  }, [visible])
  useEffect(() => { setActiveKey(selectedAgentKey) }, [selectedAgentKey, selectionRevision])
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
  return <section ref={panelRef} aria-label="Agents" className="flex h-full min-h-0 flex-col bg-background text-foreground">
    <header className="space-y-3 border-b border-border p-3 text-sm">
      <div className="flex items-center justify-between gap-2">
        <h1 className="font-semibold">Agents {projection.entries.length}</h1>
        {controller && projection.entries.some(entry => stopTarget(entry)) && (
          <button
            type="button"
            aria-label="Stop all"
            className="inline-flex size-8 items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-accent hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
            onClick={() => void submit(projection.entries)}
          >
            <svg aria-hidden="true" viewBox="0 0 12 12" className="size-3 fill-current">
              <rect x="2" y="2" width="8" height="8" rx="1.5" />
            </svg>
          </button>
        )}
      </div>
      {partial && <p className="text-muted-foreground">Native history is incomplete.</p>}
      {projection.stale && <p className="text-muted-foreground">Agent information may be out of date.</p>}
      {pending.size > 0 && <p role="status">Stopping {pending.size} {pending.size === 1 ? 'agent' : 'agents'}…</p>}
      {results.size > 0 && <p role="status" className="text-muted-foreground">{(['stopped', 'stopping', 'not_running', 'unsupported', 'failed'] as const).map(status => ({ status, count: [...results.values()].filter(result => result.status === status).length })).filter(item => item.count).map(item => `${item.count} ${item.status.replace('_', ' ')}`).join(' · ')}</p>}
    </header>
    {error && <div role="alert" className="p-3 text-sm">Could not load agents: {error} {partial && onRetryHistory && <button type="button" className="underline" onClick={onRetryHistory}>Retry history</button>}</div>}
    {projection.loading && (
      <div
        role="status"
        aria-label="Loading agents"
        data-agents-loading-skeleton=""
        className="space-y-2 p-3"
      >
        <span className="sr-only">Loading agents…</span>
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
      <div data-agents-empty-state="" className="space-y-2 p-4 text-sm text-muted-foreground">
        <p className="font-medium text-foreground">
          {partial ? 'No agents loaded yet' : 'No agents in this thread'}
        </p>
        <p className="text-xs leading-relaxed">
          {partial
            ? 'Native agent history is incomplete. Retry loading history to check for delegated runs.'
            : 'Subagents and delegated tasks started from this thread will appear here while they run and after they finish.'}
        </p>
        {partial && onRetryHistory && (
          <button
            type="button"
            onClick={onRetryHistory}
            className="inline-flex h-7 items-center rounded-md border border-border px-2.5 text-xs font-medium text-foreground transition-colors hover:bg-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
          >
            Retry history
          </button>
        )}
      </div>
    )}
    <div className="relative flex min-h-0 flex-1">
      <div className={`min-h-0 min-w-0 w-full overflow-hidden ${active ? 'invisible pointer-events-none absolute inset-0' : ''}`}>
        <AgentsVirtualList entries={entries} providers={providers} bot={bot} activeKey={activeKey} results={results} pending={pending} stopEnabled={!!controller} onDetail={agent => setActiveKey(agent.key)} onOpenThread={onOpenThread} onStop={agent => void submit([agent])} />
      </div>
      {active && <AgentDetail key={JSON.stringify([active.key, active.runId])} agent={active} agentCount={orderedEntries.length} agentIndex={activeIndex} {...(previousAgent ? { onPreviousAgent: () => setActiveKey(previousAgent.key) } : {})} {...(nextAgent ? { onNextAgent: () => setActiveKey(nextAgent.key) } : {})} visible={visible} loadDetail={loadDetail} {...(sendMessage ? { sendMessage } : {})} {...(onOpenAgent ? { onFullView: () => onOpenAgent(active) } : {})} onBack={() => setActiveKey(null)} onOpenThread={onOpenThread} />}
      {active && wide && <aside className="flex w-56 shrink-0 flex-col border-l border-border"><button type="button" className="p-3 text-left text-sm" onClick={() => setSiblingsOpen(value => !value)} aria-expanded={siblingsOpen}>Agents ({entries.length})</button>{siblingsOpen && <div className="min-h-0 flex-1"><AgentsVirtualList entries={entries} providers={providers} bot={bot} activeKey={activeKey} results={results} pending={pending} stopEnabled={!!controller} onDetail={agent => setActiveKey(agent.key)} onOpenThread={onOpenThread} onStop={agent => void submit([agent])} /></div>}</aside>}
    </div>
  </section>
}
