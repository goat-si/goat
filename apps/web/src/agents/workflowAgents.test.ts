import type { LiveWorkItem, ThreadLiveWork } from '@goat2/contracts-rs'
import { describe, expect, it, vi } from 'vitest'
import { derivePendingBackgroundWorkTasks } from '../composer/threadComposerBanners.ts'
import { item, line } from '../host/fakeHost.ts'
import { emptyState, emptyThread } from '../host/store.ts'
import type { ThreadCard } from '../host/wire.ts'
import { createLiveWorkCards } from '../threads/liveWorkCards.ts'
import { loadNativeAgentDetail } from './loadNativeDetail.ts'
import { projectAgents } from './project.ts'
import { agentLineageStatus } from './lineageStatus.ts'
import { StopAgentsController } from './stopAgents.ts'
import { cardRevision, changedCardKeys, publishCardRevision } from '@goat2/client/card-sync'
import { findAgentEntry, workflowSiblings } from './workflowAgents.ts'

const at = (second: number) => `2026-12-27T10:00:${String(second).padStart(2, '0')}Z`
const counts = { total: 4, queued: 1, running: 1, completed: 1, failed: 1 }
const workflow = {
  taskId: 'wf', workflowName: 'Review', status: 'running', phases: [{ index: 0, title: 'Check', counts }],
  agents: [
    { index: 2, label: 'c', state: 'failed', agentId: 'a-2', phaseIndex: 0, error: 'Error: no table\n    at x (y.ts:1:2)' },
    { index: 1, label: 'b', state: 'running', agentId: 'a-1', phaseIndex: 0, tokens: 10 },
    { index: 3, label: 'd', state: 'queued', phaseIndex: 0 },
    { index: 0, label: 'a', state: 'completed', agentId: 'a-0', phaseIndex: 0, durationMs: 4000 },
  ],
  unphasedCounts: { total: 0, queued: 0, running: 0, completed: 0, failed: 0 },
}
const work = (taskId: string, extra: Partial<LiveWorkItem> = {}): LiveWorkItem => ({ taskId, kind: 'subagent', driver: 'claudeAgent', status: 'running', runId: 'r1', startedAt: at(1), updatedAt: at(9), ...extra })
const liveWork: ThreadLiveWork = { revision: 1, total: 4, items: [
  work('wf', { kind: 'workflow', itemId: 'call-wf', workflow }),
  work('a-1', { parentTaskId: 'wf', status: 'waiting', lastToolName: 'Read', lastToolSummary: 'src/b.ts', tokens: 42 }),
  work('a-9', { parentTaskId: 'wf', title: 'not in the cut list' }),
  work('sub', { itemId: 'call-sub', title: 'Explore' }),
] }
const ended = line(3, at(20), { type: 'item.completed', runId: 'r1', engineLocator: null, item: item('p', 'r1', 'call-wf', at(20), {
  type: 'subagent', subagentId: 'wf', origin: 'provider_native', driver: 'claudeAgent', providerInstanceId: 'claudeAgent', childThreadId: null, prompt: 'export const meta', result: null,
  workflow: { ...workflow, status: 'completed' } }) })
const project = (extra: object) => projectAgents({
  state: { ...emptyState(), cardsCaughtUp: true, threads: { p: { ...emptyThread('p', 'sub'), caughtUp: true, cursor: { epoch: 'e', seq: 10 }, ...extra } } },
  parentThreadId: 'p', recoveredNative: { epoch: 'e', entries: new Map(), complete: true, truncatedCount: 0 },
})
const brief = (projection: ReturnType<typeof project>) => projection.entries.map(entry => [entry.key.replace('native:p:claudeAgent:', ''), entry.title, entry.lifecycle])

