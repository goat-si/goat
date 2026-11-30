import { afterEach, describe, expect, it, vi } from 'vitest'
import type { HostClient, HostSnapshot } from '../host/client.ts'
import { emptyState, emptyThread } from '../host/store.ts'
import { blankCard, item } from '../host/fakeHost.ts'
import type { NativeAgentRecord } from './model.ts'
import { getAgentProjectionStore } from './projectionStore.ts'

function fixture() {
  let snapshot = { state: { ...emptyState(), cardsCaughtUp: true, threads: { p: { ...emptyThread('p', 'sub'), caughtUp: true, cursor: { epoch: 'e', seq: 1 } } } }, connection: 'open', fromCache: false, outbox: [], demo: null } as HostSnapshot
  const listeners = new Set<() => void>()
  const client = { getSnapshot: () => snapshot, subscribe: (fn: () => void) => { listeners.add(fn); return () => listeners.delete(fn) } } as unknown as HostClient
  return { client, listeners, change: (next: HostSnapshot) => { snapshot = next; listeners.forEach(fn => fn()) }, get: () => snapshot }
}
const record: NativeAgentRecord = { epoch: 'e', nativeKey: 'n', itemId: 'i', driver: 'd', subagentId: 's', childThreadId: null, status: 'running', title: null, task: null, provider: null, model: null, firstSeq: 1, lastSeq: 1, firstAt: 1, lastAt: 1 }
afterEach(() => vi.useRealTimers())

