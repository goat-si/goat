import { CLOSED_THREADS_KEPT } from '@goat2/client'
import type { HostClient } from "../host/client.ts";
import type { HostSnapshot } from "@goat2/client";
import { liveWorkDriver } from '@goat2/client/ending-work'
import type { ThreadView } from '../host/store.ts'
import { nativeRecordKey, type AgentProjection, type NativeAgentRecord, type RecoveredNativeSnapshot } from './model.ts'
import { readLocalNodeId, watchFleetSnapshot } from '../state/fleetSnapshot.ts'
import { projectAgents } from './project.ts'

export interface RecoveryGeneration { epoch: string; generation: number }

interface ClientStores {
  threads: Map<string, AgentProjectionStore>
  idleOrder: Set<string>
}

const EMPTY_PROJECTION: AgentProjection = Object.freeze({
  entries: Object.freeze([]),
  counts: Object.freeze({ total: 0, running: 0, needsYou: 0, failed: 0, done: 0 }),
  loading: false,
  stale: false,
  complete: true,
  nativeAgentsTruncated: false,
  nativeAgentsDropped: 0,
  sourceRevision: 0,
})

const stores = new WeakMap<HostClient, ClientStores>()

function evictIdle(bucket: ClientStores) {
  while (bucket.idleOrder.size > CLOSED_THREADS_KEPT) {
    const oldest = bucket.idleOrder.values().next().value
    if (oldest === undefined) break
    bucket.idleOrder.delete(oldest)
    const store = bucket.threads.get(oldest)
    if (store && !store.hasListeners()) {
      bucket.threads.delete(oldest)
      store.dispose()
    }
  }
}

export interface NativeHistoryRange {
  first: number
  before: number
  required: Map<number, string>
}

// A full summary has neither the workflow body nor intermediate item ids. Recover only
// the span of missing native events, including gaps inside a folded transcript.
function nativeRange(view: ThreadView, includeDropped: boolean): NativeHistoryRange | null {
  const end = Math.max(view.cursor?.seq ?? 0, view.lines.at(-1)?.seq ?? 0) + 1
  const start = view.lines[0]?.seq ?? end
  const required = new Map<number, string>()
  const contiguous = end - start === view.lines.length
  if (includeDropped && (view.nativeAgentsFrom !== 1 || view.nativeAgentsTruncated)) return { before: contiguous ? start : end, first: 1, required }
  if (!view.nativeAgents?.length || (contiguous && start === 1)) return null
  const positions = contiguous ? null : new Map(view.lines.map((line, i) => [line.seq, i]))
  let first = end, before = 0
  for (const { driver, subagentId, firstSeq, lastSeq } of view.nativeAgents) {
    if (lastSeq >= end) continue
    const index = positions?.get(firstSeq)
    if (positions ? index !== undefined && positions.get(lastSeq) === index + lastSeq - firstSeq : firstSeq >= start) continue
    first = Math.min(first, firstSeq)
    before = Math.max(before, lastSeq + 1)
    const key = nativeRecordKey(liveWorkDriver({ driver }), subagentId)
    required.set(firstSeq, key)
    required.set(lastSeq, key)
  }
  return before > first ? { first, before, required } : null
}

export function nativeHistoryRange(view: ThreadView) {
  return nativeRange(view, true)
}

function hasNewMissingItems(view: ThreadView, before: ThreadView | undefined, recovered: RecoveredNativeSnapshot | null) {
  if (!view.nativeAgents?.length || (!before && !recovered)) return false
  if (view.nativeAgents === before?.nativeAgents && view.lines[0]?.seq === before?.lines[0]?.seq &&
    view.lines.length >= (before?.lines.length ?? 0) && view.cursor?.seq === before?.cursor?.seq) return false
  const missing = nativeRange(view, false)?.required
  if (!missing?.size) return false
  const previous = before && nativeRange(before, false)?.required
  for (const [seq, key] of missing) if (previous?.get(seq) === key) missing.delete(seq)
  if (!missing.size) return false
  for (const record of recovered?.entries.values() ?? []) {
    for (const seq of [record.firstSeq, record.lastSeq]) {
      if (missing.get(seq) === record.nativeKey) missing.delete(seq)
    }
  }
  return missing.size > 0
}

