import { useEffect, useMemo, useRef, useState } from 'react'
import type { BotProfile, ServerProviderEntry } from '@goat2/contracts-rs'
import { AgentDetail, type LoadAgentDetail } from './AgentDetail'
import { AgentsVirtualList } from './AgentsVirtualList'
import type { AgentEntry, AgentProjection } from './model'
import { filterAgents, type AgentOriginFilter, type AgentStatusFilter } from './select'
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

export function AgentsSurface({ projection, providers, bot = null, visible, onOpenThread, loadDetail, sendMessage, onOpenAgent, stopAgents, error, onRetryHistory, selectedAgentKey = null, selectionRevision }: AgentsSurfaceProps) {
  const [search, setSearch] = useState('')
  const [status, setStatus] = useState<AgentStatusFilter>('all')
  const [origin, setOrigin] = useState<AgentOriginFilter>('all')
  const [selected, setSelected] = useState<Set<string>>(() => new Set())
  const [activeKey, setActiveKey] = useState<string | null>(selectedAgentKey)
  useEffect(() => { setActiveKey(selectedAgentKey) }, [selectedAgentKey, selectionRevision])
  const [pending, setPending] = useState<Set<string>>(() => new Set())
  const pendingRef = useRef(new Set<string>())
  const [outcomes, setOutcomes] = useState<Map<string, { runId: string | null; result: StopResult }>>(() => new Map())
  const mounted = useRef(true)
  useEffect(() => { mounted.current = true; return () => { mounted.current = false } }, [])
  const controller = useMemo(() => stopAgents ? new StopAgentsController(stopAgents) : null, [stopAgents])
  const entries = useMemo(() => filterAgents(projection.entries, { search, status, origin }), [projection.entries, search, status, origin])
  const active = projection.entries.find(entry => entry.key === activeKey) ?? null
  const results = useMemo(() => new Map(projection.entries.flatMap(entry => {
    const outcome = outcomes.get(entry.key)
    return outcome && outcome.runId === entry.runId ? [[entry.key, outcome.result] as const] : []
  })), [projection.entries, outcomes])
  const select = (key: string, checked: boolean) => setSelected(previous => {
    const next = new Set(previous)
    if (checked) next.add(key); else next.delete(key)
    return next
  })
  const allSelected = entries.length > 0 && entries.every(entry => selected.has(entry.key))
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
  return <section aria-label="Agents" className="flex h-full min-h-0 flex-col bg-background text-foreground">
    <header className="space-y-3 border-b border-border p-3 text-sm">
      <div className="flex flex-wrap items-center justify-between gap-2"><h1 className="font-semibold">Agents {projection.entries.length}{partial ? ' loaded' : ''}</h1>
        <span className="text-muted-foreground">{entries.length} shown of {projection.entries.length} represented{partial ? ' · history partial' : ''}</span></div>
      {partial && <p className="text-muted-foreground">Native history is incomplete.</p>}
      {projection.stale && <p className="text-muted-foreground">Agent information may be out of date.</p>}
      <div className="flex flex-wrap gap-2">
        <label className="min-w-32 flex-1"><span className="sr-only">Search agents</span><input aria-label="Search agents" value={search} onChange={event => setSearch(event.target.value)} placeholder="Search agents" className="w-full rounded border border-border bg-background px-2 py-1" /></label>
        <label><span className="sr-only">Status</span><select aria-label="Status" value={status} onChange={event => setStatus(event.target.value as AgentStatusFilter)} className="rounded border border-border bg-background px-2 py-1"><option value="all">All statuses</option><option value="running">Running</option><option value="needsYou">Needs you</option><option value="failed">Failed</option><option value="done">Done</option><option value="interrupted">Interrupted</option></select></label>
        <label><span className="sr-only">From</span><select aria-label="From" value={origin} onChange={event => setOrigin(event.target.value as AgentOriginFilter)} className="rounded border border-border bg-background px-2 py-1"><option value="all">From all</option><option value="app_owned">GOAT</option><option value="provider_native">Engine</option></select></label>
      </div>
      <div className="flex flex-wrap items-center gap-3"><label className="flex items-center gap-1"><input type="checkbox" style={{ accentColor: 'currentColor' }} checked={allSelected} disabled={!entries.length} onChange={event => setSelected(previous => { const next = new Set(previous); entries.forEach(entry => event.target.checked ? next.add(entry.key) : next.delete(entry.key)); return next })} /> Select all shown</label><span>{selected.size} selected</span>
        {controller && <><button type="button" disabled={!projection.entries.some(entry => selected.has(entry.key) && stopTarget(entry) && !pending.has(entry.key) && results.get(entry.key)?.status !== 'stopped')} onClick={() => void submit(projection.entries.filter(entry => selected.has(entry.key)))}>Stop selected</button><button type="button" disabled={!projection.entries.some(entry => stopTarget(entry) && !pending.has(entry.key) && results.get(entry.key)?.status !== 'stopped')} onClick={() => void submit(projection.entries)}>Stop all</button></>}</div>
      {pending.size > 0 && <p role="status">Stopping {pending.size} {pending.size === 1 ? 'agent' : 'agents'}…</p>}
      {results.size > 0 && <p role="status" className="text-muted-foreground">{(['stopped', 'stopping', 'not_running', 'unsupported', 'failed'] as const).map(status => ({ status, count: [...results.values()].filter(result => result.status === status).length })).filter(item => item.count).map(item => `${item.count} ${item.status.replace('_', ' ')}`).join(' · ')}</p>}
    </header>
    {error && <div role="alert" className="p-3 text-sm">Could not load agents: {error} {partial && onRetryHistory && <button type="button" className="underline" onClick={onRetryHistory}>Retry history</button>}</div>}
    {projection.loading && <p role="status" className="p-3 text-sm">Loading agents…</p>}
    {!projection.loading && !error && entries.length === 0 && <p className="p-3 text-sm text-muted-foreground">{projection.entries.length ? 'No agents match these filters.' : partial ? 'No agents loaded yet; history is incomplete.' : 'No agents in this thread.'}</p>}
    <div className="flex min-h-0 flex-1">
      <div className={`min-h-0 min-w-0 ${active ? 'w-1/2 border-r border-border' : 'w-full'}`}>
        <AgentsVirtualList entries={entries} providers={providers} bot={bot} selected={selected} activeKey={activeKey} results={results} pending={pending} stopEnabled={!!controller} onSelect={select} onDetail={agent => onOpenAgent ? onOpenAgent(agent) : setActiveKey(agent.key)} onOpenThread={onOpenThread} onStop={agent => void submit([agent])} />
      </div>
      {active && <AgentDetail key={JSON.stringify([active.key, active.runId])} agent={active} visible={visible} loadDetail={loadDetail} {...(sendMessage ? { sendMessage } : {})} onBack={() => setActiveKey(null)} onOpenThread={onOpenThread} />}
    </div>
  </section>
}
