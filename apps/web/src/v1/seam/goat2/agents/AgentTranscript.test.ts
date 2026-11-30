import { expect, it } from 'vitest'
import { projectGoat2Thread } from '../timeline/projectThread'
import type { AgentEntry } from '../../../../agents/model'
import { nativeLines } from '../../../../agents/AgentTranscript'

it('projects the full native prompt and final answer into timeline items', () => {
  const agent = { key: 'one', parentThreadId: 'parent', createdAt: 0, lifecycle: 'done', task: 'short' } as AgentEntry
  const lines = nativeLines(agent, { kind: 'available', task: 'full prompt', activity: null, finalResponse: 'full answer' })
  const projected = projectGoat2Thread({ threadId: 'parent', lines, streaming: {} })
  expect(projected.undecodable).toEqual([])
  expect(projected.visibleTurnItems.map(({ item }) => item.type)).toEqual(['user_message', 'assistant_message'])
  expect(projected.visibleTurnItems.map(({ item }) => 'text' in item ? item.text : null)).toEqual(['full prompt', 'full answer'])
})

it('derives a stable name without the prompt and strips task preambles', async () => {
  const { agentName, taskTitle } = await import('../../../../agents/AgentDetail')
  const agent = { key: 'same', title: 'A secret task prompt', task: 'A secret task prompt' } as AgentEntry
  expect(agentName(agent)).toBe(agentName({ ...agent, title: 'changed' }))
  expect(agentName(agent)).not.toBe(agent.title)
  expect(taskTitle('[SCOPE] preamble\nThis is one bounded delegated task. **Fix the test.** Further details')).toBe('Fix the test.')
  expect(taskTitle('x'.repeat(80))).toHaveLength(60)
})
