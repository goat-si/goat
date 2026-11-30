import { expect, it } from 'vitest'
import { agentName as detailName } from './AgentDetail'
import { agentName as rowName } from './agentTitle'
import type { AgentEntry } from './model'

// The panel row and the native agent header named the same agent differently (Faraday vs Lovelace) because two
// nickname tables existed; there is now one.
it('names an agent the same in rows and in the agent header', () => {
  for (const key of ['native:t-reviewer:codex:shot-0', 'native:t-reviewer:codex:shot-1', 'thread:child-7', 'native:p:acp:x']) {
    const agent = { key, title: null, task: 'Inspect files' } as unknown as AgentEntry
    expect(detailName(agent)).toBe(rowName(agent, 3))
  }
  const named = { key: 'native:p:codex:a', title: 'Galileo', task: 'x' } as unknown as AgentEntry
  expect(detailName(named)).toBe('Galileo')
})
