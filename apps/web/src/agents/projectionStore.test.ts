import { afterEach, describe, expect, it, vi } from 'vitest'
import { CLOSED_THREADS_KEPT } from '@goat2/client'
import type { HostClient } from "../host/client.ts";
import type { HostSnapshot } from "@goat2/client";
import { emptyState, emptyThread } from '../host/store.ts'
import { blankCard, item, line } from '../host/fakeHost.ts'
import { stopTarget } from './stopAgents.ts'
import { findAgentEntry } from './workflowAgents.ts'
import type { NativeAgentRecord } from './model.ts'
import { getAgentProjectionStore, nativeHistoryRange } from './projectionStore.ts'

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
    const late = { ...agent, firstSeq: 4, lastSeq: 4 }
    const tail = { ...view, nativeAgents: [late], lines: [{ v: 1 as const, at: agent.lastAt, type: 'run.finished' as const, outcome: 'completed' as const, runId: 'r', seq: 5 }] }
    change({ ...tail, lines: [{ ...tail.lines[0]!, seq: 4 }, ...tail.lines] })
    const token = store.getRecoveryGeneration()!
    store.setRecoveredHistory({ epoch: 'e', entries: new Map(), truncatedCount: 0, complete: true }, token)
    change(tail)
    expect(nativeHistoryRange(tail)).toMatchObject({ first: 4, before: 5 })
    expect(store.getSnapshot().complete).toBe(false)
    const trimmed = { ...tail, nativeAgentsFrom: 2, nativeAgentsTruncated: 1 }
    change({ ...trimmed, lines: [line(4, agent.lastAt, { type: 'item.completed', runId: 'r', engineLocator: null, item: live }), ...tail.lines] })
    store.setRecoveredHistory({ epoch: 'e', entries: new Map(), truncatedCount: 0, complete: true }, store.getRecoveryGeneration()!)
    expect(store.getSnapshot().complete).toBe(true)
    change(trimmed)
    expect(store.getSnapshot().complete).toBe(false)
    off()
  })
  it('keeps the registry identity from the first live item to timeline selection and Stop', () => {
    vi.useFakeTimers()
    const f = fixture(), state = f.get().state, at = '2026-11-30T00:00:00Z'
    const driver = { acpRegistry: { agentId: 'example' } }
    const live = { ...item('p', 'r', 'i', at, { type: 'subagent', origin: 'provider_native', driver: 'acpRegistry', subagentId: 's', providerInstanceId: 'p', childThreadId: null, prompt: 'Review', result: null }), status: 'running' as const }
    const work = { taskId: 's', itemId: 'i', driver, kind: 'subagent' as const, runId: 'r', status: 'running' as const, startedAt: at, updatedAt: at }
    const view = { ...state.threads.p!, running: { i: live }, liveWork: { revision: 1, total: 1, items: [work] } }
    f.change({ ...f.get(), state: { ...state, threads: { p: view } } })
    const store = getAgentProjectionStore(f.client, 'p'), off = store.subscribe(() => {})
    const { entries } = store.getSnapshot()
    expect(entries).toHaveLength(1)
    expect(findAgentEntry(entries, 'native:p:acpRegistry:s')).toMatchObject({ task: 'Review', driver: JSON.stringify(driver) })
    expect(stopTarget(entries[0]!)).toEqual({ kind: 'native', driver, expectedRunId: 'r', subagentId: 's' })
    f.change({ ...f.get(), state: { ...state, threads: { p: { ...view, liveWork: null, endingWork: [work] } } } })
    vi.advanceTimersByTime(1000)
    expect(store.getSnapshot().entries).toMatchObject([{ task: 'Review', canStop: false, driver: JSON.stringify(driver) }])
    const done = line(2, at, { type: 'item.completed', runId: 'r', engineLocator: null, item: { ...live, status: 'completed' } })
    f.change({ ...f.get(), state: { ...state, threads: { p: { ...view, running: {}, lines: [done] } } } })
    vi.advanceTimersByTime(1000)
    expect(findAgentEntry(store.getSnapshot().entries, entries[0]!.key)).toMatchObject({ registryDriver: driver, lifecycle: 'done' })
    f.change({ ...f.get(), state: { ...state, threads: { p: { ...view, running: {}, liveWork: null, lines: [done] } } } })
    vi.advanceTimersByTime(1000)
    expect(findAgentEntry(store.getSnapshot().entries, entries[0]!.key)).toMatchObject({ itemId: 'i', lifecycle: 'done', canStop: false })
    const stored = { ...record, driver: 'acpRegistry', status: 'completed', lastSeq: 2, runId: 'r' }
    store.setRecoveredHistory({ epoch: 'e', entries: new Map([['n', stored]]), complete: true, truncatedCount: 0 }, store.getRecoveryGeneration()!)
    expect(store.getSnapshot().entries.map(e => e.key)).toEqual([entries[0]!.key])
    f.change({ ...f.get(), state: { ...state, threads: { p: { ...view, running: {}, liveWork: null, lines: [done], resetCount: 1 } } } })
    expect(findAgentEntry(store.getSnapshot().entries, entries[0]!.key)).toBeUndefined()
    off()
  })
  it('reconciles delegated workers when the fleet first identifies this machine', () => {
    vi.useFakeTimers()
    const f = fixture()
    let publish!: Parameters<typeof f.client.watchFleetSummary>[0]
    const stop = vi.fn()
    Object.assign(f.client, { watchFleetSummary(cb: typeof publish) { publish = cb; return stop } })
    const base = blankCard('p', 'user', 'P', '2026-11-30T00:00:00Z', { botId: null, parent: null, model: 'm', cwd: '/' })
    const remote = { ...base, id: 'remote', machine: { nodeId: 'peer', name: 'Peer' }, launchedBy: { threadId: 'p', kind: 'launch' as const, via: 'delegate_task' as const, environmentId: 'local', environmentLabel: 'Local', threadTitle: 'P' } }
    f.change({ ...f.get(), state: { ...f.get().state, cards: { p: base, remote } } })
    const store = getAgentProjectionStore(f.client, 'p'), off = store.subscribe(() => {})
    expect(store.getSnapshot().entries).toHaveLength(0)
    publish({ snapshot: { machines: [{ status: { machine: { nodeId: 'local' } } }] } } as never)
    vi.advanceTimersByTime(1000)
    expect(store.getSnapshot().entries[0]?.childThreadId).toBe('remote')
    off()
    expect(stop).toHaveBeenCalledOnce()
  })
  it('shares a controller and publishes the latest of 30 changes once per second', () => {
    vi.useFakeTimers(); vi.setSystemTime(0)
    const f = fixture(), store = getAgentProjectionStore(f.client, 'p'), listener = vi.fn()
    expect(getAgentProjectionStore(f.client, 'p')).toBe(store)
    const off = store.subscribe(listener), first = store.getSnapshot()
    const graph = vi.fn(), stopGraph = store.subscribeGraphCards(graph), before = store.getGraphCards()
    for (let i = 0; i < 30; i++) f.change({ ...f.get(), fromCache: i === 29, state: { ...f.get().state, cards: {} } })
    expect(store.getGraphCards()).toBe(before)
    expect(graph).not.toHaveBeenCalled()
    expect(store.getSnapshot()).toBe(first)
    expect(listener).toHaveBeenCalledTimes(1)
    expect(vi.getTimerCount()).toBe(1)
    vi.advanceTimersByTime(1000)
    expect(listener).toHaveBeenCalledTimes(2)
    expect(store.getSnapshot().stale).toBe(true)
    expect(store.getSnapshot().sourceRevision).toBe(first.sourceRevision + 1)
    expect(store.getGraphCards()).toBe(f.get().state.cards)
    expect(graph).toHaveBeenCalledOnce()
    f.change({ ...f.get(), state: { ...f.get().state, cards: {} } })
    vi.advanceTimersByTime(1000)
    expect(graph).toHaveBeenCalledTimes(2)
    expect(listener).toHaveBeenCalledTimes(2)
    stopGraph()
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
  it('publishes nothing when another thread\'s card changes and the agents stay the same (PERF-P0-05)', () => {
    vi.useFakeTimers(); vi.setSystemTime(0)
    const f = fixture(), store = getAgentProjectionStore(f.client, 'p'), listener = vi.fn()
    const off = store.subscribe(listener), first = store.getSnapshot()
    expect(listener).toHaveBeenCalledTimes(1)
    const other = blankCard('other', 'user', 'Other', '2026-11-30T00:00:00Z', { botId: null, parent: null, model: 'm', cwd: '/' })
    for (let i = 0; i < 3; i++) {
      f.change({ ...f.get(), state: { ...f.get().state, cards: { ...f.get().state.cards, other: { ...other, updatedAt: '2026-11-30T00:00:0' + i + 'Z' } } } })
      vi.advanceTimersByTime(1000)
    }
    expect(store.getSnapshot()).toBe(first)
    expect(listener).toHaveBeenCalledTimes(1)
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
  it('releases HostSnapshot references on unsubscribe and evicts oldest closed stores past CLOSED_THREADS_KEPT', () => {
    const f = fixture()
    const snapshots: HostSnapshot[] = []
    const originalStores = new Map<string, ReturnType<typeof getAgentProjectionStore>>()
    const open = (id: string) => {
      const next: HostSnapshot = {
        ...f.get(),
        state: {
          ...f.get().state,
          threads: {
            ...f.get().state.threads,
            [id]: { ...emptyThread(id, `sub-${id}`), caughtUp: true, cursor: { epoch: `e-${id}`, seq: 1 } },
          },
        },
      }
      snapshots.push(next)
      f.change(next)
      const store = getAgentProjectionStore(f.client, id)
      originalStores.set(id, store)
      const off = store.subscribe(() => {})
      const token = store.getRecoveryGeneration()!
      store.setRecoveredHistory({
        epoch: `e-${id}`,
        entries: new Map([['n', { ...record, epoch: `e-${id}`, subagentId: id }]]),
        complete: true,
        truncatedCount: 0,
      }, token)
      return { store, off }
    }

    // Keep one active thread open across all churn.
    const active = open('active')
    const ids = Array.from({ length: CLOSED_THREADS_KEPT + 5 }, (_, i) => `t${i}`)
    for (const id of ids) {
      const { store, off } = open(id)
      off()
      // Unsubscribed store must never retain any HostSnapshot object in its fields.
      expect(Object.values(store).some(v => snapshots.includes(v as HostSnapshot))).toBe(false)
    }

    // Active store is unaffected and still the exact same instance.
    expect(getAgentProjectionStore(f.client, 'active')).toBe(active.store)
    expect(active.store.getSnapshot().entries).toHaveLength(1)

    // Oldest closed stores past CLOSED_THREADS_KEPT were evicted and cleared.
    const evictedIds = ids.slice(0, ids.length - CLOSED_THREADS_KEPT)
    const keptIds = ids.slice(-CLOSED_THREADS_KEPT)
    for (const id of keptIds) {
      expect(getAgentProjectionStore(f.client, id)).toBe(originalStores.get(id))
    }
    for (const id of evictedIds) {
      const evicted = originalStores.get(id)!
      expect(evicted.getSnapshot().entries).toHaveLength(0)
      expect(Object.values(evicted).some(v => snapshots.includes(v as HostSnapshot))).toBe(false)
      expect(getAgentProjectionStore(f.client, id)).not.toBe(evicted)
    }
    active.off()
  })
  it('updates closed LRU order on touch/re-open and preserves referential stability and idempotent unsubscribe', () => {
    vi.useFakeTimers(); vi.setSystemTime(0)
    const f = fixture()
    const makeThread = (id: string) => {
      f.change({
        ...f.get(),
        state: {
          ...f.get().state,
          threads: {
            ...f.get().state.threads,
            [id]: { ...emptyThread(id, `sub-${id}`), caughtUp: true, cursor: { epoch: `e-${id}`, seq: 1 } },
          },
        },
      })
    }
    const created = new Map<string, ReturnType<typeof getAgentProjectionStore>>()
    for (let i = 0; i < CLOSED_THREADS_KEPT; i++) {
      const id = `t${i}`
      makeThread(id)
      const store = getAgentProjectionStore(f.client, id)
      created.set(id, store)
      const off = store.subscribe(() => {})
      const snap = store.getSnapshot()
      expect(store.getSnapshot()).toBe(snap)
      off()
      // Calling unsubscribe twice must be a safe no-op.
      off()
    }

    // Re-open and close t0 so t1 becomes the oldest closed thread.
    const t0 = getAgentProjectionStore(f.client, 't0')
    expect(t0).toBe(created.get('t0'))
    const off0 = t0.subscribe(() => {})
    off0()

    // Open and close one more thread: t1 should be evicted, while t0 stays kept.
    makeThread('t-new')
    const tNew = getAgentProjectionStore(f.client, 't-new')
    const offNew = tNew.subscribe(() => {})
    offNew()

    expect(getAgentProjectionStore(f.client, 't0')).toBe(created.get('t0'))
    expect(getAgentProjectionStore(f.client, 't1')).not.toBe(created.get('t1'))
  })
  it('bounds unsubscribed stores created without subscribe and still detects coverage loss on re-subscribe', () => {
    vi.useFakeTimers(); vi.setSystemTime(0)
    const f = fixture()
    const first = getAgentProjectionStore(f.client, 'never-0')
    for (let i = 1; i <= CLOSED_THREADS_KEPT + 2; i++) {
      getAgentProjectionStore(f.client, `never-${i}`)
    }
    expect(getAgentProjectionStore(f.client, 'never-0')).not.toBe(first)

    // Verify coverage loss while unsubscribed invalidates recovered history on re-subscribe.
    const p = getAgentProjectionStore(f.client, 'p')
    const off1 = p.subscribe(() => {})
    const token = p.getRecoveryGeneration()!
    p.setRecoveredHistory({ epoch: 'e', entries: new Map([['n', record]]), complete: true, truncatedCount: 0 }, token)
    expect(p.getSnapshot().entries).toHaveLength(1)
    off1()

    // While unsubscribed, HostClient snapshot loses nativeAgents coverage.
    const state = f.get().state
    f.change({
      ...f.get(),
      state: {
        ...state,
        threads: {
          p: { ...state.threads.p!, nativeAgentsTruncated: 5, nativeAgentsFrom: 2 },
        },
      },
    })
    const off2 = p.subscribe(() => {})
    expect(p.getSnapshot().entries).toHaveLength(0)
    expect(p.hasCompleteRecoveredHistory(token)).toBe(false)
    off2()
  })
})
