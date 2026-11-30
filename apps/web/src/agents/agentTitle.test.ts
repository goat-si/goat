import { describe, expect, it } from 'vitest'
import { agentName, agentTask } from './agentTitle'
import type { AgentEntry } from './model'

describe('agent labels', () => {
  it('formats names and provides a numbered fallback', () => {
    expect(agentName({ title: 'Subagent: /root/work/galileo_lane' } as AgentEntry, 0)).toBe('Galileo Lane')
    expect(agentName({ key: 'agent-4', title: null } as AgentEntry, 4)).toBe(agentName({ key: 'agent-4', title: null } as AgentEntry, 0))
  })
  it('removes a scope preamble only when followed by a task', () => {
    expect(agentTask('[CXC-SUBAGENT-SCOPE] This is one bounded delegated task.\n\nName the prime 5.')).toBe('Name the prime 5.')
    expect(agentTask('[SCOPE] Do the task')).toBe('Do the task')
    expect(agentTask('[lower] Keep this')).toBe('[lower] Keep this')
    expect(agentTask('[TAG] boilerplate\n\nFix the tests. Then report.')).toBe('Fix the tests. Then report.')
    expect(agentTask('a'.repeat(81))).toBe(`${'a'.repeat(77)}...`)
  })
})
