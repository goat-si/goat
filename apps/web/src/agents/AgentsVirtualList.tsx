import { LegendList } from '@legendapp/list/react'
import { useMemo } from 'react'
import type { BotProfile, ServerProviderEntry } from '@goat2/contracts-rs'
import { AgentAvatar } from './AgentAvatar'
import { agentName, agentTask } from './agentTitle'
import { AgentRowStatus } from './AgentListRow'
import type { AgentEntry } from './model'
import { stopTarget, type StopResult } from './stopAgents'

export function AgentsVirtualList({ entries, providers, bot, selected, activeKey, results, pending, stopEnabled, onSelect, onDetail, onOpenThread, onStop }: {
  entries: AgentEntry[]; providers: readonly ServerProviderEntry[]; bot: BotProfile | null; selected: ReadonlySet<string>; activeKey: string | null
  results: ReadonlyMap<string, StopResult>; pending: ReadonlySet<string>; stopEnabled: boolean
  onSelect: (key: string, checked: boolean) => void; onDetail: (agent: AgentEntry) => void; onOpenThread: (threadId: string) => void; onStop: (agent: AgentEntry) => void
}) {
  const extraData = useMemo(() => ({ providers, bot, selected, activeKey, results, pending, stopEnabled, onSelect, onDetail, onOpenThread, onStop }), [providers, bot, selected, activeKey, results, pending, stopEnabled, onSelect, onDetail, onOpenThread, onStop])
  return <LegendList data={entries} keyExtractor={item => item.key} estimatedItemSize={66} drawDistance={130}
    extraData={extraData}
    style={{ height: '100%', minHeight: 180, overflowY: 'auto' }}
    renderItem={({ item: agent }) => {
      const label = agentName(agent, entries.indexOf(agent))
      const task = agentTask(agent.task)
      const result = results.get(agent.key)
      return <div data-agent-row={agent.key} title={[agent.model, agent.effort].filter(Boolean).join(' · ') || undefined} className={`flex min-w-0 items-center gap-2 border-b border-border px-3 py-2 text-sm ${activeKey === agent.key ? 'bg-muted' : ''}`}>
        <input type="checkbox" style={{ accentColor: 'currentColor' }} aria-label={`Select ${label}`} checked={selected.has(agent.key)} onChange={event => onSelect(agent.key, event.target.checked)} />
        <AgentAvatar agent={agent} provider={providers.find(p => p.instanceId === agent.providerInstanceId) ?? null} bot={bot} />
        <button type="button" className="min-w-0 flex-1 text-left" aria-label={`Details for ${label}`} onClick={() => onDetail(agent)}>
          <span className="block truncate font-medium text-foreground">{label}</span>
          <span className="block truncate text-xs text-muted-foreground">{task}</span>{result && <span className="text-xs text-muted-foreground">{result.status}{result.message ? `: ${result.message}` : ''}</span>}
        </button>
        <AgentRowStatus agent={agent} />
        {agent.canOpen && agent.childThreadId && <button type="button" onClick={() => onOpenThread(agent.childThreadId!)} aria-label={`Open ${label} thread`}>Open</button>}
        {stopEnabled && (agent.canStop || (!agent.runId && agent.lifecycle === 'running')) && <span className="flex flex-col items-end"><button type="button" disabled={!stopTarget(agent) || pending.has(agent.key) || result?.status === 'stopped'} title={!agent.runId ? 'No active run is known' : undefined} onClick={() => onStop(agent)} aria-label={`Stop ${label}`}>{pending.has(agent.key) ? 'Stopping…' : result?.status === 'stopping' ? 'Retry stop' : 'Stop'}</button>{!agent.runId && <span className="text-xs text-muted-foreground">No active run is known</span>}</span>}
      </div>
    }} />
}
