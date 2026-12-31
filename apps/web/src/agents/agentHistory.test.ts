import { describe, expect, it, vi } from 'vitest'
import { connectClient, ScriptedTransport } from '../host/__tests__/clientFixtures.ts'
import { blankCard, item, line } from '../host/fakeHost.ts'
import { threadKey } from '../host/threadIdentity.ts'
import type { ClientFrame, LogLine } from '../host/wire.ts'
import { AgentHistoryRecovery } from './agentHistory.ts'
import { getAgentProjectionStore } from './projectionStore.ts'
import { workerTree } from './workerTree.ts'

const at = '2026-11-30T00:00:00Z'
const end = (seq: number, runId = 'r'): LogLine => ({ v: 1, seq, at, type: 'run.finished', runId, outcome: 'completed' })
const agent = (seq: number, id = String(seq), status: 'running' | 'completed' = 'completed', driver = 'codex'): LogLine => ({
  v: 1, seq, at, type: 'item.completed', runId: 'r', engineLocator: null,
  item: { ...item('p', 'r', `item-${seq}`, at, { type: 'subagent', origin: 'provider_native', driver, subagentId: id,
    providerInstanceId: 'provider', childThreadId: null, prompt: `task ${seq}`, result: null }), status },
})
const flush = async () => { for (let i = 0; i < 5; i++) await Promise.resolve() }

class HistoryTransport extends ScriptedTransport {
  pages() { return this.sentFrames('read_page') }
}

function fixture() {
  const { client, transport } = connectClient(new HistoryTransport())
  const stopThread = client.watchThread('p')
  const sub = transport.firstFrame('subscribe_thread')
  const cards = transport.firstFrame('subscribe_cards')
  transport.emit({ type: 'cards_caught_up', subId: cards.subId, cursor: { epoch: 'cards', cardSeq: 0 } })
  const caughtUp = (epoch = 'e', seq = 301) => transport.emit({ type: 'thread_caught_up', subId: sub.subId, threadId: 'p',
    cursor: { epoch, seq }, nativeAgents: [], nativeAgentsFrom: 2, nativeAgentsTruncated: 300 })
  transport.emit({ type: 'thread_event', subId: sub.subId, threadId: 'p', line: end(301) })
  caughtUp()
  const store = getAgentProjectionStore(client, 'p')
  const off = store.subscribe(() => {})
  const errors = vi.fn()
  const recovery = new AgentHistoryRecovery(client, 'p', errors)
  const answer = (request: Extract<ClientFrame, { type: 'read_page' }>, lines: LogLine[], hasMore: boolean) =>
    transport.emit({ type: 'page', reqId: request.reqId, threadId: 'p', lines, hasMore })
  const dispose = () => { recovery.close(); off(); stopThread(); transport.close() }
  return { transport, client, sub, store, recovery, answer, caughtUp, errors, dispose }
}

function remote({ client, transport }: ReturnType<typeof fixture>, nodeId: string) {
  const machine = { nodeId, name: nodeId }
  const key = threadKey('p', machine)
  const card = { ...blankCard('p', 'user', 'P', at, { botId: null, parent: null, model: 'm', cwd: '/' }), machine, epoch: 'e' }
  const subId = client.getSnapshot().state.cardsSubId!
  transport.emit({ type: 'card_changed', subId, card })
  transport.emit({ type: 'cards_caught_up', subId, cursor: { epoch: 'cards', cardSeq: card.cardSeq } })
  const stop = client.watchThread(key)
  transport.emit({ type: 'thread_caught_up', subId: client.getSnapshot().state.threads[key]!.subId!, threadId: 'p', machine,
    cursor: { epoch: 'e', seq: 300 }, nativeAgents: [], nativeAgentsFrom: 2, nativeAgentsTruncated: 1 })
  const errors = vi.fn()
  const recovery = new AgentHistoryRecovery(client, key, errors)
  return { store: getAgentProjectionStore(client, key), errors, recovery, dispose() { recovery.close(); stop() } }
}