function nativeSnapshot(epoch: string, view: ThreadView | undefined): RecoveredNativeSnapshot {
  const entries = new Map<string, NativeAgentRecord>()
  for (const agent of view?.nativeAgents ?? []) {
    const driver = liveWorkDriver(agent)
    const nativeKey = nativeRecordKey(driver, agent.subagentId)
    entries.set(nativeKey, { epoch, nativeKey, itemId: agent.itemId ?? '',
      ...(typeof agent.driver === 'object' ? { registryDriver: agent.driver } : {}),
      firstItemId: agent.firstItemId ?? undefined, itemAliases: [], ordinal: agent.itemOrdinal ?? null,
      runId: agent.runId, driver, subagentId: agent.subagentId, childThreadId: agent.childThreadId ?? null,
      status: agent.status, title: agent.title ?? null, task: agent.task ?? null, provider: null, model: agent.model ?? null,
      firstSeq: agent.firstSeq, lastSeq: agent.lastSeq, firstAt: Date.parse(agent.firstAt), lastAt: Date.parse(agent.lastAt) })
  }
  const truncatedCount = view?.nativeAgentsTruncated ?? 0
  return { epoch, entries, complete: !!view && !nativeHistoryRange(view), truncatedCount }
}

export function getAgentProjectionStore(client: HostClient, threadId: string): AgentProjectionStore {
  let bucket = stores.get(client)
  if (!bucket) stores.set(client, bucket = { threads: new Map(), idleOrder: new Set() })
  let store = bucket.threads.get(threadId)
  if (store) {
    if (!store.hasListeners()) {
      bucket.idleOrder.delete(threadId)
      bucket.idleOrder.add(threadId)
    }
    return store
  }
  const target = bucket
  store = new AgentProjectionStore(
    client,
    threadId,
    () => {
      if (target.threads.get(threadId) === store) target.idleOrder.delete(threadId)
    },
    () => {
      if (target.threads.get(threadId) === store) {
        target.idleOrder.delete(threadId)
        target.idleOrder.add(threadId)
        evictIdle(target)
      }
    },
  )
  bucket.threads.set(threadId, store)
  bucket.idleOrder.add(threadId)
  evictIdle(bucket)
  return store
}

/** Same entries, counts and flags; sourceRevision is not compared (it only numbers publications). */
export function projectionEqual(a: AgentProjection, b: AgentProjection): boolean {
  if (a.entries.length !== b.entries.length || !flatEqual(a.counts, b.counts)) return false
  for (const key of Object.keys(a) as Array<keyof AgentProjection>) {
    if (key === 'entries' || key === 'counts' || key === 'sourceRevision') continue
    if (!Object.is(a[key], b[key])) return false
  }
  if (Object.keys(a).length !== Object.keys(b).length) return false
  return a.entries.every((entry, i) => {
    const other = b.entries[i]
    return other !== undefined && flatEqual(entry, other)
  })
}

function flatEqual(a: object, b: object): boolean {
  const ka = Object.keys(a)
  if (ka.length !== Object.keys(b).length) return false
  return ka.every((k) => {
    const left = (a as Record<string, unknown>)[k], right = (b as Record<string, unknown>)[k]
    return Object.is(left, right) || (k === 'itemAliases' && Array.isArray(left) && Array.isArray(right) &&
      left.length === right.length && left.every((id, i) => id === right[i]))
  })
}

export class AgentProjectionStore {
  private latest: HostSnapshot | null = null
  private recovered: RecoveredNativeSnapshot | null = null
  private epoch: string | null = null
  private resetCount = 0
  private hadView = false
  private lastNativeAgentsFrom: number | undefined = undefined
  private lastNativeAgentsTruncated = 0
  private generation = 0
  private revision = 0
  private published = EMPTY_PROJECTION
  private lastPublished = -Infinity
  private timer: ReturnType<typeof setTimeout> | null = null
  private unsubscribe: (() => void) | null = null
  private listeners = new Set<() => void>()
  private graphListeners = new Set<() => void>()
  private graphCards: HostSnapshot['state']['cards'] | null = null

