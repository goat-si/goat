import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { describe, expect, it } from 'vitest'
import { AgentsSurface } from './AgentsSurface'
import type { AgentEntry, AgentProjection } from './model'
import { filterAgents } from './select'

const agent = (key: string, patch: Partial<AgentEntry> = {}): AgentEntry => ({ key, origin: 'app_owned', parentThreadId: 'p', childThreadId: 'c', itemId: null, runId: 'r', driver: null, subagentId: null, title: key, task: 'Inspect code', providerInstanceId: null, model: null, effort: null, lifecycle: 'running', needsYou: false, createdAt: 1, updatedAt: 1, summary: null, canOpen: true, canStop: true, canOpenDetail: true, ...patch })
const projection = (entries: AgentEntry[]): AgentProjection => ({ entries, counts: { total: entries.length, running: entries.length, needsYou: 0, failed: 0, done: 0 }, loading: false, stale: false, complete: true, nativeAgentsTruncated: false, nativeAgentsDropped: 0, sourceRevision: 1 })
const loadDetail = async () => ({ kind: 'unavailable' as const, reason: 'Unavailable' })

describe('Agents surface', () => {
  it('combines search, status and origin against represented agents', () => {
    const entries = [agent('One'), agent('Two', { origin: 'provider_native', lifecycle: 'failed', task: 'Inspect logs' }), agent('Three', { origin: 'provider_native', lifecycle: 'failed' })]
    expect(filterAgents(entries, { search: 'logs', status: 'failed', origin: 'provider_native' }).map(e => e.key)).toEqual(['Two'])
  })
  it('reports partial history and hides stop controls without a port', () => {
    const html = renderToStaticMarkup(createElement(AgentsSurface, { projection: { ...projection([]), complete: false, nativeAgentsDropped: 8 }, providers: [], visible: true, onOpenThread: () => {}, loadDetail }))
    expect(html).toContain('Native history is incomplete')
    expect(html).not.toContain('8 older agents')
    expect(html).not.toContain('Stop all')
  })
  it('shows explicit loading, failure and hidden states', () => {
    const props = { projection: { ...projection([]), loading: true }, providers: [], visible: true, onOpenThread: () => {}, loadDetail }
    expect(renderToStaticMarkup(createElement(AgentsSurface, props))).toContain('Loading agents')
    expect(renderToStaticMarkup(createElement(AgentsSurface, { ...props, error: 'offline' }))).toContain('Could not load agents: offline')
    expect(renderToStaticMarkup(createElement(AgentsSurface, { ...props, visible: false }))).toBe('')
  })
})
