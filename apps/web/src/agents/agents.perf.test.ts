import { expect, it } from 'vitest'
import { emptyState, emptyThread } from '../host/store.ts'
import { blankCard } from '../host/fakeHost.ts'
import type { NativeAgentRecord } from './model.ts'
import { projectAgents } from './project.ts'

it('projects 30 native agents within the 16 ms budget', () => {
  const cards = Object.fromEntries(Array.from({ length: 15 }, (_, i) => {
    const card = blankCard(`c${i}`, 'worker', `Child ${i}`, '2026-11-30T00:00:00Z', { botId: null, parent: { threadId: 'p', byItemId: 'r' }, model: 'm', cwd: '/w' })
    return [card.id, card]
  }))
  const state = { ...emptyState(), cards, cardsCaughtUp: true, threads: { p: { ...emptyThread('p', 'sub'), caughtUp: true, cursor: { epoch: 'e', seq: 30 } } } }
  const entries = new Map<string, NativeAgentRecord>()
  for (let i = 0; i < 15; i++) entries.set(String(i), { epoch: 'e', nativeKey: String(i), itemId: String(i), driver: 'd', subagentId: String(i), childThreadId: null, status: i % 2 ? 'completed' : 'running', title: null, task: null, provider: null, model: null, firstSeq: i, lastSeq: i, firstAt: i, lastAt: i })
  let best = Infinity
  for (let i = 0; i < 3; i++) {
    const start = performance.now()
    const result = projectAgents({ state, parentThreadId: 'p', recoveredNative: { epoch: 'e', entries, complete: true, truncatedCount: 0 } })
    best = Math.min(best, performance.now() - start)
    expect(result.entries).toHaveLength(30)
  }
  console.log(`30 agent projection best: ${best.toFixed(3)} ms`)
  expect(best).toBeLessThanOrEqual(16)
})