  private client: HostClient
  private threadId: string
  private onActive: (() => void) | undefined
  private onIdle: (() => void) | undefined
  constructor(client: HostClient, threadId: string, onActive?: () => void, onIdle?: () => void) {
    this.client = client
    this.threadId = threadId
    this.onActive = onActive
    this.onIdle = onIdle
    const initial = client.getSnapshot()
    const view = initial.state.threads[threadId]
    this.epoch = view?.cursor?.epoch ?? null
    this.resetCount = view?.resetCount ?? 0
    this.hadView = !!view
    this.lastNativeAgentsFrom = view?.nativeAgentsFrom
    this.lastNativeAgentsTruncated = view?.nativeAgentsTruncated ?? 0
    this.published = this.project(initial)
  }

  hasListeners(): boolean {
    return this.listeners.size > 0
  }

  dispose() {
    this.unsubscribe?.(); this.unsubscribe = null
    if (this.timer !== null) { clearTimeout(this.timer); this.timer = null }
    this.latest = null
    this.recovered = null
    this.published = EMPTY_PROJECTION
    this.epoch = null
    this.resetCount = 0
    this.hadView = false
    this.lastNativeAgentsFrom = undefined
    this.lastNativeAgentsTruncated = 0
  }

  private project(snapshot: HostSnapshot): AgentProjection {
    const view = snapshot.state.threads[this.threadId]
    const epoch = view?.cursor?.epoch ?? ''
    const snapshotNative = nativeSnapshot(epoch, view)
    let recoveredNative = this.recovered ?? snapshotNative
    if (this.recovered && view?.lines.length) {
      const ends = new Map<string, number>()
      for (const line of view.lines) if (line.type === 'run.finished') ends.set(line.runId, Math.max(ends.get(line.runId) ?? 0, line.seq))
      if (ends.size) {
        const entries = new Map(recoveredNative.entries)
        for (const [key, record] of entries) {
          if (record.runId && (ends.get(record.runId) ?? 0) > record.lastSeq && ['idle', 'pending', 'running', 'waiting'].includes(record.status))
            entries.set(key, { ...record, status: 'interrupted' })
        }
        recoveredNative = { ...recoveredNative, entries }
      }
    }
    const items = view?.running
    const result = projectAgents({ state: snapshot.state, previous: this.published.entries, localNodeId: readLocalNodeId(this.client), parentThreadId: this.threadId, recoveredNative, snapshotNative, ...(items && epoch ? { running: { epoch, items } } : {}) })
    return { ...result, stale: result.stale || snapshot.connection !== 'open' || snapshot.fromCache, sourceRevision: this.revision }
  }

  private updateLatest = () => {
    const previous = this.latest
    const next = this.client.getSnapshot()
    if (this.listeners.size) this.latest = next
    const before = previous?.state.threads[this.threadId]
    const view = next.state.threads[this.threadId]
    const epoch = view?.cursor?.epoch ?? null
    const resetCount = view?.resetCount ?? 0
    const reset = epoch !== this.epoch || resetCount !== this.resetCount
    // A newer snapshot can evict agents that were still covered by the prior recovery.
    // An unchanged or more complete snapshot does not invalidate the recovered history.
    const coverageLost = this.hadView && !!view && (
      (view.nativeAgentsTruncated ?? 0) > this.lastNativeAgentsTruncated ||
      (view.nativeAgentsFrom !== undefined && view.nativeAgentsFrom > (this.lastNativeAgentsFrom ?? 1)) ||
      (this.lastNativeAgentsFrom !== undefined && view.nativeAgentsFrom === undefined) ||
      hasNewMissingItems(view, before, this.recovered)
    )
    this.hadView = !!view
    this.lastNativeAgentsFrom = view?.nativeAgentsFrom
    this.lastNativeAgentsTruncated = view?.nativeAgentsTruncated ?? 0
    const invalidate = reset || coverageLost
    if (reset) this.published = EMPTY_PROJECTION
    if (invalidate) { this.epoch = epoch; this.resetCount = resetCount; this.recovered = null; this.generation++ }
    if (!previous || invalidate || previous.state.cards !== next.state.cards || previous.state.cardsCaughtUp !== next.state.cardsCaughtUp ||
      previous.connection !== next.connection || previous.fromCache !== next.fromCache || before?.lines !== view?.lines ||
      before?.nativeAgents !== view?.nativeAgents || before?.nativeAgentsFrom !== view?.nativeAgentsFrom || before?.nativeAgentsTruncated !== view?.nativeAgentsTruncated ||
      before?.running !== view?.running || before?.liveWork !== view?.liveWork || before?.endingWork !== view?.endingWork ||
      before?.cursor?.seq !== view?.cursor?.seq || before?.caughtUp !== view?.caughtUp || before?.hasOlder !== view?.hasOlder) {
      if (invalidate && this.listeners.size) this.publish(reset)
      else this.schedule()
    }
  }

