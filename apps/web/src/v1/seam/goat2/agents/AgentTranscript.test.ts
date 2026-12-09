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

it('projects reply-only subagentActivity steps cleanly with zero undecodable items and no duplicate prompt/final answer', () => {
  const agent = { key: 'native-1', parentThreadId: 'parent', createdAt: Date.parse('2026-12-01T10:00:00Z'), lifecycle: 'done', task: 'Inspect repo' } as AgentEntry
  const lines = nativeLines(agent, {
    kind: 'available',
    task: 'Inspect repo',
    activity: null,
    finalResponse: 'Done inspecting',
    subagentActivity: {
      truncated: true,
      steps: [
        { kind: 'input', at: '2026-12-01T10:00:00Z', text: 'Inspect repo' },
        { kind: 'model', at: '2026-12-01T10:00:01Z', model: 'gpt-5', text: 'Checking files', tools: ['read_file'] },
        { kind: 'tool_output', at: '2026-12-01T10:00:02Z', tools: ['read_file'], text: 'src/index.ts', error: true },
        { kind: 'model', at: '2026-12-01T10:00:03Z', text: 'Done inspecting' },
      ],
    },
  })
  const projected = projectGoat2Thread({ threadId: 'parent', lines, streaming: {} })
  expect(projected.undecodable).toEqual([])
  // The model step's read_file call and its matching tool_output fold into one tool row that follows the model's text.
  expect(projected.visibleTurnItems.map(({ item }) => item.type)).toEqual([
    'user_message',
    'system_notice',
    'assistant_message',
    'dynamic_tool',
    'assistant_message',
  ])
  const assistantTexts = projected.visibleTurnItems
    .filter(({ item }) => item.type === 'assistant_message')
    .map(({ item }) => ('text' in item ? item.text : null))
  expect(assistantTexts).toEqual(['Checking files', 'Done inspecting'])
  expect(projected.visibleTurnItems.some(({ item }) => item.id === 'step-tool-2')).toBe(false)
  const failedTool = projected.visibleTurnItems.find(({ item }) => item.id === 'step-model-tool-1-0')?.item
  expect(failedTool?.status).toBe('failed')
  expect(failedTool && 'output' in failedTool ? failedTool.output : undefined).toBe('src/index.ts')
})
