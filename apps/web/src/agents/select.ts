import type { AgentEntry, AgentLifecycle, AgentOrigin } from './model'

export const INLINE_AGENT_LIMIT = 3
export const EXPANDED_RUNNING_LIMIT = 12

export function agentPresentation(total: number): 'inline' | 'summary' | 'overflow' {
  return total <= INLINE_AGENT_LIMIT ? 'inline' : total <= EXPANDED_RUNNING_LIMIT ? 'summary' : 'overflow'
}

function priority(agent: AgentEntry): number {
  if (agent.needsYou) return 0
  if (agent.lifecycle === 'failed') return 1
  if (agent.lifecycle === 'running') return 2
  if (agent.lifecycle === 'done') return 3
  return 4
}

export function compareAgents(a: AgentEntry, b: AgentEntry): number {
  const rank = priority(a) - priority(b)
  if (rank) return rank
  if (a.lifecycle === b.lifecycle && a.lifecycle === 'running') {
    const time = (a.createdAt ?? Infinity) - (b.createdAt ?? Infinity)
    if (time) return time
  }
  if (a.lifecycle === b.lifecycle && a.lifecycle === 'done') {
    const time = (b.updatedAt ?? -Infinity) - (a.updatedAt ?? -Infinity)
    if (time) return time
  }
  return a.key < b.key ? -1 : a.key > b.key ? 1 : 0
}

export function expandedAgents(entries: readonly AgentEntry[]): { entries: AgentEntry[]; doneCount: number } {
  const sorted = [...entries].sort(compareAgents)
  const seen = new Set<string>()
  const unique = sorted.filter((entry) => {
    if (seen.has(entry.key)) return false
    seen.add(entry.key)
    return true
  })
  const attention = unique.filter((entry) => entry.needsYou || entry.lifecycle === 'failed')
  const doneCount = unique.filter((entry) => entry.lifecycle === 'done' && !entry.needsYou).length
  if (unique.length <= EXPANDED_RUNNING_LIMIT) {
    return { entries: unique.filter((entry) => entry.lifecycle !== 'done' || entry.needsYou), doneCount }
  }
  const running = unique.filter((entry) => entry.lifecycle === 'running' && !entry.needsYou).slice(0, EXPANDED_RUNNING_LIMIT)
  return { entries: [...attention, ...running], doneCount }
}

export type AgentStatusFilter = 'all' | 'running' | 'needsYou' | 'failed' | 'done' | 'interrupted'
export type AgentOriginFilter = 'all' | AgentOrigin

export function filterAgents(entries: readonly AgentEntry[], filters: { search?: string; status?: AgentStatusFilter; origin?: AgentOriginFilter }): AgentEntry[] {
  const query = filters.search?.trim().toLowerCase() ?? ''
  return entries.filter((entry) => {
    const status = filters.status ?? 'all'
    if (status === 'needsYou' ? !entry.needsYou : status !== 'all' && entry.lifecycle !== (status as AgentLifecycle)) return false
    if (filters.origin && filters.origin !== 'all' && entry.origin !== filters.origin) return false
    return !query || [entry.title, entry.task, entry.providerInstanceId, entry.model, entry.summary].some((value) => value?.toLowerCase().includes(query))
  }).sort(compareAgents)
}
