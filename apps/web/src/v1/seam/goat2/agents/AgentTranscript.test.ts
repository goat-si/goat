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

it('names an agent by its provider title, else a stable derived nickname, never the prompt; strips task preambles', async () => {
  const { agentName, taskTitle } = await import('../../../../agents/AgentDetail')
  // A title equal to the task prompt is the prompt: stable derived nickname, never the prompt.
  const agent = { key: 'same', title: 'A secret task prompt', task: 'A secret task prompt' } as AgentEntry
  const derived = agentName(agent)
  expect(agentName(agent)).not.toBe(agent.title)
  expect(agentName({ ...agent, title: null })).toBe(derived)
  // A short provider title distinct from the task (Codex agentNickname) is the name.
  expect(agentName({ ...agent, title: 'Galileo' })).toBe('Galileo')
  // Titles over 60 characters, with a [TAG] preamble or a newline are prompt-like: the derived nickname again.
  expect(agentName({ ...agent, title: 'x'.repeat(61) })).toBe(derived)
  expect(agentName({ ...agent, title: '[CXC-SUBAGENT-SCOPE] bounded task' })).toBe(derived)
  expect(agentName({ ...agent, title: 'two\nlines' })).toBe(derived)
  expect(taskTitle('[SCOPE] preamble\nThis is one bounded delegated task. **Fix the test.** Further details')).toBe('Fix the test.')
  expect(taskTitle('x'.repeat(80))).toHaveLength(60)
})
