import { expect, it } from 'vitest'
import { createAgentRowsFilter } from './rowsFilter.ts'
import type { AgentEntry } from './model.ts'

it('has the public generic signature and preserves unchanged array and row references', () => {
  const filter: <R extends { readonly kind: string; readonly id: string }>(rows: R[]) => R[] = createAgentRowsFilter([])
  const rows = [{ kind: 'thread-cards', id: 'a', targets: [{ threadId: 'child' }] }, { kind: 'work-toggle', id: 'b', summary: 'Created 1 thread' }]
  expect(filter(rows)).toBe(rows)
  const agent = { childThreadId: 'other' } as AgentEntry
  expect(createAgentRowsFilter([agent])(rows)).toBe(rows)
  const changed = createAgentRowsFilter([{ childThreadId: 'child' } as AgentEntry])(rows)
  expect(changed).not.toBe(rows)
  expect(changed).toEqual([rows[1]])
  expect(changed[0]).toBe(rows[1])
})
