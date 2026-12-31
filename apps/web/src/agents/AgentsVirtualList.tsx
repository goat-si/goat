import { LegendList } from '@legendapp/list/react'
import { useState, type ReactNode } from 'react'
import type { BotProfile, ServerProviderEntry } from '@goat2/contracts-rs'
import { useWebT, webT, type WebTranslationKey } from '../i18n/index.ts'
import { AgentAvatar } from './AgentAvatar'
import { agentName, agentTask } from './agentTitle'
import { AgentRowStatus } from './AgentListRow'
import type { AgentEntry } from './model'
import { stopTarget, type StopResult } from './stopAgents'

export const AGENT_SEARCH_THRESHOLD = 6

export type AgentListGroup = 'attention' | 'failed' | 'working' | 'stopped' | 'completed' | 'other'

export const AGENT_GROUP_ORDER: readonly AgentListGroup[] = [
  'attention',
  'failed',
  'working',
  'stopped',
  'completed',
  'other',
]

export const AGENT_GROUP_LABELS: Readonly<Record<AgentListGroup, string>> = {
  attention: 'Needs attention',
  failed: 'Failed',
  working: 'Working',
  stopped: 'Stopped',
  completed: 'Completed',
  other: 'Status unavailable',
}

const AGENT_GROUP_LABEL_KEYS: Readonly<Record<AgentListGroup, WebTranslationKey>> = {
  attention: 'agents.group.attention',
  failed: 'agents.group.failed',
  working: 'agents.group.working',
  stopped: 'agents.group.stopped',
  completed: 'agents.group.completed',
  other: 'agents.group.other',
}

function StopIcon() {
  return (
    <svg width="10" height="10" viewBox="0 0 12 12" aria-hidden="true" className="shrink-0">
      <rect x="2" y="2" width="8" height="8" rx="1.5" fill="currentColor" />
    </svg>
  )
}

function PendingStopIcon() {
  return (
    <svg width="12" height="12" viewBox="0 0 16 16" aria-hidden="true" className="shrink-0">
      <circle cx="4" cy="8" r="1.25" fill="currentColor" />
      <circle cx="8" cy="8" r="1.25" fill="currentColor" />
      <circle cx="12" cy="8" r="1.25" fill="currentColor" />
    </svg>
  )
}

export function agentListGroup(agent: AgentEntry): AgentListGroup {
  if (agent.needsYou) return 'attention'
  switch (agent.lifecycle) {
    case 'failed':
      return 'failed'
    case 'running':
    case 'queued':
      return 'working'
    case 'interrupted':
      return 'stopped'
    case 'done':
      return 'completed'
    default:
      return 'other'
  }
}

export function orderAgentsForList(entries: readonly AgentEntry[]): AgentEntry[] {
  const buckets: Record<AgentListGroup, AgentEntry[]> = {
    attention: [],
    failed: [],
    working: [],
    stopped: [],
    completed: [],
    other: [],
  }
  for (const agent of entries) {
    buckets[agentListGroup(agent)].push(agent)
  }
  const ordered: AgentEntry[] = []
  for (const group of AGENT_GROUP_ORDER) {
    ordered.push(...buckets[group])
  }
  return ordered
}

export function matchesAgentQuery(agent: AgentEntry, entryIndex: number, normalizedQuery: string): boolean {
  if (!normalizedQuery) return true
  const group = agentListGroup(agent)
  const fields: Array<string | null | undefined> = [
    agentName(agent, entryIndex),
    agent.title,
    agent.task,
    agent.model,
    agent.effort,
    agent.lifecycle,
    AGENT_GROUP_LABELS[group],
    webT(AGENT_GROUP_LABEL_KEYS[group]),
  ]
  if (agent.waiting) fields.push('waiting', webT('agents.row.status.waiting'))
  if (agent.needsYou) fields.push('waiting', 'needs you')
  if (agent.lifecycle === 'interrupted') fields.push('stopped')
  if (agent.lifecycle === 'done') fields.push('finished', 'completed')
  if (agent.lifecycle === 'unknown') fields.push('idle', 'unavailable')
  return fields.some(value => value?.toLowerCase().includes(normalizedQuery))
}