  private publish(force = false) {
    if (this.timer !== null) { clearTimeout(this.timer); this.timer = null }
    this.lastPublished = Date.now()
    const snapshot = this.latest ?? this.client.getSnapshot()
    const next = this.project(snapshot)
    const cardsChanged = this.graphCards !== null && this.graphCards !== snapshot.state.cards
    if (this.graphListeners.size) this.graphCards = snapshot.state.cards
    // PERF-P0-05: a card change outside the projection must not redraw the thread.
    if (force || !projectionEqual(this.published, next)) {
      this.published = { ...next, sourceRevision: ++this.revision }
      for (const listener of this.listeners) listener()
    } else if (cardsChanged) {
      for (const listener of this.graphListeners) listener()
    }
  }

  private schedule() {
    if (!this.listeners.size) return
    const delay = 1000 - (Date.now() - this.lastPublished)
    if (delay <= 0) this.publish()
    else if (this.timer === null) this.timer = setTimeout(() => this.publish(), delay)
  }

  getSnapshot = () => this.published

  // Launched threads can change without changing the direct agents. Publish both on the same clock.
  getGraphCards = () => this.graphCards ?? this.client.getSnapshot().state.cards
  subscribeGraphCards = (listener: () => void) => {
    const release = this.subscribe(listener)
    this.graphCards ??= this.client.getSnapshot().state.cards
    this.graphListeners.add(listener)
    return () => {
      this.graphListeners.delete(listener)
      if (!this.graphListeners.size) this.graphCards = null
      release()
    }
  }

  subscribe = (listener: () => void) => {
    const wasIdle = !this.listeners.size
    if (wasIdle) this.updateLatest()
    this.listeners.add(listener)
    if (wasIdle) {
      this.onActive?.()
      this.latest = this.client.getSnapshot()
      const releaseClient = this.client.subscribe(this.updateLatest)
      let localNodeId = readLocalNodeId(this.client)
      const releaseFleet = watchFleetSnapshot(this.client)(() => {
        const next = readLocalNodeId(this.client)
        if (next === localNodeId) return
        localNodeId = next
        this.schedule()
      })
      this.unsubscribe = () => { releaseClient(); releaseFleet() }
      this.publish(true)
    }
    let subscribed = true
    return () => {
      if (!subscribed) return
      subscribed = false
      this.listeners.delete(listener)
      if (!this.listeners.size) {
        this.unsubscribe?.(); this.unsubscribe = null
        if (this.timer !== null) { clearTimeout(this.timer); this.timer = null }
        this.latest = null
        this.onIdle?.()
      }
    }
  }

  /** Capture before starting recovery; a reset invalidates all earlier tokens. */
  getRecoveryGeneration(): RecoveryGeneration | null {
    this.updateLatest()
    return this.epoch ? { epoch: this.epoch, generation: this.generation } : null
  }

  hasCompleteRecoveredHistory(token: RecoveryGeneration): boolean {
    return !!this.recovered?.complete && this.recovered.truncatedCount === 0 &&
      this.epoch === token.epoch && this.generation === token.generation
  }

  setRecoveredHistory(snapshot: RecoveredNativeSnapshot, token: RecoveryGeneration) {
    if (!this.unsubscribe) this.updateLatest()
    if (!this.epoch || snapshot.epoch !== this.epoch || token.epoch !== this.epoch || token.generation !== this.generation) return
    this.recovered = snapshot
    if (snapshot.complete && snapshot.truncatedCount === 0 && this.listeners.size) this.publish()
    else this.schedule()
  }
}
