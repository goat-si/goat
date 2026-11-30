import type { HostClient, HostSnapshot } from '../host/client.ts'
import type { TurnItem } from '../host/wire.ts'
import type { AgentProjection, NativeAgentRecord, RecoveredNativeSnapshot } from './model.ts'
import { projectAgents } from './project.ts'

type ViewExtension = { running?: Readonly<Record<string, TurnItem>>; resetCount?: number }
export interface RecoveryGeneration { epoch: string; generation: number }

const stores = new WeakMap<HostClient, Map<string, AgentProjectionStore>>()

function nativeSnapshot(epoch: string, view: HostSnapshot['state']['threads'][string] | undefined): RecoveredNativeSnapshot {
  const entries = new Map<string, NativeAgentRecord>()
  for (const agent of view?.nativeAgents ?? []) {
    const driver = typeof agent.driver === 'string' ? agent.driver : JSON.stringify(agent.driver)
    const nativeKey = JSON.stringify([driver, agent.subagentId])
    entries.set(nativeKey, { epoch, nativeKey, itemId: agent.itemId ?? '',
      firstItemId: agent.firstItemId ?? undefined, ordinal: agent.itemOrdinal ?? null,
      runId: agent.runId, driver, subagentId: agent.subagentId, childThreadId: agent.childThreadId ?? null,
      status: agent.status, title: agent.title ?? null, task: agent.task ?? null, provider: null, model: agent.model ?? null,
      firstSeq: agent.firstSeq, lastSeq: agent.lastSeq, firstAt: Date.parse(agent.firstAt), lastAt: Date.parse(agent.lastAt) })
  }
  const truncatedCount = view?.nativeAgentsTruncated ?? 0
  return { epoch, entries, complete: view?.nativeAgentsFrom === 1 && truncatedCount === 0, truncatedCount }
}

export function getAgentProjectionStore(client: HostClient, threadId: string): AgentProjectionStore {
  let threads = stores.get(client)
  if (!threads) stores.set(client, threads = new Map())
  let store = threads.get(threadId)
  if (!store) threads.set(threadId, store = new AgentProjectionStore(client, threadId))
  return store
}

export class AgentProjectionStore {
  private latest: HostSnapshot
  private recovered: RecoveredNativeSnapshot | null = null
  private epoch: string | null = null
  private resetCount = 0
  private generation = 0
  private revision = 0
  private published: AgentProjection
  private lastPublished = -Infinity
  private timer: ReturnType<typeof setTimeout> | null = null
  private unsubscribe: (() => void) | null = null
  private listeners = new Set<() => void>()

  private client: HostClient
  private threadId: string
  constructor(client: HostClient, threadId: string) {
    this.client = client
    this.threadId = threadId
    this.latest = client.getSnapshot()
    this.epoch = this.latest.state.threads[threadId]?.cursor?.epoch ?? null
    this.resetCount = (this.latest.state.threads[threadId] as ViewExtension | undefined)?.resetCount ?? 0
    this.published = this.project()
  }

  private project(): AgentProjection {
    const view = this.latest.state.threads[this.threadId]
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
    const items = (view as ViewExtension | undefined)?.running
    const result = projectAgents({ state: this.latest.state, parentThreadId: this.threadId, recoveredNative, snapshotNative, ...(items && epoch ? { running: { epoch, items } } : {}) })
    return { ...result, stale: result.stale || this.latest.connection !== 'open' || this.latest.fromCache, sourceRevision: this.revision }
  }

  private updateLatest = () => {
    const previous = this.latest
    const next = this.client.getSnapshot()
    this.latest = next
    const before = previous.state.threads[this.threadId]
    const view = next.state.threads[this.threadId]
    const epoch = view?.cursor?.epoch ?? null
    const resetCount = (view as ViewExtension | undefined)?.resetCount ?? 0
    const reset = epoch !== this.epoch || resetCount !== this.resetCount
    // A newer snapshot can evict agents that were still covered by the prior recovery.
    // An unchanged or more complete snapshot does not invalidate the recovered history.
    const coverageLost = !!before && !!view && (
      (view.nativeAgentsTruncated ?? 0) > (before.nativeAgentsTruncated ?? 0) ||
      (view.nativeAgentsFrom !== undefined && view.nativeAgentsFrom > (before.nativeAgentsFrom ?? 1)) ||
      (before.nativeAgentsFrom !== undefined && view.nativeAgentsFrom === undefined)
    )
    const invalidate = reset || coverageLost
    if (invalidate) { this.epoch = epoch; this.resetCount = resetCount; this.recovered = null; this.generation++ }
    if (invalidate || previous.state.cards !== next.state.cards || previous.state.cardsCaughtUp !== next.state.cardsCaughtUp ||
      previous.connection !== next.connection || previous.fromCache !== next.fromCache || before?.lines !== view?.lines ||
      before?.nativeAgents !== view?.nativeAgents || before?.nativeAgentsFrom !== view?.nativeAgentsFrom || before?.nativeAgentsTruncated !== view?.nativeAgentsTruncated ||
      (before as ViewExtension | undefined)?.running !== (view as ViewExtension | undefined)?.running ||
      before?.cursor?.seq !== view?.cursor?.seq || before?.caughtUp !== view?.caughtUp || before?.hasOlder !== view?.hasOlder) {
      if (invalidate && this.listeners.size) this.publish()
      else this.schedule()
    }
  }

  private publish() {
    if (this.timer !== null) { clearTimeout(this.timer); this.timer = null }
    this.lastPublished = Date.now()
    this.revision++
    this.published = this.project()
    for (const listener of this.listeners) listener()
  }

  private schedule() {
    if (!this.listeners.size) return
    const delay = 1000 - (Date.now() - this.lastPublished)
    if (delay <= 0) this.publish()
    else if (this.timer === null) this.timer = setTimeout(() => this.publish(), delay)
  }

  getSnapshot = () => this.published

  subscribe = (listener: () => void) => {
    if (!this.listeners.size) this.updateLatest()
    this.listeners.add(listener)
    if (this.listeners.size === 1) {
      this.unsubscribe = this.client.subscribe(this.updateLatest)
      this.publish()
    }
    return () => {
      this.listeners.delete(listener)
      if (!this.listeners.size) {
        this.unsubscribe?.(); this.unsubscribe = null
        if (this.timer !== null) { clearTimeout(this.timer); this.timer = null }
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
