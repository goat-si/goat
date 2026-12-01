import { useEffect, useMemo, useRef, useState } from 'react'
import type { BotProfile, ServerProviderEntry } from '@goat2/contracts-rs'
import { AgentDetail, type LoadAgentDetail } from './AgentDetail'
import { AgentsVirtualList } from './AgentsVirtualList'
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
  const active = projection.entries.find(entry => entry.key === activeKey) ?? null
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
      <div className="flex items-center justify-between gap-2"><h1 className="font-semibold">Agents {projection.entries.length}</h1>{controller && projection.entries.some(entry => stopTarget(entry)) && <button type="button" aria-label="Stop all" title="Stop all" onClick={() => void submit(projection.entries)}>■</button>}</div>
      {partial && <p className="text-muted-foreground">Native history is incomplete.</p>}
      {projection.stale && <p className="text-muted-foreground">Agent information may be out of date.</p>}
      {pending.size > 0 && <p role="status">Stopping {pending.size} {pending.size === 1 ? 'agent' : 'agents'}…</p>}
      {results.size > 0 && <p role="status" className="text-muted-foreground">{(['stopped', 'stopping', 'not_running', 'unsupported', 'failed'] as const).map(status => ({ status, count: [...results.values()].filter(result => result.status === status).length })).filter(item => item.count).map(item => `${item.count} ${item.status.replace('_', ' ')}`).join(' · ')}</p>}
    </header>
    {error && <div role="alert" className="p-3 text-sm">Could not load agents: {error} {partial && onRetryHistory && <button type="button" className="underline" onClick={onRetryHistory}>Retry history</button>}</div>}
    {projection.loading && <p role="status" className="p-3 text-sm">Loading agents…</p>}
    {!projection.loading && !error && entries.length === 0 && <p className="p-3 text-sm text-muted-foreground">{partial ? 'No agents loaded yet; history is incomplete.' : 'No agents in this thread.'}</p>}
    <div className="relative flex min-h-0 flex-1">
      <div className={`min-h-0 min-w-0 w-full overflow-hidden ${active ? 'invisible pointer-events-none absolute inset-0' : ''}`}>
        <AgentsVirtualList entries={entries} providers={providers} bot={bot} activeKey={activeKey} results={results} pending={pending} stopEnabled={!!controller} onDetail={agent => setActiveKey(agent.key)} onOpenThread={onOpenThread} onStop={agent => void submit([agent])} />
      </div>
      {active && <AgentDetail key={JSON.stringify([active.key, active.runId])} agent={active} agentCount={entries.length} visible={visible} loadDetail={loadDetail} {...(sendMessage ? { sendMessage } : {})} {...(onOpenAgent ? { onFullView: () => onOpenAgent(active) } : {})} onBack={() => setActiveKey(null)} onOpenThread={onOpenThread} />}
      {active && wide && <aside className="flex w-56 shrink-0 flex-col border-l border-border"><button type="button" className="p-3 text-left text-sm" onClick={() => setSiblingsOpen(value => !value)} aria-expanded={siblingsOpen}>Agents ({entries.length})</button>{siblingsOpen && <div className="min-h-0 flex-1"><AgentsVirtualList entries={entries} providers={providers} bot={bot} activeKey={activeKey} results={results} pending={pending} stopEnabled={!!controller} onDetail={agent => setActiveKey(agent.key)} onOpenThread={onOpenThread} onStop={agent => void submit([agent])} /></div>}</aside>}
    </div>
  </section>
}
