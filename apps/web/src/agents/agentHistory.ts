import { isKnownTurnItem, type NativeAgentSummary } from '@goat2/contracts-rs'
import type { HostClient } from '../host/client.ts'
import { threadKeyParts } from '../host/threadIdentity.ts'
import type { LogLine } from '../host/wire.ts'
import { NativeItemAliases, nativeItemIdentity, nativeRunKey, type NativeAgentRecord } from './model.ts'
import { getAgentProjectionStore, nativeHistoryRange, type AgentProjectionStore, type NativeHistoryRange, type RecoveryGeneration } from './projectionStore.ts'
import { webT } from "../i18n/index.ts";

const active = (status: string) => ['idle', 'pending', 'running', 'waiting'].includes(status)
const timestamp = (value: string | null) => value ? (Date.parse(value) || 0) : 0
const sameGeneration = (a: RecoveryGeneration | null, b: RecoveryGeneration) =>
  a?.epoch === b.epoch && a.generation === b.generation

type HistoryListener = (error: Error | null) => void
type RecoveryRun = { token: RecoveryGeneration; cancel: (() => void) | null }
const sessions = new WeakMap<AgentProjectionStore, HistorySession>()

/** Each visible surface owns a controller. Only the last close cancels the store's page walk. */
export class AgentHistoryRecovery {
  private session: HistorySession | null = null
  private readonly client: HostClient
  private readonly threadId: string
  private readonly listener: HistoryListener

  constructor(client: HostClient, threadId: string, onError?: (error: Error) => void, onClearError?: () => void) {
    this.client = client
    this.threadId = threadId
    this.listener = error => error ? onError?.(error) : onClearError?.()
  }

  start() {
    if (this.session) return
    const store = getAgentProjectionStore(this.client, this.threadId)
    let session = sessions.get(store)
    if (!session) {
      session = new HistorySession(this.client, this.threadId, store)
      sessions.set(store, session)
    }
    this.session = session
    session.add(this.listener)
  }

  close() {
    const session = this.session
    this.session = null
    session?.remove(this.listener)
  }

  retry() {
    this.session?.retry()
  }
}

function historyRecords(epoch: string, rawId: string, required: Map<number, string>, summaries?: readonly NativeAgentSummary[]) {
  const entries = new Map<string, NativeAgentRecord>()
  const aliases = new NativeItemAliases()
  const ends = new Map<string, number>()
  const consume = (lines: readonly LogLine[]) => {
    for (const line of lines) {
      if (line.type === 'run.finished') ends.set(line.runId, Math.max(ends.get(line.runId) ?? 0, line.seq))
      if (line.type !== 'item.completed' || !isKnownTurnItem(line.item)) continue
      const item = line.item
      if (item.type !== 'subagent' || item.origin !== 'provider_native' || item.threadId !== rawId) continue
      const identity = nativeItemIdentity(item, line.seq, summaries)
      const { driver, nativeKey } = identity
      if (required.get(line.seq) === nativeKey) required.delete(line.seq)
      const key = nativeRunKey(driver, line.runId, item.subagentId)
      const old = entries.get(key)
      const record: NativeAgentRecord = { epoch, ...identity, itemId: item.id, parentItemId: item.parentItemId,
        firstItemId: item.id, runId: line.runId, ordinal: item.ordinal, subagentId: item.subagentId,
        childThreadId: item.childThreadId, status: item.status, title: item.title, task: item.prompt,
        provider: item.providerInstanceId, model: item.model ?? null, summary: item.result ?? item.progress ?? null, workflow: item.workflow,
        firstSeq: line.seq, lastSeq: line.seq, firstAt: timestamp(line.at), lastAt: timestamp(line.at) }
      aliases.add(record)
      if (!old) entries.set(key, record)
      else if (line.seq > old.lastSeq) entries.set(key, { ...record, firstSeq: old.firstSeq, firstAt: old.firstAt, firstItemId: old.firstItemId })
      else if (line.seq < old.firstSeq) entries.set(key, { ...old, firstSeq: line.seq, firstAt: record.firstAt, firstItemId: item.id })
    }
  }
  const snapshot = (latest: readonly LogLine[], complete: boolean, truncatedCount: number) => {
    // A run can finish while an older page is in flight. Fold the latest live lines before publishing.
    consume(latest)
    if (complete && required.size) throw new Error(webT('agents.surface.historyIncomplete'))
    const result = new Map<string, NativeAgentRecord>()
    for (const [key, record] of entries) {
      const interrupted = active(record.status) && record.runId && (ends.get(record.runId) ?? 0) > record.lastSeq
      result.set(key, { ...record, itemAliases: aliases.of(record), status: interrupted ? 'interrupted' : record.status })
    }
    return { epoch, entries: result, complete, truncatedCount: complete ? 0 : truncatedCount }
  }
  return { consume, snapshot }
}

