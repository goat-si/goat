import { describe, expect, it, vi } from 'vitest'
import { HostClient } from '../host/client.ts'
import { blankCard, item, line } from '../host/fakeHost.ts'
import { memoryStorage } from '../host/outbox.ts'
import { threadKey } from '../host/threadIdentity.ts'
import type { ConnectionState, Transport } from '../host/transport.ts'
import type { ClientFrame, HostFrame, LogLine } from '../host/wire.ts'
import { AgentHistoryRecovery } from './agentHistory.ts'
import { getAgentProjectionStore } from './projectionStore.ts'
import { workerTree } from './workerTree.ts'

const at = '2026-11-30T00:00:00Z'
const end = (seq: number, runId = 'r'): LogLine => ({ v: 1, seq, at, type: 'run.finished', runId, outcome: 'completed' })
const agent = (seq: number, id = String(seq), status: 'running' | 'completed' = 'completed'): LogLine => ({
  v: 1, seq, at, type: 'item.completed', runId: 'r', engineLocator: null,
  item: { ...item('p', 'r', `item-${seq}`, at, { type: 'subagent', origin: 'provider_native', driver: 'codex', subagentId: id,
    providerInstanceId: 'provider', childThreadId: null, prompt: `task ${seq}`, result: null }), status },
})
const flush = async () => { for (let i = 0; i < 5; i++) await Promise.resolve() }

class ScriptedTransport implements Transport {
  state: ConnectionState = 'connecting'
  sent: ClientFrame[] = []
  private frames = new Set<(frame: HostFrame) => void>()
  private states = new Set<(state: ConnectionState) => void>()
  send(frame: ClientFrame) { this.sent.push(frame) }
  onFrame(cb: (frame: HostFrame) => void) { this.frames.add(cb); return () => { this.frames.delete(cb) } }
  onState(cb: (state: ConnectionState) => void) { this.states.add(cb); return () => { this.states.delete(cb) } }
  emit(frame: HostFrame) { for (const cb of this.frames) cb(frame) }
  open() { this.state = 'open'; for (const cb of this.states) cb('open') }
  close() { this.state = 'closed'; for (const cb of this.states) cb('closed') }
  pages() { return this.sent.filter((f): f is Extract<ClientFrame, { type: 'read_page' }> => f.type === 'read_page') }
}

