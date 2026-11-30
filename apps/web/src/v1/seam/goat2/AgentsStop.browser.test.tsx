import { createRoot } from 'react-dom/client'
import { afterEach, expect, it, vi } from 'vitest'
import { userEvent } from 'vitest/browser'
import { AgentsSurface } from '../../../agents/AgentsSurface'
import type { AgentEntry, AgentProjection } from '../../../agents/model'

const cleanups: Array<() => void> = []
afterEach(() => { for (const cleanup of cleanups.splice(0)) cleanup() })
it('shows a refusal for both entries sharing a target', async () => {
  const entry = (key: string): AgentEntry => ({ key, origin: 'app_owned', parentThreadId: 'p', childThreadId: 'c', itemId: null, runId: 'r', driver: null, subagentId: null, title: key, task: null, providerInstanceId: null, model: null, effort: null, lifecycle: 'running', needsYou: false, createdAt: null, updatedAt: null, summary: null, canOpen: true, canStop: true, canOpenDetail: true })
  const entries = [entry('one'), entry('two')]
  const projection: AgentProjection = { entries, counts: { total: 2, running: 2, needsYou: 0, failed: 0, done: 0 }, loading: false, stale: false, complete: true, nativeAgentsTruncated: false, nativeAgentsDropped: 0, sourceRevision: 1 }
  const port = vi.fn().mockRejectedValue(new Error('not_available'))
  const container = document.createElement('div')
  document.body.append(container)
  const root = createRoot(container)
  cleanups.push(() => { root.unmount(); container.remove() })
  root.render(<AgentsSurface projection={projection} providers={[]} visible onOpenThread={() => {}} loadDetail={async () => ({ kind: 'unavailable', reason: 'Unavailable' })} stopAgents={port} />)
  await expect.poll(() => [...container.querySelectorAll('button')].find(button => button.getAttribute('aria-label') === 'Stop all')).toBeDefined()
  await userEvent.click([...container.querySelectorAll('button')].find(button => button.getAttribute('aria-label') === 'Stop all')!)
  await expect.poll(() => container.textContent).toContain('2 failed')
  await expect.poll(() => container.textContent).toContain('not_available')
  expect(port.mock.calls[0]![0]).toHaveLength(1)
})