class HistorySession {
  private readonly client: HostClient
  private readonly threadId: string
  private readonly store: AgentProjectionStore
  private readonly listeners = new Set<HistoryListener>()
  private unsubscribe: (() => void) | null = null
  private current: RecoveryRun | null = null
  private failure: { token: RecoveryGeneration; error: Error } | null = null

  constructor(client: HostClient, threadId: string, store: AgentProjectionStore) {
    this.client = client
    this.threadId = threadId
    this.store = store
  }

  add(listener: HistoryListener) {
    this.listeners.add(listener)
    if (this.listeners.size === 1) {
      // Keep this store out of the idle LRU. Generation changes must also wake us between throttled publications.
      const release = this.store.subscribe(() => {})
      const off = this.client.subscribe(this.update)
      this.unsubscribe = () => { off(); release() }
      this.update()
    } else if (this.failure) listener(this.failure.error)
  }

  remove(listener: HistoryListener) {
    this.listeners.delete(listener)
    if (this.listeners.size) return
    sessions.delete(this.store)
    this.unsubscribe?.()
    this.cancelCurrent()
  }

  retry() {
    if (!this.failure || !sameGeneration(this.store.getRecoveryGeneration(), this.failure.token)) return
    this.clearFailure()
    this.update()
  }

  private clearFailure() {
    this.failure = null
    for (const listener of this.listeners) listener(null)
  }

  private cancelCurrent() {
    const current = this.current
    this.current = null
    current?.cancel?.()
  }

  private update = () => {
    if (!this.listeners.size) return
    const token = this.store.getRecoveryGeneration()
    if (this.current && !sameGeneration(token, this.current.token)) this.cancelCurrent()
    if (this.failure && !sameGeneration(token, this.failure.token)) this.clearFailure()
    const snapshot = this.client.getSnapshot()
    const view = snapshot.state.threads[this.threadId]
    if (!token || this.current || this.failure || this.store.hasCompleteRecoveredHistory(token) ||
      snapshot.connection !== 'open' || !view?.caughtUp || !view.cursor) return
    const range = nativeHistoryRange(view)
    if (!range) return
    const current: RecoveryRun = { token, cancel: null }
    this.current = current
    void this.recover(current, view.lines, range, view.nativeAgentsTruncated ?? 0)
  }

  private async readPage(current: RecoveryRun, before: number, limit: number) {
    const request = this.client.readAgentHistoryPage(this.threadId, before, limit)
    current.cancel = request.cancel
    let timer: ReturnType<typeof setTimeout> | undefined
    const timeout = new Promise<never>((_, reject) => {
      timer = setTimeout(() => {
        reject(new Error(webT('appError.agentHistoryTimeout')))
        request.cancel()
      }, this.client.commandTimeoutMs)
    })
    try {
      return await Promise.race([request.promise, timeout])
    } finally {
      clearTimeout(timer)
      current.cancel = null
    }
  }

  private async recover(current: RecoveryRun, loaded: readonly LogLine[], { before, first, required }: NativeHistoryRange, truncatedCount: number) {
    const scope = threadKeyParts(this.threadId)
    const rawId = scope?.threadId ?? this.threadId
    const isCurrent = () => this.current === current && sameGeneration(this.store.getRecoveryGeneration(), current.token)
    const history = historyRecords(current.token.epoch, rawId, required, this.client.getSnapshot().state.threads[this.threadId]?.nativeAgents)
    const publish = (complete: boolean) => {
      const latest = this.client.getSnapshot().state.threads[this.threadId]?.lines ?? []
      this.store.setRecoveredHistory(history.snapshot(latest, complete, truncatedCount), current.token)
    }
    try {
      history.consume(loaded)
      loaded = [] // Do not retain transcript lines while waiting for a page.
      while (before > first) {
        if (!isCurrent()) return
        const page = await this.readPage(current, before, first === 1 ? 256 : Math.min(256, before - first))
        if (!isCurrent()) return
        // Detached pages reach the waiter before the host client scopes frame.threadId.
        if (page.threadId !== rawId || page.machine?.nodeId !== scope?.nodeId) throw new Error('Agent history page belongs to another thread.')
        if (page.epoch !== undefined && page.epoch !== current.token.epoch) throw new Error('Agent history page belongs to another epoch.')
        const older = page.lines.filter(line => line.seq >= first && line.seq < before)
        if (!older.length && page.hasMore) throw new Error('Agent history page did not advance.')
        history.consume(older)
        const next = older.length ? older.reduce((min, line) => Math.min(min, line.seq), before) : 1
        const complete = !page.hasMore || next <= first
        publish(complete)
        if (complete) return
        before = next
      }
      if (isCurrent()) publish(true)
    } catch (error) {
      if (isCurrent()) {
        this.current = null
        const cause = error instanceof Error ? error : new Error(String(error))
        this.failure = { token: current.token, error: cause }
        for (const listener of this.listeners) listener(cause)
      }
    } finally {
      if (this.current === current) this.current = null
    }
  }
}