export function AgentsVirtualList({ historyIncomplete, entries, providers, bot, activeKey, results, pending, stopEnabled, toolbarAction, runningCount, onDetail, onOpenThread, onStop }: {
  entries: readonly AgentEntry[]; providers: readonly ServerProviderEntry[]; bot: BotProfile | null; activeKey: string | null
  results: ReadonlyMap<string, StopResult>; pending: ReadonlySet<string>; stopEnabled: boolean
  toolbarAction?: ReactNode; runningCount?: number; historyIncomplete?: boolean
  onDetail: (agent: AgentEntry) => void; onOpenThread: (threadId: string) => void; onStop: (agent: AgentEntry) => void
}) {
  const tr = useWebT()
  const [query, setQuery] = useState('')
  const showSearch = historyIncomplete || entries.length > AGENT_SEARCH_THRESHOLD
  const normalizedQuery = showSearch ? query.trim().toLowerCase() : ''

  const entryIndexByKey = (() => {
    const map = new Map<string, number>()
    for (let i = 0; i < entries.length; i++) {
      const entry = entries[i]
      if (entry) map.set(entry.key, i)
    }
    return map
  })()

  const ordered = orderAgentsForList(entries)
  const visible = normalizedQuery
    ? ordered.filter(agent => matchesAgentQuery(agent, entryIndexByKey.get(agent.key) ?? 0, normalizedQuery))
    : ordered

  const extraData = { providers, bot, activeKey, results, pending, stopEnabled, entryIndexByKey, visible, onDetail, onOpenThread, onStop, tr }

  return (
    <div className="flex h-full min-h-0 flex-col">
      {(showSearch || toolbarAction) && (
        <div className="flex shrink-0 items-center gap-2 border-b border-border px-3 py-2">
          {showSearch ? (
            <div className="flex min-w-0 flex-1 items-center gap-1.5 rounded-lg border border-border bg-background px-2.5 py-1 text-xs focus-within:border-foreground/30 focus-within:ring-1 focus-within:ring-ring">
              <input
                type="search"
                value={query}
                onChange={event => setQuery(event.target.value)}
                placeholder={tr('agents.filterPlaceholder')}
                aria-label={tr('agents.filterAria')}
                className="min-w-0 flex-1 bg-transparent text-xs text-foreground placeholder:text-muted-foreground outline-none focus-visible:outline-none"
              />
              {normalizedQuery && (
                <span className="shrink-0 tabular-nums text-muted-foreground" data-agent-filter-count="">
                  {visible.length} / {ordered.length}
                </span>
              )}
              {query && (
                <button
                  type="button"
                  onClick={() => setQuery('')}
                  aria-label={tr('agents.clearFilter')}
                  className="shrink-0 rounded-sm px-1 text-xs text-muted-foreground hover:text-foreground outline-none focus-visible:ring-1 focus-visible:ring-ring"
                >
                  {tr('agents.clear')}
                </button>
              )}
            </div>
          ) : (
            <span className="min-w-0 flex-1 text-xs tabular-nums text-muted-foreground">
              {runningCount && runningCount > 0 ? `${runningCount} ${tr('agents.status.working').toLowerCase()}` : ''}
            </span>
          )}
          {toolbarAction}
        </div>
      )}
      {normalizedQuery && visible.length === 0 ? (
        <div className="flex flex-col items-start gap-2 p-3 text-xs text-muted-foreground" role="status">
          <p>{historyIncomplete ? tr('agents.surface.historyIncomplete') : tr('agents.noMatches', { query: query.trim() })}</p>
          <button
            type="button"
            onClick={() => setQuery('')}
            className="rounded-sm border border-border px-2 py-1 text-foreground hover:bg-muted focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
          >
            {tr('agents.clearFilter')}
          </button>
        </div>
      ) : (
        <div className="min-h-0 flex-1">
          <LegendList
            data={visible}
            keyExtractor={item => item.key}
            estimatedItemSize={66}
            drawDistance={130}
            extraData={extraData}
            style={{ height: '100%', minHeight: 180, overflowY: 'auto' }}
            renderItem={({ item: agent, index }) => {
              const label = (!agent.canOpenDetail && agent.title) || agentName(agent, entryIndexByKey.get(agent.key) ?? 0)
              const task = !agent.canOpenDetail ? tr('agents.graph.launch') : agentTask(agent.task)
              const result = results.get(agent.key)
              const group = agentListGroup(agent)
              const previous = index > 0 ? visible[index - 1] : undefined
              const heading = index === 0 || (previous !== undefined && agentListGroup(previous) !== group)
              return (
                <>
                  {heading && (
                    <div data-agent-group-heading={group} className="px-3 pt-3 pb-1 text-xs font-medium text-muted-foreground">
                      {tr(AGENT_GROUP_LABEL_KEYS[group])}
                    </div>
                  )}
                  <div
                    data-agent-row={agent.key}
                    className={`group relative mx-1.5 flex min-w-0 overflow-hidden items-center gap-2.5 rounded-lg px-2 py-2 text-sm transition-colors hover:bg-accent ${activeKey === agent.key ? 'bg-accent/70' : ''}`}
                  >
                    <AgentAvatar agent={agent} provider={providers.find(p => p.instanceId === agent.providerInstanceId) ?? null} bot={bot} />
                    <button
                      type="button"
                      className="min-w-0 flex-1 rounded-sm text-left outline-none focus-visible:ring-1 focus-visible:ring-ring"
                      aria-label={agent.canOpenDetail ? tr('agents.detailsFor', { name: label }) : tr('lineage.launched.openAria', { title: label })}
                      onClick={() => onDetail(agent)}
                    >
                      <span className="block truncate font-medium text-foreground">{label}</span>
                      <span className="block truncate text-xs text-muted-foreground">{task}</span>
                      {result && <span className="text-xs text-muted-foreground">{result.status}{result.message ? `: ${result.message}` : ''}</span>}
                    </button>
                    <div className="flex shrink-0 flex-col items-end gap-0.5">
                      <AgentRowStatus
                        agent={agent}
                        {...(stopEnabled && agent.canStop && stopTarget(agent)
                          ? {
                              action: (
                                <button
                                  type="button"
                                  disabled={pending.has(agent.key) || result?.status === 'stopped'}
                                  onClick={() => onStop(agent)}
                                  aria-label={tr('agents.stopAgent', { name: label })}
                                  className="inline-flex h-6 w-6 items-center justify-center rounded-md border border-transparent text-muted-foreground hover:bg-muted hover:text-foreground outline-none focus-visible:ring-1 focus-visible:ring-ring disabled:opacity-40"
                                >
                                  {pending.has(agent.key) ? <PendingStopIcon /> : <StopIcon />}
                                </button>
                              ),
                            }
                          : {})}
                      />
                      {agent.model && (
                        <span className="max-w-28 truncate text-xs leading-4 text-muted-foreground/80">
                          {agent.model}
                        </span>
                      )}
                    </div>
                  </div>
                </>
              )
            }}
          />
        </div>
      )}
    </div>
  )
}
