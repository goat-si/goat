import { LegendList } from '@legendapp/list/react'
import { useMemo } from 'react'
import type { BotProfile, ServerProviderEntry } from '@goat2/contracts-rs'
import { AgentAvatar } from './AgentAvatar'
import { agentName, agentTask } from './agentTitle'
import { AgentRowStatus } from './AgentListRow'
import type { AgentEntry } from './model'
import { stopTarget, type StopResult } from './stopAgents'

export function AgentsVirtualList({ entries, providers, bot, activeKey, results, pending, stopEnabled, onDetail, onOpenThread, onStop }: {
  entries: readonly AgentEntry[]; providers: readonly ServerProviderEntry[]; bot: BotProfile | null; activeKey: string | null
  results: ReadonlyMap<string, StopResult>; pending: ReadonlySet<string>; stopEnabled: boolean
  onDetail: (agent: AgentEntry) => void; onOpenThread: (threadId: string) => void; onStop: (agent: AgentEntry) => void
}) {
  const extraData = useMemo(() => ({ providers, bot, activeKey, results, pending, stopEnabled, onDetail, onOpenThread, onStop }), [providers, bot, activeKey, results, pending, stopEnabled, onDetail, onOpenThread, onStop])
  // Adapted from GOAT 1 mobile ThreadAgentsSheet.tsx and SubagentRow.tsx @916b5ccc1b2.
  const ordered = useMemo(() => [...entries.filter(agent => agent.lifecycle === 'running' || agent.lifecycle === 'queued'), ...entries.filter(agent => agent.lifecycle !== 'running' && agent.lifecycle !== 'queued')], [entries])
  return <LegendList data={ordered} keyExtractor={item => item.key} estimatedItemSize={66} drawDistance={130}
    extraData={extraData}
    style={{ height: '100%', minHeight: 180, overflowY: 'auto' }}
    renderItem={({ item: agent }) => {
      const label = agentName(agent, entries.indexOf(agent))
      const task = agentTask(agent.task)
      const result = results.get(agent.key)
      const working = agent.lifecycle === 'running' || agent.lifecycle === 'queued'
      const index = ordered.indexOf(agent)
      const previous = ordered[index - 1]
      const heading = index === 0 || (previous && (previous.lifecycle === 'running' || previous.lifecycle === 'queued') !== working)
      return <>{heading && <div className="px-3 pt-3 text-xs font-medium text-muted-foreground">{working ? 'Working' : 'Completed'}</div>}<div data-agent-row={agent.key} title={[agent.model, agent.effort].filter(Boolean).join(' · ') || undefined} className={`group relative flex min-w-0 overflow-hidden items-center gap-2 px-3 py-2 text-sm ${activeKey === agent.key ? 'bg-muted' : ''}`}>
        <AgentAvatar agent={agent} provider={providers.find(p => p.instanceId === agent.providerInstanceId) ?? null} bot={bot} />
        <button type="button" className="min-w-0 flex-1 text-left" aria-label={`Details for ${label}`} onClick={() => onDetail(agent)}>
          <span className="block truncate font-medium text-foreground">{label}</span>
          <span className="block truncate text-xs text-muted-foreground">{task}</span>{result && <span className="text-xs text-muted-foreground">{result.status}{result.message ? `: ${result.message}` : ''}</span>}
        </button>
        <AgentRowStatus agent={agent} {...(stopEnabled && agent.canStop && stopTarget(agent) ? { action: <button type="button" disabled={pending.has(agent.key) || result?.status === 'stopped'} title={`Stop ${label}`} onClick={() => onStop(agent)} aria-label={`Stop ${label}`}>{pending.has(agent.key) ? '…' : '■'}</button> } : {})} />

      </div></>
    }} />
}