describe('live work in the agents list', () => {
  it('isolates reused workflow and member ids across runs and drivers', () => {
    const { runId: _run, ...member } = work('a-1', { parentTaskId: 'wf', tokens: 88 })
    const parent = work('wf', { kind: 'workflow', workflow })
    const { runId: _parentRun, ...unknown } = parent
    const projected = (...items: LiveWorkItem[]) => project({ liveWork: { revision: 1, total: items.length, items } }).entries.filter(e => e.subagentId === 'a-1')
    expect(projected(parent, member)).toMatchObject([{ workflowKey: 'native:p:claudeAgent:wf', tokens: 88, canStop: false }])
    expect(projected(parent, { ...parent, runId: 'r2' }, member)).toHaveLength(2)
    expect(projected(parent, unknown, member)).toHaveLength(2)
    const prior = item('p', 'old', 'old-item', at(0), { type: 'subagent', origin: 'provider_native', driver: 'claudeAgent', providerInstanceId: 'claudeAgent', subagentId: 'a-1', prompt: 'Old', result: 'Old', childThreadId: null })
    const reused = project({ lines: [line(1, at(0), { type: 'item.completed', runId: 'old', engineLocator: null, item: prior })], liveWork: { revision: 2, total: 2, items: [parent, member] } })
    expect(reused.entries.filter(e => e.subagentId === 'a-1')).toMatchObject([{ workflowKey: 'native:p:claudeAgent:wf', runId: 'r1', tokens: 88, canStop: false }])
    const otherRun = { ...member, runId: 'r2', itemId: 'q-i' }
    const request = line(2, at(2), { type: 'request.opened', requestId: 'q', runId: 'r2', itemId: 'q-i', kind: 'approval', summary: 'Review' })
    const pending = project({ lines: [request], liveWork: { revision: 3, total: 2, items: [parent, otherRun] } })
    expect(pending.entries.filter(e => e.needsYou).map(e => e.runId)).toEqual(['r2'])
    const items = [work('wf', { runId: 'new', itemId: 'call-wf', title: 'New call' }),
      work('wf', { driver: 'codex', kind: 'workflow', workflow }),
      work('a-1', { driver: 'codex', runId: 'other', parentTaskId: 'wf', tokens: 99 })]
    const { entries } = project({ lines: [ended], liveWork: { revision: 2, total: items.length, items } })
    expect(entries.filter(e => e.isWorkflow).map(e => e.driver)).toEqual(['codex'])
    expect(entries.find(e => e.driver === 'claudeAgent')).toMatchObject({ runId: 'new', title: 'New call' })
    expect(entries.find(e => e.title === 'b')).toMatchObject({ runId: 'r1', tokens: 10, canStop: false })
    const other = entries.find(e => e.runId === 'other')
    expect(other).toMatchObject({ driver: 'codex', subagentId: 'a-1', canStop: true })
    expect(other?.workflowKey).toBeUndefined()
  })
  it('lists subagents, workflows and their agents that run after the turn, each once', () => {
    const projection = project({ liveWork })
    expect(brief(projection)).toEqual([
      ['wf', 'Review', 'running'], ['sub', 'Explore', 'running'],
      ['wf#0', 'a', 'done'], ['wf#1', 'b', 'running'], ['wf#2', 'c', 'failed'], ['wf#3', 'd', 'queued'], ['a-9', 'not in the cut list', 'running'],
    ])
    expect(projection.counts).toMatchObject({ total: 7, running: 4, failed: 1, done: 1 })
    expect(projection.entries.find(entry => entry.title === 'b')).toMatchObject({ subagentId: 'a-1', runId: 'r1', waiting: true, canStop: true, tokens: 42, lastToolSummary: 'src/b.ts', task: 'Review · Check' })
    expect(projection.entries.find(entry => entry.title === 'c')).toMatchObject({ error: 'Error: no table', canStop: false })
  })

  it('keeps an agent of an ended workflow, without anything to stop', () => {
    expect(project({ lines: [ended] }).entries[0]).toMatchObject({ isWorkflow: true, lifecycle: 'done' })
    const newer = work('wf', { kind: 'workflow', itemId: 'call-wf', workflow, updatedAt: at(30) })
    expect(project({ lines: [ended], liveWork: { ...liveWork, items: [newer] } }).entries[0]).toMatchObject({ isWorkflow: true, lifecycle: 'running' })
    const projection = project({ lines: [ended], liveWork })
    expect(brief(projection).filter(([key]) => key!.startsWith('wf'))).toEqual([
      ['wf', 'Review', 'done'], ['wf#0', 'a', 'done'], ['wf#1', 'b', 'interrupted'], ['wf#2', 'c', 'failed'], ['wf#3', 'd', 'interrupted'],
    ])
    expect(projection.entries.filter(entry => entry.workflowKey).some(entry => entry.waiting || entry.canStop || entry.title === 'not in the cut list')).toBe(false)
    // A workflow's prompt is its script, which is no task to show.
    expect(projection.entries.find(entry => entry.isWorkflow)?.task).toBeNull()
  })

  it('matches an unnamed live attempt and a stored workflow member without counting either twice', () => {
    const agents = workflow.agents.map(agent => agent.index === 1 ? { index: 1, state: 'running', label: 'b', phaseIndex: 0 } : agent)
    const items = [work('wf', { kind: 'workflow', workflow: { ...workflow, agents } }), work('wf:agent:1:2', { parentTaskId: 'wf', tokens: 54 })]
    const member = item('p', 'r1', 'c', at(2), { type: 'subagent', origin: 'provider_native', driver: 'claudeAgent', providerInstanceId: 'claudeAgent', subagentId: 'a-0', prompt: 'a', result: 'Done', childThreadId: null })
    const lines = [line(2, at(2), { type: 'item.completed', runId: 'r1', engineLocator: null, item: member })]
    const projected = project({ lines, liveWork: { revision: 1, total: 2, items } })
    expect(projected.counts.total).toBe(5)
    expect(projected.entries.find(e => e.subagentId === 'a-0')?.itemId).toBe('c')
    const asked = [...lines, line(3, at(3), { type: 'request.opened', requestId: 'q', runId: 'r1', itemId: 'c', kind: 'approval', summary: 'Review' })]
    const pending = project({ lines: asked, liveWork })
    expect(pending.counts.needsYou).toBe(1)
    expect(pending.entries.find(e => e.subagentId === 'a-0')).toMatchObject({ needsYou: true, itemId: 'c' })
    expect(agentLineageStatus(pending.entries.find(e => e.subagentId === 'a-0')!)).toBe('waiting')
    const second = work('wf2', { kind: 'workflow', runId: 'r2', workflow: { ...workflow, taskId: 'wf2' } })
    const shared = project({ lines: asked, liveWork: { ...liveWork, total: 5, items: [...liveWork.items, second] } })
    expect(shared.entries.filter(e => e.needsYou).map(e => e.runId)).toEqual(['r1'])
    const reused = work('a-0', { runId: 'r2', itemId: 'another' })
    const separate = project({ lines: asked, liveWork: { ...liveWork, total: 5, items: [...liveWork.items, reused] } })
    expect(separate.entries.filter(e => e.needsYou).map(e => e.runId)).toEqual(['r1'])
    expect(separate.entries.find(e => e.subagentId === 'a-0' && e.runId === 'r1')?.itemId).toBe('c')
    expect(project({ lines: [...asked, line(4, at(4), { type: 'request.resolved', requestId: 'q', outcome: 'accept' })], liveWork }).counts.needsYou).toBe(0)
    expect(projected.entries.find(e => e.title === 'b')).toMatchObject({ tokens: 54, subagentId: 'wf:agent:1:2' })
    expect(project({ liveWork: { ...liveWork, total: 65 } })).toMatchObject({ complete: false, nativeHistoryPending: false })
  })

  it('steps through the agents of one workflow in start order', () => {
    const { entries } = project({ liveWork })
    const agent = entries.find(entry => entry.title === 'b')!
    expect(workflowSiblings(entries, agent).map(entry => entry.title)).toEqual(['a', 'b', 'c', 'd', 'not in the cut list'])
    expect(workflowSiblings(entries, entries.find(entry => entry.title === 'Explore')!)).toEqual([])
  })

  it('shows an ended workflow until its item is stored, with nothing left to stop', () => {
    const projection = project({ endingWork: [liveWork.items[0]] })
    expect(brief(projection)[0]).toEqual(['wf', 'Review', 'running'])
    expect(projection.entries.some(entry => entry.canStop)).toBe(false)
  })

  it("shows a later call under the same id without the earlier call's task and times", () => {
    const first = line(3, at(4), { type: 'item.completed', runId: 'r1', engineLocator: null, item: item('p', 'r1', 'call-1', at(4), {
      type: 'subagent', subagentId: 'sub', origin: 'provider_native', driver: 'claudeAgent', providerInstanceId: 'claudeAgent', childThreadId: null, prompt: 'Read the old tests', result: 'Old answer', model: 'old-model' }) })
    const again = (extra: Partial<LiveWorkItem>) => project({ lines: [first], liveWork: { revision: 1, total: 1, items: [work('sub', { startedAt: at(30), updatedAt: at(40), ...extra })] } }).entries[0]
    expect(again({ itemId: 'call-2', runId: 'r2' })).toMatchObject({ itemId: 'call-2', lifecycle: 'running', task: null, model: null, summary: null, createdAt: Date.parse(at(30)) })
    expect(again({ itemId: 'call-2' })).toMatchObject({ itemId: 'call-2', task: null, createdAt: Date.parse(at(30)) })
    expect(again({ itemId: 'call-1' })).toMatchObject({ itemId: 'call-1', lifecycle: 'running', task: 'Read the old tests', model: 'old-model' })
  })

  it('keeps an agent selected when the snapshot starts to list it', () => {
    const before = project({ liveWork }).entries.find(entry => entry.title === 'not in the cut list')!
    const listed = { ...workflow, agents: [...workflow.agents, { index: 9, label: 'e', state: 'running', agentId: 'a-9', phaseIndex: 0 }] }
    const after = project({ liveWork: { ...liveWork, items: liveWork.items.map(entry => entry.taskId === 'wf' ? { ...entry, workflow: listed } : entry) } })
    expect(after.entries.some(entry => entry.key === before.key)).toBe(false)
    expect(findAgentEntry(after.entries, before.key)).toMatchObject({ title: 'e', subagentId: 'a-9' })
  })

  it('stops a workflow once, without a request for each of its agents', async () => {
    const port = vi.fn().mockResolvedValue([])
    await new StopAgentsController(port).stop(project({ liveWork }).entries)
    expect(port.mock.calls[0]![0].map((request: { target: object }) => request.target)).toEqual([
      { kind: 'native', driver: 'claudeAgent', subagentId: 'wf', expectedRunId: 'r1' }, { kind: 'native', driver: 'claudeAgent', subagentId: 'sub', expectedRunId: 'r1' },
    ])
  })

  it('holds the composer for the workflow and the subagent only', () => {
    const tasks = derivePendingBackgroundWorkTasks({ parentThreadId: 'p', cards: {}, agents: project({ liveWork }).entries, isParentRunning: false, fenced: false })
    expect(tasks.map(task => [task.kind, task.description])).toEqual([['workflow', 'Review'], ['subagent', 'Explore']])
  })
})

