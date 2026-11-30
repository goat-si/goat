import { describe, expect, it } from 'vitest'
import type { AgentEntry } from './model'
import { agentPresentation, compareAgents, expandedAgents, filterAgents } from './select'

function agent(key: string, overrides: Partial<AgentEntry> = {}): AgentEntry {
  return { key, origin: 'app_owned', parentThreadId: 'parent', childThreadId: null, itemId: null, runId: null, driver: null, subagentId: null, title: key, task: null, providerInstanceId: null, model: null, effort: null, lifecycle: 'running', needsYou: false, createdAt: 1, updatedAt: 1, summary: null, canOpen: true, canStop: true, canOpenDetail: true, ...overrides }
}

describe('agent selection', () => {
  it.each([[1, 'inline'], [3, 'inline'], [4, 'summary'], [12, 'summary'], [13, 'overflow'], [30, 'overflow']] as const)('classifies %i agents', (count, expected) => {
    expect(agentPresentation(count)).toBe(expected)
    const result = expandedAgents(Array.from({ length: count }, (_, i) => agent(String(i).padStart(2, '0'))))
    expect(result.entries).toHaveLength(Math.min(count, 12))
  })

  it('includes every attention entry once and twelve additional running entries', () => {
    const attention = Array.from({ length: 15 }, (_, i) => agent(`attention${i}`, { needsYou: true, lifecycle: i === 0 ? 'failed' : 'running' }))
    const running = Array.from({ length: 15 }, (_, i) => agent(`run${i.toString().padStart(2, '0')}`))
    const result = expandedAgents([...attention, attention[0]!, ...running, agent('done', { lifecycle: 'done' })])
    expect(result.entries).toHaveLength(27)
    expect(new Set(result.entries.map((entry) => entry.key)).size).toBe(27)
    expect(result.entries.filter((entry) => entry.needsYou)).toHaveLength(15)
    expect(result.entries.filter((entry) => !entry.needsYou)).toHaveLength(12)
    expect(result.doneCount).toBe(1)
  })

  it('orders priorities, running oldest, done newest and stable keys', () => {
    const entries = [agent('z'), agent('a'), agent('old', { createdAt: 0 }), agent('done-old', { lifecycle: 'done', updatedAt: 1 }), agent('done-new', { lifecycle: 'done', updatedAt: 2 }), agent('failed', { lifecycle: 'failed' }), agent('attention', { needsYou: true }), agent('queued', { lifecycle: 'queued' })]
    expect(entries.sort(compareAgents).map((entry) => entry.key)).toEqual(['attention', 'failed', 'old', 'a', 'z', 'done-new', 'done-old', 'queued'])
  })

  it('filters by search, status and origin without mutating the source', () => {
    const entries = [agent('one', { needsYou: true, task: 'Inspect code' }), agent('two', { origin: 'provider_native', lifecycle: 'failed', model: 'Model X' }), agent('three', { lifecycle: 'done' }), agent('four', { lifecycle: 'interrupted' })]
    expect(filterAgents(entries, { status: 'needsYou', search: 'CODE' }).map((e) => e.key)).toEqual(['one'])
    expect(filterAgents(entries, { origin: 'provider_native', status: 'failed', search: 'model x' }).map((e) => e.key)).toEqual(['two'])
    for (const status of ['running', 'failed', 'done', 'interrupted'] as const) expect(filterAgents(entries, { status })).toHaveLength(1)
    expect(filterAgents(entries, { origin: 'app_owned' })).toHaveLength(3)
    expect(entries).toHaveLength(4)
  })
})