describe('detached native agent recovery', () => {
  it.each([null, 'peer', 'summary'])('recovers all 11 workflow members and intermediate parent items on %s', async source => {
    const peer = source === 'summary' ? null : source
    const f = fixture(), owner = peer ? remote(f, peer) : f
    const machine = peer ? { nodeId: peer, name: peer } : undefined
    const root = { ...blankCard('p', 'user', 'Root', at, { botId: null, parent: null, model: 'm', cwd: '/' }), ...(machine && { machine }) }
    const workflow = { taskId: 'wf', workflowName: 'Review', status: 'completed', phases: [],
      unphasedCounts: { total: 11, completed: 11, running: 0, failed: 0, queued: 0 },
      agents: Array.from({ length: 11 }, (_, index) => ({ index, label: `Member ${index}`, state: 'completed', tokens: index + 1 })) }
    const completed = (seq: number, id: string, extra: object) => line(seq, at, { type: 'item.completed', runId: 'r', engineLocator: null,
      item: item('p', 'r', `item-${seq}`, at, { type: 'subagent', origin: 'provider_native', driver: 'codex', subagentId: id,
        providerInstanceId: 'provider', childThreadId: null, prompt: 'script', result: null, ...extra }) })
    const page = async (lines: LogLine[], hasMore: boolean) => {
      f.transport.emit({ type: 'page', reqId: f.transport.pages().at(-1)!.reqId, threadId: 'p', ...(machine && { machine }), lines, hasMore })
      await flush()
    }
    try {
      if (source === 'summary') {
        const summary = (id: string, seq: number, driver: 'codex' | 'claudeAgent' = 'codex', firstSeq = seq) => ({
          driver, subagentId: id, runId: 'r', status: 'completed' as const, itemId: `item-${seq}`, firstSeq, lastSeq: seq, firstAt: at, lastAt: at,
        })
        f.transport.emit({ type: 'thread_caught_up', subId: f.sub.subId, threadId: 'p', cursor: { epoch: 'e', seq: 301 },
          nativeAgentsFrom: 1, nativeAgentsTruncated: 0, nativeAgents: [
            summary('wf', 2), summary('wf', 4, 'claudeAgent'), summary('child', 5), summary('parent', 6, 'codex', 1),
          ] })
      }
      const views = f.client.getSnapshot().state.threads
      owner.recovery.start()
      if (source === 'summary') {
        expect(f.transport.pages().map(p => p.before)).toEqual([7])
        await page([], false)
        expect(owner.errors).toHaveBeenCalledOnce()
        expect(owner.store.getSnapshot().complete).toBe(false)
        owner.recovery.retry()
      }
      await page([agent(6, 'parent'), completed(5, 'child', { parentItemId: 'item-3' })], true)
      await page([agent(1, 'parent'), completed(2, 'wf', { workflow }), agent(3, 'parent'), completed(4, 'wf', { driver: 'claudeAgent' })], false)
      const projection = owner.store.getSnapshot()
      expect(owner.errors).toHaveBeenCalledTimes(source === 'summary' ? 1 : 0)
      expect(projection).toMatchObject({ complete: true, counts: { total: 15, done: 15 } })
      const roots = workerTree(root, {}, projection.entries, null).children
      const group = roots.find(node => node.agent?.isWorkflow)
      expect(group?.agent).toMatchObject({ driver: 'codex', title: 'Review', task: null })
      expect(group?.children.map(n => n.agent?.tokens)).toEqual(workflow.agents.map(a => a.tokens))
      expect(roots.find(n => n.agent?.driver === 'claudeAgent')?.agent?.isWorkflow).toBeUndefined()
      expect(roots.find(n => n.agent?.itemId === 'item-6')?.children[0]?.agent?.subagentId).toBe('child')
      expect(f.client.getSnapshot().state.threads).toBe(views)
    } finally { owner.dispose(); if (peer) f.dispose() }
  })
  it.each([
    { peer: 'a', source: 'b', threadId: 'p', epoch: 'e' },
    { peer: 'a', source: null, threadId: 'p', epoch: 'e' },
    { peer: null, source: 'a', threadId: 'p', epoch: 'e' },
    { peer: 'a', source: 'a', threadId: 'other', epoch: 'e' },
    { peer: 'a', source: 'a', threadId: 'p', epoch: 'old' },
  ])('rejects a page for $peer from $source/$threadId at epoch $epoch', async ({ peer, source, threadId, epoch }) => {
    const f = fixture(), owner = peer ? remote(f, peer) : f
    try {
      owner.recovery.start()
      f.transport.emit({ type: 'page', reqId: f.transport.pages()[0]!.reqId, threadId, epoch,
        ...(source && { machine: { nodeId: source, name: 'a' } }), lines: [agent(1)], hasMore: false })
      await flush()
      expect(owner.errors).toHaveBeenCalledOnce()
      expect(owner.store.getSnapshot()).toMatchObject({ complete: false, entries: [] })
    } finally { owner.dispose(); if (peer) f.dispose() }
  })

  it('shares one detached page walk, deduplicates over 256 records and keeps completed history after a surface closes', async () => {
    const f = fixture(), second = new AgentHistoryRecovery(f.client, 'p')
    const view = f.client.getSnapshot().state.threads.p
    const notify = vi.fn(); const unlisten = f.client.subscribe(notify)
    f.recovery.start(); f.recovery.start(); second.start()
    expect(f.transport.pages()).toHaveLength(1)
    expect(f.transport.pages()[0]).toMatchObject({ before: 301, limit: 256 })
    expect(f.store.getSnapshot()).toMatchObject({ complete: false, nativeAgentsDropped: 300 })
    const page1 = Array.from({ length: 256 }, (_, i) => agent(i + 45))
    f.recovery.close()
    f.answer(f.transport.pages()[0]!, [...page1, page1[0]!], true)
    await flush()
    expect(f.transport.pages()).toHaveLength(2)
    expect(f.transport.pages()[1]).toMatchObject({ before: 45, limit: 256 })
    expect(f.store.getSnapshot().complete).toBe(false)
    f.answer(f.transport.pages()[1]!, [end(2, 'unrelated'), ...Array.from({ length: 44 }, (_, i) => agent(i + 1, String(i + 1), i === 0 ? 'running' : 'completed'))], false)
    await flush()
    second.close()
    expect(f.transport.pages()).toHaveLength(2)
    const result = f.store.getSnapshot()
    expect(result.complete).toBe(true)
    expect(result.nativeAgentsDropped).toBe(0)
    expect(result.counts.total).toBe(300)
    expect(result.entries.find(e => e.subagentId === '1')?.lifecycle).toBe('interrupted')
    expect(result.entries.find(e => e.subagentId === '300')?.lifecycle).toBe('done')
    expect(f.client.getSnapshot().state.threads.p).toBe(view)
    expect(notify).not.toHaveBeenCalled()
    unlisten(); f.dispose()
  })

  it('keeps the latest item by sequence and honors late items after a run end', async () => {
    const f = fixture(); f.recovery.start()
    f.answer(f.transport.pages()[0]!, [agent(8, 'same', 'running'), end(7), agent(5, 'same', 'completed'), agent(5, 'same', 'completed')], false)
    await flush()
    const entry = f.store.getSnapshot().entries.find(e => e.subagentId === 'same')
    // The loaded run.finished at 301 is later than the late item.
    expect(entry).toMatchObject({ itemId: 'item-8', task: 'task 8', lifecycle: 'interrupted' })
    expect(f.store.getSnapshot().counts.total).toBe(1)
    f.dispose()
  })

  const call = (seq: number, runId: string, id: string, subagentId = 'shared', extra = {}) => line(seq, at, { type: 'item.completed', runId, engineLocator: null,
    item: item('p', runId, id, at, { type: 'subagent', origin: 'provider_native', driver: 'codex', subagentId, providerInstanceId: 'codex', childThreadId: null, prompt: 'task', result: null, ...extra }) })
  const workflow = { taskId: 'wf', workflowName: 'Review', status: 'completed', phases: [], agents: [{ index: 0, state: 'completed', agentId: 'shared' }],
    unphasedCounts: { total: 1, completed: 1, running: 0, failed: 0, queued: 0 } }
  const first = call(1, 'r0', 'i1'), member = call(2, 'r1', 'i2'), reused = call(3, 'r2', 'i3'), other = call(4, 'r2', 'i2', 'other')
  it.each([
    { source: 'older workflow', runId: 'r1', subagentId: 'shared', pages: [[reused], [call(1, 'r1', 'wf', 'wf', { workflow }), member]] },
    { source: 'one page', runId: 'r2', subagentId: 'other', pages: [[first, member, reused, other]] },
    { source: 'split pages', runId: 'r2', subagentId: 'other', pages: [[member, reused, other], [first]] },
  ])('preserves the exact approval and detail across reused task and item ids ($source)', async ({ pages, runId, subagentId }) => {
    const f = fixture()
    try {
      const ask = line(302, at, { type: 'request.opened', requestId: 'q', runId, itemId: 'i2', kind: 'approval', summary: 'Review' })
      f.transport.emit({ type: 'thread_event', subId: f.sub.subId, threadId: 'p', line: ask })
      f.recovery.start()
      for (const [i, lines] of pages.entries()) {
        f.answer(f.transport.pages()[i]!, lines, i + 1 < pages.length)
        await flush()
      }
      expect(f.store.getSnapshot()).toMatchObject({ complete: true, counts: { needsYou: 1 } })
      expect(f.store.getSnapshot().entries.filter(e => e.needsYou)).toMatchObject([{ runId, subagentId, itemId: 'i2' }])
    } finally { f.dispose() }
  })

  it.each(['before', 'after'])('ignores pages settled %s the last close even on immediate remount', async (timing) => {
    const f = fixture(); f.recovery.start()
    const request = f.transport.pages()[0]!
    const view = f.client.getSnapshot().state.threads.p
    if (timing === 'before') f.answer(request, [agent(1)], true)
    f.recovery.close(); f.recovery.start()
    if (timing === 'after') f.answer(request, [agent(1)], true)
    await flush()
    expect(f.transport.pages()).toHaveLength(2)
    expect(f.client.getSnapshot().state.threads.p).toBe(view)
    expect(f.store.getSnapshot().complete).toBe(false)
    f.answer(f.transport.pages()[1]!, [agent(1, 'remounted')], false)
    await flush()
    expect(f.store.getSnapshot().entries.map(e => e.subagentId)).toEqual(['remounted'])
    expect(f.errors).not.toHaveBeenCalled()
    f.dispose()
  })

  it('invalidates an in-flight page on reset and only resumes in the new epoch', async () => {
    const f = fixture(), second = new AgentHistoryRecovery(f.client, 'p')
    f.recovery.start(); second.start()
    const old = f.transport.pages()[0]!
    f.transport.emit({ type: 'thread_reset', subId: f.sub.subId, threadId: 'p', reason: 'epoch_changed', epoch: 'new' })
    f.transport.emit({ type: 'thread_event', subId: f.sub.subId, threadId: 'p', line: end(20) })
    f.caughtUp('new', 20)
    expect(f.transport.pages()).toHaveLength(2)
    second.close()
    f.answer(old, [agent(1, 'old')], false)
    await flush()
    f.answer(f.transport.pages()[1]!, [agent(1, 'new')], false)
    await flush()
    expect(f.store.getSnapshot().entries.map(e => e.subagentId)).toEqual(['new'])
    expect(f.store.getSnapshot().complete).toBe(true)
    expect(f.errors).not.toHaveBeenCalled()
    f.dispose()
  })

  it('keeps a newer snapshot authoritative over an older recovered item', async () => {
    const f = fixture()
    f.transport.emit({ type: 'thread_caught_up', subId: f.sub.subId, threadId: 'p', cursor: { epoch: 'e', seq: 301 },
      nativeAgentsFrom: 2, nativeAgentsTruncated: 2, nativeAgents: [{ driver: 'codex', subagentId: 'same', runId: 'r', status: 'completed',
        itemId: 'newer', firstSeq: 1, lastSeq: 10, firstAt: at, lastAt: at, title: 'newer snapshot' }] })
    f.recovery.start()
    f.answer(f.transport.pages()[0]!, [agent(1, 'same', 'running')], false)
    await flush()
    expect(f.store.getSnapshot().entries[0]).toMatchObject({ itemId: 'newer', title: 'newer snapshot', lifecycle: 'done' })
    f.dispose()
  })

  it('restarts completed recovery when a later snapshot reports more evictions, but not for unchanged coverage', async () => {
    const f = fixture(); f.recovery.start()
    f.answer(f.transport.pages()[0]!, [agent(1, 'old')], false)
    await flush()
    expect(f.store.getSnapshot().complete).toBe(true)
    f.caughtUp()
    expect(f.transport.pages()).toHaveLength(1)
    f.transport.emit({ type: 'thread_caught_up', subId: f.sub.subId, threadId: 'p', cursor: { epoch: 'e', seq: 301 },
      nativeAgents: [], nativeAgentsFrom: 2, nativeAgentsTruncated: 301 })
    expect(f.transport.pages()).toHaveLength(2)
    expect(f.store.getSnapshot()).toMatchObject({ complete: false, nativeAgentsDropped: 301 })
    f.answer(f.transport.pages()[1]!, [agent(1, 'old'), agent(2, 'evicted')], false)
    await flush()
    expect(f.store.getSnapshot()).toMatchObject({ complete: true, nativeAgentsDropped: 0 })
    expect(f.store.getSnapshot().counts.total).toBe(2)
    f.transport.emit({ type: 'thread_caught_up', subId: f.sub.subId, threadId: 'p', cursor: { epoch: 'e', seq: 301 },
      nativeAgents: [], nativeAgentsFrom: 2, nativeAgentsTruncated: 301 })
    expect(f.transport.pages()).toHaveLength(2)
    const driver = { acpRegistry: { agentId: 'example' } }
    const refresh = () => f.transport.emit({ type: 'thread_caught_up', subId: f.sub.subId, threadId: 'p', cursor: { epoch: 'e', seq: 310 },
      nativeAgentsFrom: 1, nativeAgents: [{ driver, subagentId: 'new', runId: 'r', status: 'completed',
        firstSeq: 305, lastSeq: 305, firstAt: at, lastAt: at }] })
    refresh()
    expect(f.transport.pages()[2]).toMatchObject({ before: 306, limit: 1 })
    f.answer(f.transport.pages()[2]!, [agent(305, 'new', 'completed', 'acpRegistry')], true)
    await flush()
    expect(f.store.getSnapshot()).toMatchObject({ complete: true, entries: [{ driver: JSON.stringify(driver), task: 'task 305' }] })
    refresh()
    expect(f.transport.pages()).toHaveLength(3)
    f.dispose()
  })

  it('does not declare completeness on transport error or disconnect', async () => {
    const f = fixture(); f.recovery.start()
    const req = f.transport.pages()[0]!
    f.transport.emit({ type: 'error', reqId: req.reqId, code: 'not_available', message: 'unavailable' })
    await flush()
    expect(f.errors).toHaveBeenCalledOnce()
    expect(f.store.getSnapshot().complete).toBe(false)
    expect(f.transport.pages()).toHaveLength(1)
    f.dispose()
    const g = fixture(); g.recovery.start(); g.transport.close(); await flush()
    expect(g.errors).toHaveBeenCalledOnce()
    expect(g.store.getSnapshot().complete).toBe(false)
    g.dispose()
  })

  it('updates recovered agents when a run finishes after recovery and does not repeat completed recovery', async () => {
    vi.useFakeTimers()
    try {
      const f = fixture()
      f.transport.emit({ type: 'thread_caught_up', subId: f.sub.subId, threadId: 'p', cursor: { epoch: 'e', seq: 301 },
        nativeAgentsFrom: 1, nativeAgents: [{ driver: 'codex', subagentId: 'late-run', runId: 'other', status: 'running',
          itemId: 'item-1', firstSeq: 1, lastSeq: 1, firstAt: at, lastAt: at }] })
      f.recovery.start()
      const line = agent(1, 'late-run', 'running')
      if (line.type !== 'item.completed') throw new Error('expected item')
      f.answer(f.transport.pages()[0]!, [{ ...line, runId: 'other', item: { ...line.item, runId: 'other' } }], false)
      await flush()
      expect(f.store.getSnapshot().entries[0]?.lifecycle).toBe('running')
      f.transport.emit({ type: 'thread_event', subId: f.sub.subId, threadId: 'p', line: end(302, 'other') })
      vi.advanceTimersByTime(1000)
      expect(f.store.getSnapshot().entries[0]?.lifecycle).toBe('interrupted')
      f.recovery.close()
      const reopened = new AgentHistoryRecovery(f.client, 'p')
      reopened.start()
      expect(f.transport.pages()).toHaveLength(1)
      reopened.close(); f.dispose()
    } finally { vi.useRealTimers() }
  })

  it('times out without declaring completion and swallows a late page', async () => {
    vi.useFakeTimers()
    try {
      const f = fixture(); f.client.commandTimeoutMs = 20; f.recovery.start()
      const request = f.transport.pages()[0]!
      vi.advanceTimersByTime(20); await flush()
      expect(f.errors).toHaveBeenCalledOnce()
      expect(f.store.getSnapshot().complete).toBe(false)
      f.answer(request, [agent(1)], false); await flush()
      expect(f.transport.pages()).toHaveLength(1)
      expect(f.store.getSnapshot().entries).toHaveLength(0)
      f.dispose()
    } finally { vi.useRealTimers() }
  })

  it('retries only the failed visible generation once and completes without changing the transcript', async () => {
    const f = fixture(); f.recovery.start()
    const view = f.client.getSnapshot().state.threads.p
    f.transport.emit({ type: 'error', reqId: f.transport.pages()[0]!.reqId, code: 'not_available', message: 'temporary' })
    await vi.waitFor(() => expect(f.errors).toHaveBeenCalledOnce())
    const errors = vi.fn(), clear = vi.fn()
    const second = new AgentHistoryRecovery(f.client, 'p', errors, clear)
    second.start()
    expect(errors).toHaveBeenCalledOnce()
    f.recovery.retry(); second.retry()
    expect(clear).toHaveBeenCalledOnce()
    second.close()
    expect(f.transport.pages()).toHaveLength(2)
    f.answer(f.transport.pages()[1]!, [agent(1), agent(2)], false)
    await vi.waitFor(() => expect(f.store.getSnapshot().complete).toBe(true))
    expect(f.store.getSnapshot().counts.total).toBe(2)
    expect(f.client.getSnapshot().state.threads.p).toBe(view)
    f.recovery.close(); f.recovery.retry()
    expect(f.transport.pages()).toHaveLength(2)
    f.dispose()
  })
})