describe('the detail of a workflow agent', () => {
  const agent = project({ liveWork }).entries.find(entry => entry.title === 'b')!
  const load = (answer: object) => {
    const command = vi.fn().mockResolvedValue(answer)
    return loadNativeAgentDetail({ command }, 'p', agent, new AbortController().signal, undefined, 'none').then(data => ({ data, frame: command.mock.calls[0]![0] }))
  }
  it('asks for the transcript by the engine id of the agent', async () => {
    const { data, frame } = await load({ ok: true, value: { turnItem: item('p', 'r1', 'a-1', at(9), { type: 'subagent', subagentId: 'a-1', origin: 'provider_native', driver: 'claudeAgent', providerInstanceId: 'x', childThreadId: null, prompt: 'Check b', result: 'ok' }) } })
    expect(frame).toMatchObject({ type: 'get_turn_item', threadId: 'p', itemId: 'a-1' })
    expect(data).toMatchObject({ kind: 'available', finalResponse: 'ok', task: 'Check b' })
  })
  it('falls back to the snapshot when the host cannot read it, without an error', async () => {
    expect((await load({ ok: false, error: { reason: 'request_not_found', message: 'no item' } })).data).toEqual({ kind: 'unavailable', reason: 'none' })
  })
})

describe('live work on the sidebar cards', () => {
  it('marks the thread and gives the same objects while only progress moves', () => {
    const cards = { p: { id: 'p' } as ThreadCard, q: { id: 'q' } as ThreadCard }
    const read = createLiveWorkCards()
    const state = (extra: object) => ({ cards, threads: { p: { ...emptyThread('p', 'sub'), ...extra } } })
    expect(read(state({}))).toBe(cards)
    const first = read(state({ liveWork }))
    expect(first['p']).toMatchObject({ liveWork: [{ taskId: 'wf', kind: 'workflow', title: 'Review' }, { taskId: 'sub', kind: 'subagent', title: 'Explore' }] })
    expect(first['q']).toBe(cards.q)
    const progress = { ...liveWork, revision: 2, items: liveWork.items.map(entry => ({ ...entry, tokens: 99 })) }
    expect(read(state({ liveWork: progress }))).toBe(first)
    expect(read(state({ liveWork: null }))).toBe(cards)
  })
  it('names the changed cards, so the list does not compare every card again', () => {
    const cards = { p: { id: 'p' } as ThreadCard, q: { id: 'q' } as ThreadCard }
    const next = { ...cards, q: { id: 'q', title: 'new' } as ThreadCard }
    cardRevision(cards)
    publishCardRevision(cards, next, new Set(['q']))
    const read = createLiveWorkCards()
    const threads = { p: { ...emptyThread('p', 'sub'), liveWork } }
    const plain = read({ cards, threads: {} })
    const first = read({ cards, threads })
    expect(changedCardKeys(plain, first)).toEqual(['p'])
    expect(changedCardKeys(first, read({ cards: next, threads }))).toEqual(['q'])
  })
})