function fixture() {
  const transport = new ScriptedTransport()
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null })
  transport.open()
  const stopThread = client.watchThread('p')
  const sub = transport.sent.findLast(f => f.type === 'subscribe_thread')!
  if (sub.type !== 'subscribe_thread') throw new Error('missing subscription')
  const cards = transport.sent.find(f => f.type === 'subscribe_cards')!
  if (cards.type !== 'subscribe_cards') throw new Error('missing cards')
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
  it.each([null, 'peer'])('recovers all 11 workflow members and intermediate parent items on %s', async peer => {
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
      const views = f.client.getSnapshot().state.threads
      owner.recovery.start()
      await page([agent(6, 'parent'), completed(5, 'child', { parentItemId: 'item-3' })], true)
      await page([agent(1, 'parent'), completed(2, 'wf', { workflow }), agent(3, 'parent'), completed(4, 'wf', { driver: 'claudeAgent' })], false)
      const projection = owner.store.getSnapshot()
      expect(owner.errors).not.toHaveBeenCalled()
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
  it('keeps pages for the same raw thread on two peers and the local host separate', async () => {
    const f = fixture(), a = remote(f, 'a'), b = remote(f, 'b')
    try {
      a.recovery.start(); b.recovery.start(); f.recovery.start()
      const views = f.client.getSnapshot().state.threads
      const pages = f.transport.pages()
      expect(pages.map(p => [p.threadId, p.machine?.nodeId])).toEqual([['p', 'a'], ['p', 'b'], ['p', undefined]])
      for (const request of pages.reverse()) {
        const { reqId, threadId, machine } = request
        f.transport.emit({ type: 'page', reqId, threadId, ...(machine && { machine: { ...machine, name: 'renamed' } }),
          lines: [agent(1, machine?.nodeId ?? 'local')], hasMore: false })
      }
      await flush()
      for (const [owner, id] of [[a, 'a'], [b, 'b'], [f, 'local']] as const) {
        expect(owner.errors).not.toHaveBeenCalled()
        expect(owner.store.getSnapshot()).toMatchObject({ complete: true, entries: [{ subagentId: id }] })
      }
      expect(f.client.getSnapshot().state.threads).toBe(views)
    } finally { a.dispose(); b.dispose(); f.dispose() }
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

  it('keeps completed older workers when a second surface closes after a slower partial page', async () => {
    vi.useFakeTimers()
    const f = fixture(), second = new AgentHistoryRecovery(f.client, 'p')
    try {
      f.recovery.start(); second.start()
      const [first, ...duplicates] = f.transport.pages()
      f.answer(first!, [agent(1, 'older'), agent(2, 'recent')], false)
      await flush()
      for (const request of duplicates) f.answer(request, [agent(2, 'recent')], true)
      await flush()
      second.close()
      vi.advanceTimersByTime(1000)
      expect(f.store.getSnapshot()).toMatchObject({ complete: true, nativeAgentsDropped: 0, counts: { total: 2 } })
      expect(f.transport.pages()).toHaveLength(1)
    } finally { second.close(); f.dispose(); vi.useRealTimers() }
  })

  it('pages over 256 records once at a time, deduplicates, interrupts ended runs and completes without transcript pollution', async () => {
    const f = fixture()
    const view = f.client.getSnapshot().state.threads.p
    const notify = vi.fn(); const unlisten = f.client.subscribe(notify)
    f.recovery.start(); f.recovery.start()
    expect(f.transport.pages()).toHaveLength(1)
    expect(f.transport.pages()[0]).toMatchObject({ before: 301, limit: 256 })
    expect(f.store.getSnapshot()).toMatchObject({ complete: false, nativeAgentsDropped: 300 })
    const page1 = Array.from({ length: 256 }, (_, i) => agent(i + 45))
    f.answer(f.transport.pages()[0]!, [...page1, page1[0]!], true)
    await flush()
    expect(f.transport.pages()).toHaveLength(2)
    expect(f.transport.pages()[1]).toMatchObject({ before: 45, limit: 256 })
    expect(f.store.getSnapshot().complete).toBe(false)
    f.answer(f.transport.pages()[1]!, [end(2, 'unrelated'), ...Array.from({ length: 44 }, (_, i) => agent(i + 1, String(i + 1), i === 0 ? 'running' : 'completed'))], false)
    await flush()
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
    const f = fixture(); f.recovery.start()
    const old = f.transport.pages()[0]!
    f.transport.emit({ type: 'thread_reset', subId: f.sub.subId, threadId: 'p', reason: 'epoch_changed', epoch: 'new' })
    f.transport.emit({ type: 'thread_event', subId: f.sub.subId, threadId: 'p', line: end(20) })
    f.caughtUp('new', 20)
    expect(f.transport.pages()).toHaveLength(2)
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
    f.dispose()
  })

  it('continues past the first close but replaces a shared request once on native coverage loss', async () => {
    const f = fixture(), second = new AgentHistoryRecovery(f.client, 'p', f.errors)
    f.recovery.start(); second.start()
    f.recovery.close(); f.recovery.close()
    f.answer(f.transport.pages()[0]!, [agent(30)], true)
    await flush()
    expect(f.transport.pages().map(p => p.before)).toEqual([301, 30])
    f.recovery.start()
    f.transport.emit({ type: 'thread_caught_up', subId: f.sub.subId, threadId: 'p', cursor: { epoch: 'e', seq: 301 },
      nativeAgents: [], nativeAgentsFrom: 3, nativeAgentsTruncated: 300 })
    expect(f.transport.pages().map(p => p.before)).toEqual([301, 30, 301])
    second.close()
    f.answer(f.transport.pages()[1]!, [agent(1, 'stale')], false)
    await flush()
    expect(f.store.getSnapshot().complete).toBe(false)
    f.answer(f.transport.pages()[2]!, [agent(1, 'fresh')], false)
    await flush()
    expect(f.store.getSnapshot().entries.map(e => e.subagentId)).toEqual(['fresh'])
    expect(f.store.getSnapshot().complete).toBe(true)
    expect(f.errors).not.toHaveBeenCalled()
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
      const f = fixture(); f.recovery.start()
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