describe('agent projection store', () => {
  it.each([
    { name: 'older live item', snapshotOrdinal: 5, liveOrdinal: 4, lifecycle: 'done', itemId: 'snapshot' },
    { name: 'newer live item', snapshotOrdinal: 5, liveOrdinal: 6, lifecycle: 'running', itemId: 'live' },
    { name: 'zero snapshot ordinal', snapshotOrdinal: 0, liveOrdinal: 1, lifecycle: 'running', itemId: 'live' },
    { name: 'unknown snapshot ordinal', snapshotOrdinal: undefined, liveOrdinal: 6, lifecycle: 'done', itemId: 'snapshot' },
  ])('orders $name through the snapshot adapter', ({ snapshotOrdinal, liveOrdinal, lifecycle, itemId }) => {
    const f = fixture(), state = f.get().state
    const at = '2026-11-30T00:00:00Z'
    const agent = { driver: 'codex' as const, subagentId: 's', runId: 'r', status: 'completed' as const, itemId: 'snapshot', ...(snapshotOrdinal === undefined ? {} : { itemOrdinal: snapshotOrdinal }), firstSeq: 1, lastSeq: 2, firstAt: at, lastAt: at }
    const live = { ...item('p', 'r', 'live', at, { type: 'subagent', origin: 'provider_native', driver: 'codex', subagentId: 's', providerInstanceId: 'p', childThreadId: null, prompt: 'live', result: null }), ordinal: liveOrdinal, status: 'running' as const }
    const view = { ...state.threads.p!, nativeAgents: [agent], running: { live }, lines: [] }
    const card = { ...blankCard('p', 'user', 'P', at, { botId: null, parent: null, model: 'm', cwd: '/' }), epoch: 'e', activeRunId: 'r' }
    f.change({ ...f.get(), state: { ...state, cards: { p: card }, threads: { p: view } } })
    expect(getAgentProjectionStore(f.client, 'p').getSnapshot().entries[0]).toMatchObject({ lifecycle, itemId })
  })
  it('bridges snapshot item identities and matches live updates against the latest', () => {
    vi.useFakeTimers(); vi.setSystemTime(0)
    const f = fixture(), state = f.get().state
    const agent = { driver: 'codex' as const, subagentId: 's', runId: 'r', status: 'running' as const, itemId: 'latest', firstItemId: 'first', firstSeq: 1, lastSeq: 2, firstAt: '2026-11-30T00:00:00Z', lastAt: '2026-11-30T00:00:00Z' }
    const view = { ...state.threads.p!, nativeAgents: [agent], lines: [{ v: 1 as const, seq: 1, at: agent.firstAt, type: 'request.opened' as const, requestId: 'q', runId: 'r', itemId: 'first', kind: 'approval' as const, summary: 'Review' }] }
    f.change({ ...f.get(), state: { ...state, threads: { p: view } } })
    const store = getAgentProjectionStore(f.client, 'p')
    expect(store.getSnapshot().counts.needsYou).toBe(1)
    const live = item('p', 'r', 'latest', '2026-11-30T00:00:01Z', { type: 'subagent', origin: 'provider_native', driver: 'codex', subagentId: 's', providerInstanceId: 'p', childThreadId: null, prompt: 'live', result: null })
    const off = store.subscribe(() => {})
    const runningView = { ...view, running: { latest: live } }
    f.change({ ...f.get(), state: { ...state, threads: { p: runningView } } })
    vi.advanceTimersByTime(1000)
    expect(store.getSnapshot().entries[0]?.task).toBe('live')
    off()
  })
  it('projects snapshot completeness, truncation, model and live run identity', () => {
    vi.useFakeTimers(); vi.setSystemTime(0)
    const f = fixture(), store = getAgentProjectionStore(f.client, 'p')
    const off = store.subscribe(() => {}), state = f.get().state
    const agent = { driver: 'codex' as const, subagentId: 's', runId: 'r', status: 'running' as const, model: 'model', firstSeq: 1, lastSeq: 2, firstAt: '2026-11-30T00:00:00Z', lastAt: '2026-11-30T00:00:00Z' }
    const change = (view: typeof state.threads.p) => { f.change({ ...f.get(), state: { ...state, threads: { p: view! } } }); vi.advanceTimersByTime(1000) }
    const view = { ...state.threads.p!, hasOlder: true, nativeAgents: [agent], nativeAgentsFrom: 1, nativeAgentsTruncated: 0 }
    change(view)
    expect(store.getSnapshot().complete).toBe(true)
    expect(store.getSnapshot().entries[0]).toMatchObject({ model: 'model', createdAt: Date.parse(agent.firstAt) })
    change({ ...view, nativeAgentsTruncated: undefined })
    expect(store.getSnapshot()).toMatchObject({ complete: true, nativeAgentsDropped: 0 })
    const live = item('p', 'other-run', 'i', '2026-11-30T00:00:01Z', { type: 'subagent', origin: 'provider_native', driver: 'codex', subagentId: 's', providerInstanceId: 'p', childThreadId: null, prompt: 'live', result: null })
    change({ ...view, running: { i: live } } as typeof view)
    expect(store.getSnapshot().entries[0]?.task).toBeNull()
    change({ ...view, running: { i: { ...live, runId: 'r' } } } as typeof view)
    expect(store.getSnapshot().entries[0]?.task).toBe('live')
    change({ ...view, nativeAgentsFrom: 2, nativeAgentsTruncated: 3 })
    expect(store.getSnapshot()).toMatchObject({ complete: false, nativeAgentsDropped: 3 })
    change({ ...view, nativeAgentsTruncated: 3 })
    expect(store.getSnapshot()).toMatchObject({ complete: false, nativeAgentsDropped: 3 })
    change({ ...view, nativeAgentsFrom: 2 })
    expect(store.getSnapshot().complete).toBe(false)
    change({ ...view, nativeAgentsFrom: undefined })
    expect(store.getSnapshot().complete).toBe(false)
    change({ ...view, nativeAgents: [] })
    expect(store.getSnapshot().entries).toHaveLength(0)
    off()
  })
  it('shares a controller and publishes the latest of 30 changes once per second', () => {
    vi.useFakeTimers(); vi.setSystemTime(0)
    const f = fixture(), store = getAgentProjectionStore(f.client, 'p'), listener = vi.fn()
    expect(getAgentProjectionStore(f.client, 'p')).toBe(store)
    const off = store.subscribe(listener), first = store.getSnapshot()
    for (let i = 0; i < 30; i++) f.change({ ...f.get(), fromCache: i === 29 })
    expect(store.getSnapshot()).toBe(first)
    expect(listener).toHaveBeenCalledTimes(1)
    expect(vi.getTimerCount()).toBe(1)
    vi.advanceTimersByTime(1000)
    expect(listener).toHaveBeenCalledTimes(2)
    expect(store.getSnapshot().stale).toBe(true)
    expect(store.getSnapshot().sourceRevision).toBe(first.sourceRevision + 1)
    f.change({ ...f.get(), fromCache: false })
    off()
    expect(vi.getTimerCount()).toBe(0)
    expect(f.listeners.size).toBe(0)
  })
  it('publishes final recovered data and ignores old epochs after reset', () => {
    vi.useFakeTimers(); vi.setSystemTime(0)
    const f = fixture(), store = getAgentProjectionStore(f.client, 'p')
    const off = store.subscribe(() => {})
    const token = store.getRecoveryGeneration()!
    store.setRecoveredHistory({ epoch: 'e', entries: new Map([['n', record]]), complete: true, truncatedCount: 0 }, token)
    expect(store.getSnapshot().entries).toHaveLength(1)
    expect(store.getSnapshot().complete).toBe(true)
    const state = f.get().state
    f.change({ ...f.get(), state: { ...state, threads: { p: { ...emptyThread('p', 'sub'), cursor: null } } } })
    f.change({ ...f.get(), state: { ...state, threads: { p: { ...state.threads.p!, cursor: { epoch: 'next', seq: 1 } } } } })
    store.setRecoveredHistory({ epoch: 'e', entries: new Map([['n', record]]), complete: true, truncatedCount: 0 }, token)
    vi.advanceTimersByTime(1000)
    expect(store.getSnapshot().entries).toHaveLength(0)
    off()
  })
  it('accepts a structural running record only for a valid cursor and matching card epoch', () => {
    vi.useFakeTimers(); vi.setSystemTime(0)
    const f = fixture(), store = getAgentProjectionStore(f.client, 'p')
    const off = store.subscribe(() => {})
    const live = item('p', 'r', 'i', '2026-11-30T00:00:00Z', { type: 'subagent', origin: 'provider_native', driver: 'd', subagentId: 's', providerInstanceId: 'p', childThreadId: null, prompt: 'task', result: null })
    const state = f.get().state
    const view = { ...state.threads.p!, running: { i: live } }
    f.change({ ...f.get(), state: { ...state, threads: { p: view } } })
    vi.advanceTimersByTime(1000)
    expect(store.getSnapshot().entries).toHaveLength(1)
    f.change({ ...f.get(), state: { ...state, threads: { p: { ...view, cursor: null } } } })
    expect(store.getSnapshot().entries).toHaveLength(0)
    const card = { ...blankCard('p', 'user', 'P', '2026-11-30T00:00:00Z', { botId: null, parent: null, model: 'm', cwd: '/' }), epoch: 'wrong' }
    f.change({ ...f.get(), state: { ...state, cards: { p: card }, threads: { p: view } } })
    expect(store.getSnapshot().entries).toHaveLength(0)
    off()
  })
  it('invalidates same-epoch recovery on a coalesced reset and rejects old generations', () => {
    vi.useFakeTimers(); vi.setSystemTime(0)
    const f = fixture(), store = getAgentProjectionStore(f.client, 'p'), listener = vi.fn()
    const off = store.subscribe(listener)
    const old = store.getRecoveryGeneration()!
    const recovered = { epoch: 'e', entries: new Map([['n', record]]), complete: true, truncatedCount: 0 }
    store.setRecoveredHistory(recovered, old)
    expect(store.getSnapshot().entries).toHaveLength(1)
    const state = f.get().state
    const resetView = { ...state.threads.p!, resetCount: 1 }
    f.change({ ...f.get(), state: { ...state, threads: { p: resetView } } })
    expect(store.getSnapshot().entries).toHaveLength(0)
    store.setRecoveredHistory(recovered, old)
    store.setRecoveredHistory({ ...recovered, epoch: 'old' }, store.getRecoveryGeneration()!)
    expect(store.getSnapshot().entries).toHaveLength(0)
    store.setRecoveredHistory(recovered, store.getRecoveryGeneration()!)
    expect(store.getSnapshot().entries).toHaveLength(1)
    expect(vi.getTimerCount()).toBe(0)
    off()
  })
  it('ignores unrelated host changes and batches incomplete recovery', () => {
    vi.useFakeTimers(); vi.setSystemTime(0)
    const f = fixture(), store = getAgentProjectionStore(f.client, 'p'), listener = vi.fn()
    const off = store.subscribe(listener), first = store.getSnapshot(), state = f.get().state
    f.change({ ...f.get(), state: { ...state, toolOutput: { p: {} }, threads: { p: { ...state.threads.p!, streaming: { x: 'text' } } } } })
    expect(vi.getTimerCount()).toBe(0)
    expect(store.getSnapshot()).toBe(first)
    store.setRecoveredHistory({ epoch: 'e', entries: new Map([['n', record]]), complete: false, truncatedCount: 0 }, store.getRecoveryGeneration()!)
    expect(store.getSnapshot()).toBe(first)
    vi.advanceTimersByTime(1000)
    expect(store.getSnapshot().entries).toHaveLength(1)
    expect(store.getSnapshot().complete).toBe(false)
    expect(listener).toHaveBeenCalledTimes(2)
    store.setRecoveredHistory({ epoch: 'e', entries: new Map(), complete: false, truncatedCount: 0 }, store.getRecoveryGeneration()!)
    expect(vi.getTimerCount()).toBe(1)
    store.setRecoveredHistory({ epoch: 'e', entries: new Map([['n', record]]), complete: true, truncatedCount: 0 }, store.getRecoveryGeneration()!)
    expect(store.getSnapshot().complete).toBe(true)
    expect(vi.getTimerCount()).toBe(0)
    off()
  })
})
