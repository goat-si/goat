import { flushSync } from 'react-dom'
import { createRoot } from 'react-dom/client'
import { expect, it, vi } from 'vitest'
import { AgentsSurface } from '../../../../agents/AgentsSurface'
import type { AgentEntry, AgentProjection } from '../../../../agents/model'
import { V1Boundary } from '../../V1Boundary'
import { V1ThreadRightPanel, rightPanelThreadRef } from './V1ThreadRightPanel'
import { V1AgentsDetailsSection } from '../agents/V1AgentsDetailsSection'
import { useRightPanelStore } from '../../../rightPanelStore'
import { thread_card__example } from '../../../../../../../packages/contracts-rs/test/fixtures.gen.ts'
import type { ThreadCard } from '@goat2/contracts-rs'

it('opens a requested native agent detail without opening a child thread', async () => {
  const agent: AgentEntry = { key: 'native', origin: 'provider_native', parentThreadId: 'parent', childThreadId: null, itemId: 'item', runId: 'run', driver: 'engine', subagentId: 'native', title: 'Native agent', task: 'Review', providerInstanceId: null, model: null, effort: null, lifecycle: 'running', needsYou: false, createdAt: null, updatedAt: null, summary: null, canOpen: false, canStop: false, canOpenDetail: true }
  const projection: AgentProjection = { entries: [agent], counts: { total: 1, running: 1, needsYou: 0, failed: 0, done: 0 }, loading: false, stale: false, complete: true, nativeAgentsTruncated: false, nativeAgentsDropped: 0, sourceRevision: 1 }
  const host = document.createElement('div'); document.body.append(host)
  const root = createRoot(host)
  const open = vi.fn()
  const load = vi.fn(async () => ({ kind: 'unavailable' as const, reason: 'Native activity is unavailable for this agent' }))
  try {
    flushSync(() => root.render(<V1Boundary><AgentsSurface projection={projection} providers={[]} visible selectedAgentKey="native" onOpenThread={open} loadDetail={load} /></V1Boundary>))
    await expect.poll(() => host.textContent).toContain('Native activity is unavailable for this agent')
    expect(host.textContent).toContain('Review')
    expect(open).not.toHaveBeenCalled()
    expect(load).toHaveBeenCalledOnce()
  } finally { root.unmount(); host.remove() }
})

it('opens Agents from the details section, shows its count, and hides content on close', async () => {
  const threadId = 'agents-panel-browser'
  const ref = rightPanelThreadRef(threadId)
  const card = { ...(thread_card__example as unknown as ThreadCard), id: threadId, children: { total: 0, running: 0 } }
  const agent: AgentEntry = { key: 'native', origin: 'provider_native', parentThreadId: threadId, childThreadId: null, itemId: 'item', runId: 'run', driver: 'engine', subagentId: 'native', title: 'Native agent', task: 'Review', providerInstanceId: null, model: null, effort: null, lifecycle: 'running', needsYou: false, createdAt: null, updatedAt: null, summary: null, canOpen: false, canStop: false, canOpenDetail: true }
  const projection: AgentProjection = { entries: [agent], counts: { total: 1, running: 1, needsYou: 0, failed: 0, done: 0 }, loading: false, stale: false, complete: true, nativeAgentsTruncated: false, nativeAgentsDropped: 0, sourceRevision: 1 }
  const host = document.createElement('div'); host.style.cssText = 'display:flex;width:1100px;height:600px'; document.body.append(host)
  const root = createRoot(host)
  try {
    flushSync(() => root.render(<V1Boundary style={{ display: 'flex', width: '100%', height: '100%' }}><V1AgentsDetailsSection threadId={threadId} card={card} cards={{ [threadId]: card }} onOpenThread={() => {}} /><V1ThreadRightPanel threadId={threadId} cwd={null} container={host} agentsCount={1} agentsSurface={(key, revision) => <AgentsSurface projection={projection} providers={[]} visible selectedAgentKey={key ?? null} {...(revision === undefined ? {} : { selectionRevision: revision })} onOpenThread={() => {}} loadDetail={async () => ({ kind: 'unavailable', reason: 'Native activity is unavailable for this agent' })} />} /></V1Boundary>))
    const button = [...host.querySelectorAll('button')].find(node => node.textContent?.includes('Previous agents'))!
    button.click()
    await expect.poll(() => document.querySelector('[role="tab"][aria-label="Agents 1"]')).not.toBeNull()
    expect(document.querySelector('[aria-label="Agents"]')).not.toBeNull()
    useRightPanelStore.getState().close(ref)
    await expect.poll(() => document.querySelector('[aria-label="Agents"]')).toBeNull()
  } finally { root.unmount(); useRightPanelStore.getState().removeThread(ref); host.remove() }
})
